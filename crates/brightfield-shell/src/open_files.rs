//! How many files this process, and each process it starts, may hold open.
//!
//! macOS gives a program it opens from the Finder or the Dock a soft limit of
//! 256 open files, where a terminal often allows far more. DuckDB can pass 256
//! by itself: a folder of some hundreds of CSV files read by column name holds
//! every file open at once, and the read fails with a message about the working
//! directory. The hard limit is well above that, and a process may raise its
//! own soft limit to it, so `main` does so before anything else. A child
//! process takes its limits from its parent, so the runs, discoveries and
//! scripts Brightfield starts have the raised limit as well.

/// The soft limit asked for. macOS refuses a process more than this on some
/// versions even where its hard limit reads as unlimited (`OPEN_MAX`).
#[cfg(unix)]
const WANTED: u64 = 10_240;

/// The soft limit to set over `soft` and `hard`, or `None` to leave it, where
/// `None` as an argument is no limit.
#[cfg(unix)]
fn raised(soft: Option<u64>, hard: Option<u64>) -> Option<u64> {
    let soft = soft?;
    let target = hard.map_or(WANTED, |hard| hard.min(WANTED));
    (target > soft).then_some(target)
}

/// Raise this process's soft limit on open files to [`WANTED`], or to its hard
/// limit where that is lower. A higher limit is left as it is, and so is one
/// the system refuses to change: Brightfield then runs under the limit it had.
#[cfg(unix)]
pub fn raise_limit() {
    use rustix::process::{getrlimit, setrlimit, Resource, Rlimit};
    let limit = getrlimit(Resource::Nofile);
    if let Some(target) = raised(limit.current, limit.maximum) {
        let _ = setrlimit(
            Resource::Nofile,
            Rlimit {
                current: Some(target),
                maximum: limit.maximum,
            },
        );
    }
}

/// Windows sets no such limit on a process's files.
#[cfg(not(unix))]
pub fn raise_limit() {}

#[cfg(all(test, unix))]
mod tests {
    use super::{raised, WANTED};

    #[test]
    fn a_low_limit_is_raised_as_far_as_the_hard_one_allows() {
        assert_eq!(raised(Some(256), None), Some(WANTED));
        assert_eq!(raised(Some(256), Some(1_048_576)), Some(WANTED));
        assert_eq!(raised(Some(256), Some(4_096)), Some(4_096));
    }

    #[test]
    fn a_limit_is_never_lowered() {
        assert_eq!(raised(Some(1_048_576), None), None);
        assert_eq!(raised(Some(WANTED), None), None);
        assert_eq!(raised(Some(256), Some(256)), None);
        assert_eq!(raised(None, None), None);
    }
}
