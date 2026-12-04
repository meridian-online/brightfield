//! The gate's lanes: two gates, or a gate and the nightly, run at once, each in
//! a lane of its own. Lane `n` is `~/.cache/meridian/gate/lanes/<n>/`, holding
//! its own `gate.lock`, persistent `target/` and `trees/`, so the two runs never
//! wait on each other's cargo build lock and neither run's cleanup touches the
//! other's tree or build. There are `MERIDIAN_GATE_LANES` lanes, two when it is
//! unset, and `MERIDIAN_GATE_LANES_DIR` moves the lanes' folder for a test. The
//! machine's cargo wrapper admits a gate by the same names, so both read one
//! contract.
//!
//! Each lane keeps its own copy of the DuckDB CLI a tree pins, so a gate whose
//! branch moves the pin never replaces the binary the other lane is testing
//! with. What the lanes share stays in the gate's own folder: the logs, the
//! nightly's managed and parity builds, and `backstop.lock`, a
//! short lock the backstop read and the Kata flag writes take so that two
//! gates never race to find or create the same issue.
//!
//! Gates started through the machine's cargo wrapper wait in its queue before
//! they reach a lane, first come, first served. The nightly starts outside the
//! wrapper, so while it waits for a lane it files a [`Ticket`] at the head of
//! that queue, by the wrapper's rules, and no queued gate moves on to take the
//! lane the nightly is waiting for.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::isolate::Lock;

/// How many lanes there are when `MERIDIAN_GATE_LANES` is unset or unreadable.
pub const DEFAULT_LANES: usize = 2;

/// The gate's own folder under `home`.
pub fn gate_dir(home: &Path) -> PathBuf {
    home.join(".cache/meridian/gate")
}

/// The folder holding the lanes: `MERIDIAN_GATE_LANES_DIR` when set, otherwise
/// `lanes/` in the gate's folder.
pub fn lanes_dir(home: &Path) -> PathBuf {
    std::env::var_os("MERIDIAN_GATE_LANES_DIR")
        .filter(|dir| !dir.is_empty())
        .map_or_else(|| gate_dir(home).join("lanes"), PathBuf::from)
}

/// The number of lanes `MERIDIAN_GATE_LANES` gives: a whole number of at least
/// one, or [`DEFAULT_LANES`].
pub fn lane_count() -> usize {
    count_from(std::env::var("MERIDIAN_GATE_LANES").ok().as_deref())
}

fn count_from(text: Option<&str>) -> usize {
    text.and_then(|t| t.trim().parse::<usize>().ok())
        .filter(|&n| n >= 1)
        .unwrap_or(DEFAULT_LANES)
}

/// A lane this run holds, by its lock, until dropped.
#[derive(Debug)]
pub struct Lane {
    /// The lane's number, from 1.
    pub number: usize,
    /// The lane's folder.
    pub dir: PathBuf,
    _lock: Lock,
}

impl Lane {
    /// The lane's persistent cargo target directory.
    pub fn target(&self) -> PathBuf {
        self.dir.join("target")
    }

    /// The folder the lane's gate worktrees go in.
    pub fn trees(&self) -> PathBuf {
        self.dir.join("trees")
    }
}

/// Take the first of the `count` lanes under `lanes` whose lock is free,
/// recording `what` as its holder. While every lane is held, poll every
/// `poll`, saying once which runs hold them; with a `deadline`, give up once
/// it has passed with every lane still held, after trying each lane at least
/// once.
pub fn take(
    lanes: &Path,
    count: usize,
    poll: Duration,
    deadline: Option<SystemTime>,
    what: &str,
    say: impl Fn(&str),
) -> Result<Lane, String> {
    let count = count.max(1);
    let mut said = false;
    loop {
        for number in 1..=count {
            let dir = lanes.join(number.to_string());
            fs::create_dir_all(&dir)
                .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
            if let Some(lock) = Lock::try_take(&dir.join("gate.lock"), what)? {
                return Ok(Lane {
                    number,
                    dir,
                    _lock: lock,
                });
            }
        }
        if deadline.is_some_and(|deadline| SystemTime::now() >= deadline) {
            return Err(format!(
                "every gate lane under {} was still held at the deadline",
                lanes.display()
            ));
        }
        if !said {
            said = true;
            say(&format!(
                "every gate lane is held; waiting for one: {}",
                holders(lanes, count)
            ));
        }
        std::thread::sleep(poll);
    }
}

/// How often the nightly tries the lanes while its ticket holds the queue: a
/// lane freed while it waits stays free until it takes it, so a short poll
/// only shortens the idle time.
pub const NIGHTLY_POLL: Duration = Duration::from_secs(2);

/// The rank of the nightly's ticket in the cargo wrapper's gate queue, ahead
/// of every gate's `1`.
const NIGHTLY_RANK: u8 = 0;

/// A place in the cargo wrapper's gate queue, held while the nightly waits for
/// a lane. It is a file in `gate-tickets/` in the build slots folder named
/// `<rank>-<nanoseconds since 1970, 20 digits>-<pid>`, which the wrapper reads
/// in name order, serving the first; the holder keeps an exclusive lock on it,
/// and the wrapper removes a ticket whose lock is free as left by a run that
/// died. Dropping it removes the file.
#[derive(Debug)]
pub struct Ticket {
    path: PathBuf,
    _file: fs::File,
}

impl Ticket {
    /// File the nightly's ticket in `tickets`, stamped now.
    pub fn nightly(tickets: &Path) -> Result<Ticket, String> {
        fs::create_dir_all(tickets)
            .map_err(|e| format!("cannot create {}: {e}", tickets.display()))?;
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_err(|e| format!("the clock is before 1970: {e}"))?
            .as_nanos();
        let path = tickets.join(format!("{NIGHTLY_RANK}-{nanos:020}-{}", std::process::id()));
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(|e| format!("cannot open {}: {e}", path.display()))?;
        // Waits only while the wrapper probes the new file, for an instant.
        file.lock()
            .map_err(|e| format!("cannot lock {}: {e}", path.display()))?;
        Ok(Ticket { path, _file: file })
    }

    /// The ticket's file.
    #[cfg(test)]
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// The gate queue's ticket folder in the build slots folder `slots`.
pub fn tickets_dir(slots: &Path) -> PathBuf {
    slots.join("gate-tickets")
}

/// Take a lane as [`take`] does, holding the nightly's ticket at the head of
/// the cargo wrapper's gate queue until a lane is taken or the deadline
/// passes. Without a ticket folder, or when the ticket cannot be filed, it
/// says so and waits for a lane all the same.
pub fn take_ahead_of_gates(
    lanes: &Path,
    count: usize,
    tickets: Option<&Path>,
    deadline: Option<SystemTime>,
    what: &str,
    say: impl Fn(&str),
) -> Result<Lane, String> {
    let ticket = match tickets.map(Ticket::nightly) {
        Some(Ok(ticket)) => Some(ticket),
        Some(Err(e)) => {
            say(&format!(
                "waiting for a lane outside the gate queue, so queued gates may take one first: {e}"
            ));
            None
        }
        None => {
            say("waiting for a lane outside the gate queue, so queued gates may take one first: neither MERIDIAN_BUILD_SLOTS_DIR nor HOME is set");
            None
        }
    };
    let lane = take(lanes, count, NIGHTLY_POLL, deadline, what, say);
    drop(ticket);
    lane
}

/// Who holds each of the `count` lanes, as "lane 1: …; lane 2: …".
fn holders(lanes: &Path, count: usize) -> String {
    (1..=count)
        .map(|n| {
            let lock = lanes.join(n.to_string()).join("gate.lock");
            format!("lane {n}: {}", Lock::holder(&lock))
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// Take the backstop's short lock in the gate's folder, which the backstop
/// read, the Kata flag writes and the nightly's status posts run under.
/// Waiting is bounded by the calls under it, each of which times out.
pub fn backstop_lock(gate_dir: &Path, what: &str, say: impl Fn(&str)) -> Result<Lock, String> {
    fs::create_dir_all(gate_dir)
        .map_err(|e| format!("cannot create {}: {e}", gate_dir.display()))?;
    Lock::acquire_file(
        &gate_dir.join("backstop.lock"),
        Duration::from_secs(1),
        what,
        say,
    )
}

/// Move the one-lane gate's warm `target/` into lane 1 the first time lane 1
/// is taken, so only the second lane starts cold: a rename, since both are in
/// the gate's folder. It waits for the old single `gate.lock`, so a gate still
/// running from an older checkout finishes first, then removes the worktrees
/// killed gates left in the old `trees/`. With a `deadline` it waits no later,
/// and lane 1 starts cold; once lane 1 has a target of its own no run moves the
/// old folder, so it says the folder is left for deleting by hand.
/// Says what it did.
pub fn adopt_old_target(
    gate_dir: &Path,
    lane: &Lane,
    root: &Path,
    deadline: Option<SystemTime>,
    say: impl Fn(&str),
) {
    let old = gate_dir.join("target");
    let new = lane.target();
    if lane.number != 1 || !old.is_dir() || new.exists() {
        return;
    }
    let path = gate_dir.join("gate.lock");
    let mut said = false;
    let _old_lock = loop {
        match Lock::try_take(&path, "a gate moving the build folder into lane 1") {
            Ok(Some(lock)) => break lock,
            Ok(None) => {}
            Err(e) => {
                say(&format!("lane 1 starts cold: {e}"));
                return;
            }
        }
        if deadline.is_some_and(|deadline| SystemTime::now() >= deadline) {
            say(&format!(
                "lane 1 starts cold, since {} still held {}; no run will move {}, which can be deleted by hand once that gate ends",
                Lock::holder(&path),
                path.display(),
                old.display()
            ));
            return;
        }
        if !said {
            said = true;
            say(&format!(
                "{} holds {}; waiting to move its build folder into lane 1",
                Lock::holder(&path),
                path.display()
            ));
        }
        std::thread::sleep(OLD_LOCK_POLL);
    };
    let stale = crate::prune::remove_stale_gate_trees(&gate_dir.join("trees"), root);
    if stale > 0 {
        say(&format!(
            "removed {stale} worktrees killed gates left behind"
        ));
    }
    match fs::rename(&old, &new) {
        Ok(()) => say(&format!(
            "moved the gate's build folder {} into lane 1 at {}",
            old.display(),
            new.display()
        )),
        Err(e) => say(&format!(
            "lane 1 starts cold: cannot move {} to {}: {e}",
            old.display(),
            new.display()
        )),
    }
}

/// How often a run waiting to move the old build folder tries the old lock.
const OLD_LOCK_POLL: Duration = Duration::from_secs(30);

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("gate-lanes-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    const POLL: Duration = Duration::from_millis(20);

    #[test]
    fn the_lane_count_defaults_to_two_and_refuses_nonsense() {
        assert_eq!(count_from(None), 2);
        assert_eq!(count_from(Some("3")), 3);
        assert_eq!(count_from(Some(" 1 ")), 1);
        for bad in ["0", "-1", "two", ""] {
            assert_eq!(count_from(Some(bad)), 2, "{bad}");
        }
    }

    #[test]
    fn two_gates_take_two_lanes_each_with_its_own_target_and_trees() {
        let dir = scratch("two");
        let first = take(&dir, 2, POLL, None, "pull request 1", |_| {}).unwrap();
        let second = take(&dir, 2, POLL, None, "pull request 2", |_| {}).unwrap();
        assert_eq!((first.number, second.number), (1, 2));
        assert_ne!(first.target(), second.target());
        assert_ne!(first.trees(), second.trees());
        assert_eq!(second.target(), dir.join("2/target"));
        drop((first, second));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_third_gate_waits_naming_who_holds_each_lane_and_takes_the_first_freed() {
        let dir = scratch("third");
        let first = take(&dir, 2, POLL, None, "pull request 11", |_| {}).unwrap();
        let second = take(&dir, 2, POLL, None, "the nightly on abc1234", |_| {}).unwrap();
        let said = Arc::new(Mutex::new(Vec::<String>::new()));
        let done = Arc::new(AtomicBool::new(false));
        let (words, flag, wdir) = (Arc::clone(&said), Arc::clone(&done), dir.clone());
        let waiter = std::thread::spawn(move || {
            let lane = take(&wdir, 2, POLL, None, "pull request 33", |m| {
                words.lock().unwrap().push(m.to_owned());
            });
            flag.store(true, Ordering::SeqCst);
            lane
        });
        std::thread::sleep(Duration::from_millis(400));
        assert!(
            !done.load(Ordering::SeqCst),
            "took a lane while both were held"
        );
        drop(second);
        let third = waiter.join().unwrap().unwrap();
        assert_eq!(third.number, 2, "takes the lane that was freed");
        let said = said.lock().unwrap();
        assert_eq!(said.len(), 1, "says who holds the lanes once: {said:?}");
        let pid = std::process::id();
        assert!(
            said[0].contains(&format!("lane 1: pull request 11 (pid {pid})"))
                && said[0].contains(&format!("lane 2: the nightly on abc1234 (pid {pid})")),
            "{}",
            said[0]
        );
        drop((first, third));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_lane_wait_past_the_deadline_gives_up_and_a_freed_lane_is_taken() {
        let dir = scratch("deadline");
        let only = take(&dir, 1, POLL, None, "pull request 1", |_| {}).unwrap();
        let late = SystemTime::now() + Duration::from_millis(100);
        let refused = take(&dir, 1, POLL, Some(late), "the nightly", |_| {}).unwrap_err();
        assert!(refused.contains("still held at the deadline"), "{refused}");
        drop(only);
        // A deadline a moment ahead, not one already past: a child another
        // test forks shares the lock's open file until it execs, so a lock
        // just dropped can read as held for an instant.
        let soon = SystemTime::now() + Duration::from_secs(2);
        let lane = take(&dir, 1, POLL, Some(soon), "the nightly", |_| {}).unwrap();
        assert_eq!(lane.number, 1, "a freed lane is taken before the deadline");
        drop(lane);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_old_target_moves_into_lane_one_once_and_lane_two_leaves_it() {
        let gate = scratch("adopt");
        let lanes = gate.join("lanes");
        fs::create_dir_all(gate.join("target/debug")).unwrap();
        fs::write(gate.join("target/debug/warm"), "built").unwrap();
        fs::create_dir_all(gate.join("trees/brightfield-gate-1-99")).unwrap();
        fs::create_dir_all(gate.join("trees/nightly-abc.x")).unwrap();

        let first = take(&lanes, 2, POLL, None, "pull request 1", |_| {}).unwrap();
        let second = take(&lanes, 2, POLL, None, "pull request 2", |_| {}).unwrap();
        adopt_old_target(&gate, &second, &gate, None, |_| {});
        assert!(gate.join("target").is_dir(), "lane 2 does not take it");

        // An older gate still holding the old lock keeps the folder past a
        // deadline: lane 1 starts cold, and the old folder stays to move later.
        let older = Lock::acquire(&gate, POLL, |_| {}).unwrap();
        let past = SystemTime::now() - Duration::from_secs(1);
        adopt_old_target(&gate, &first, &gate, Some(past), |_| {});
        assert!(gate.join("target/debug/warm").is_file());
        assert!(!first.target().exists());
        drop(older);

        adopt_old_target(&gate, &first, &gate, None, |_| {});
        assert_eq!(
            fs::read_to_string(first.target().join("debug/warm")).unwrap(),
            "built"
        );
        assert!(!gate.join("target").exists());
        assert!(!gate.join("trees/brightfield-gate-1-99").exists());
        assert!(
            gate.join("trees/nightly-abc.x").is_dir(),
            "the nightly launcher's tree is its own"
        );

        // Once lane 1 has a target, a stray old one is left alone.
        fs::create_dir_all(gate.join("target")).unwrap();
        adopt_old_target(&gate, &first, &gate, None, |_| {});
        assert!(gate.join("target").is_dir());
        drop((first, second));
        fs::remove_dir_all(&gate).unwrap();
    }

    #[test]
    fn a_lanes_cleanup_and_prune_leave_the_other_lanes_tree_and_build_alone() {
        let dir = scratch("cleanup");
        let first = take(&dir, 2, POLL, None, "pull request 1", |_| {}).unwrap();
        let second = take(&dir, 2, POLL, None, "pull request 2", |_| {}).unwrap();
        let artifact = |lane: &Lane| {
            lane.target()
                .join("debug/deps/libmine-0123456789abcdef.rlib")
        };
        for lane in [&first, &second] {
            fs::create_dir_all(lane.trees().join("brightfield-gate-7-1")).unwrap();
            fs::create_dir_all(lane.target().join("debug/.fingerprint")).unwrap();
            fs::create_dir_all(artifact(lane).parent().unwrap()).unwrap();
            fs::write(artifact(lane), "built").unwrap();
        }
        let workspace = crate::prune::workspace_from_metadata(
            r#"{"packages":[{"id":"mine","name":"mine","source":null,"targets":[{"name":"mine"}]}],"resolve":{"nodes":[]}}"#,
        )
        .unwrap();

        assert_eq!(
            crate::prune::remove_stale_gate_trees(&first.trees(), &dir),
            1
        );
        crate::prune::after_run(&first.target(), Ok(workspace), |_| {});
        assert!(!first.trees().join("brightfield-gate-7-1").exists());
        assert!(!artifact(&first).exists());
        assert!(
            second.trees().join("brightfield-gate-7-1").is_dir(),
            "the other lane's running tree is kept"
        );
        assert!(
            artifact(&second).is_file(),
            "the other lane's build is kept"
        );
        drop((first, second));
        fs::remove_dir_all(&dir).unwrap();
    }

    /// The tickets in `dir`, in the order the cargo wrapper serves them.
    fn queue(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .map(|entries| {
                entries
                    .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    fn is_locked(path: &Path) -> bool {
        let file = fs::File::open(path).unwrap();
        matches!(file.try_lock(), Err(std::fs::TryLockError::WouldBlock))
    }

    #[test]
    fn the_nightlys_ticket_goes_ahead_of_gates_queued_earlier_and_is_locked_until_dropped() {
        let dir = scratch("ticket");
        // A gate the wrapper queued a moment ago, by its own naming.
        let earlier = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
            - 1;
        let gate = format!("1-{earlier:020}-1");
        fs::write(dir.join(&gate), "").unwrap();

        let ticket = Ticket::nightly(&dir).unwrap();
        let name = ticket
            .path()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let (rank, rest) = name.split_once('-').unwrap();
        let (nanos, pid) = rest.split_once('-').unwrap();
        assert_eq!(rank, "0");
        assert!(
            nanos.len() == 20 && nanos.bytes().all(|b| b.is_ascii_digit()),
            "{name}"
        );
        assert_eq!(pid, std::process::id().to_string());
        assert_eq!(queue(&dir), vec![name.clone(), gate.clone()]);
        assert!(is_locked(ticket.path()), "held while the nightly waits");

        drop(ticket);
        assert_eq!(queue(&dir), vec![gate], "removed once dropped");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_nightly_holds_its_ticket_while_it_waits_and_gives_it_up_with_the_lane() {
        let dir = scratch("nightly-wait");
        let (lanes, tickets) = (dir.join("lanes"), dir.join("gate-tickets"));
        let first = take(&lanes, 2, POLL, None, "pull request 1", |_| {}).unwrap();
        let second = take(&lanes, 2, POLL, None, "pull request 2", |_| {}).unwrap();
        let (wlanes, wtickets) = (lanes.clone(), tickets.clone());
        let waiter = std::thread::spawn(move || {
            take_ahead_of_gates(&wlanes, 2, Some(&wtickets), None, "the nightly", |_| {})
        });
        // The file is made a moment before it is locked, so wait for both.
        let give_up = std::time::Instant::now() + Duration::from_secs(10);
        let filed = loop {
            let found = queue(&tickets).pop().map(|name| tickets.join(name));
            if let Some(path) = found.filter(|path| is_locked(path)) {
                break path;
            }
            assert!(
                std::time::Instant::now() < give_up,
                "no locked ticket was filed while every lane was held"
            );
            std::thread::sleep(POLL);
        };
        assert!(
            filed
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("0-"),
            "{}",
            filed.display()
        );
        drop(second);
        let lane = waiter.join().unwrap().unwrap();
        assert_eq!(lane.number, 2);
        assert!(queue(&tickets).is_empty(), "given up with the lane taken");
        drop((first, lane));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_nightly_past_its_deadline_gives_up_its_ticket_too() {
        let dir = scratch("nightly-deadline");
        let (lanes, tickets) = (dir.join("lanes"), dir.join("gate-tickets"));
        let only = take(&lanes, 1, POLL, None, "pull request 1", |_| {}).unwrap();
        let soon = SystemTime::now() + Duration::from_millis(100);
        let refused =
            take_ahead_of_gates(&lanes, 1, Some(&tickets), Some(soon), "the nightly", |_| {})
                .unwrap_err();
        assert!(refused.contains("still held at the deadline"), "{refused}");
        assert!(queue(&tickets).is_empty());
        drop(only);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_nightly_that_cannot_file_a_ticket_says_so_and_still_takes_a_lane() {
        let dir = scratch("no-ticket");
        let blocker = dir.join("a-file");
        fs::write(&blocker, "").unwrap();
        let said = Mutex::new(Vec::<String>::new());
        let lane = take_ahead_of_gates(
            &dir.join("lanes"),
            1,
            Some(&blocker.join("gate-tickets")),
            None,
            "the nightly",
            |m| said.lock().unwrap().push(m.to_owned()),
        )
        .unwrap();
        assert_eq!(lane.number, 1);
        let said = said.into_inner().unwrap();
        assert!(
            said.len() == 1 && said[0].contains("outside the gate queue"),
            "{said:?}"
        );
        drop(lane);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_backstop_lock_is_one_at_a_time() {
        let gate = scratch("backstop");
        let held = backstop_lock(&gate, "pull request 1", |_| {}).unwrap();
        assert!(
            Lock::try_take(&gate.join("backstop.lock"), "pull request 2")
                .unwrap()
                .is_none()
        );
        drop(held);
        assert!(
            Lock::try_take(&gate.join("backstop.lock"), "pull request 2")
                .unwrap()
                .is_some()
        );
        fs::remove_dir_all(&gate).unwrap();
    }
}
