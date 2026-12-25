//! What the window says and asks when a Protocol's steps need a downloaded asset pack this
//! machine does not have yet.
//!
//! `arc run --preflight-assets` ([`crate::assets::PreflightJob`]) sorts the packs a run needs
//! into those installed, those small enough to download without asking, those large enough to
//! ask about first, and those whose installed copy is damaged. From that report:
//!
//! - [`needed`] decides what a Run does before it hands the Protocol to `arc`: run at once,
//!   download without asking, with the title band's progress, or ask with the Download
//!   confirmation sheet. One sheet lists the large and small packs the run would download
//!   together, so a Protocol needing several large packs asks once
//!   (`a_large_pack_asks_and_the_sheet_lists_every_pack_to_download_once`).
//! - [`AssetConfirmSheet`] and [`body`] are that sheet: each pack with the steps that read it,
//!   the combined download and on-disk sizes, that arc checks the files' SHA-256 digests, the
//!   folder the packs go in and the free space there, and Cancel or Download & run.
//! - [`banner_headline`] and [`banner_ui`] draw the inline calm banner at the top of the canvas
//!   when a Protocol opened that needs a large pack it does not have: it names the pack and its
//!   size, and its Download & run asks with the same sheet. Opening a Protocol never downloads and
//!   never raises a sheet.
//! - [`DownloadProgress`] is what the title band's progress readout says while packs download.

use std::path::PathBuf;

use brightfield_workbench::chrome;

use crate::assets::{DownloadEvent, PreflightPack, PreflightReport};

/// The Download confirmation sheet's button that downloads the packs and runs the Protocol, and
/// the canvas banner's.
pub const DOWNLOAD_AND_RUN: &str = "Download & run";

/// The button on the Download confirmation sheet and missing-pack canvas banner that opens the
/// Downloaded assets sheet.
pub const MANAGE_DOWNLOADED_ASSETS: &str = crate::downloaded_assets::MANAGE_LABEL;

/// What the sheet says of the checks every downloaded file goes through.
pub const SHA256_VERIFIED: &str = "SHA-256 verified";

/// The sheet's title.
pub const CONFIRM_TITLE: &str = "Download data for this Protocol?";

/// The Download confirmation sheet: the packs a run of the Protocol in `protocol_dir` would
/// download, and where they would go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetConfirmSheet {
    /// The Protocol the run is of.
    pub protocol_dir: PathBuf,
    /// Every pack the run would download, the large ones first, in the order `arc` reports them.
    pub packs: Vec<PreflightPack>,
    /// The asset store the packs go in.
    pub assets_root: PathBuf,
    /// The free space on the asset store's volume, in bytes.
    pub free_bytes: u64,
}

impl AssetConfirmSheet {
    /// The sheet for a run of the Protocol in `dir` that `report` says needs packs downloaded.
    #[must_use]
    pub fn from_report(dir: PathBuf, report: &PreflightReport) -> Self {
        Self {
            protocol_dir: dir,
            packs: to_download(report),
            assets_root: report.assets_root.clone(),
            free_bytes: report.free_bytes,
        }
    }

    /// The bytes every listed pack downloads, together.
    #[must_use]
    pub fn download_bytes(&self) -> u64 {
        self.packs.iter().map(|p| p.download_bytes).sum()
    }

    /// The bytes every listed pack takes on disk once unpacked, together.
    #[must_use]
    pub fn unpacked_bytes(&self) -> u64 {
        self.packs.iter().map(|p| p.unpacked_bytes).sum()
    }

    /// Whether the unpacked packs fit in the free space the asset store's volume has.
    #[must_use]
    pub fn fits(&self) -> bool {
        self.unpacked_bytes() <= self.free_bytes
    }
}

/// What the analyst answered the Download confirmation sheet with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssetConfirmAction {
    /// Download every listed pack, then run the Protocol.
    DownloadAndRun,
    /// Open the Downloaded assets sheet instead of downloading now.
    ManageAssets,
    /// Download nothing and leave the Protocol unrun.
    Cancel,
}

/// What the analyst clicked on the missing-pack canvas banner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BannerAction {
    /// Start a Run (which opens the Download confirmation sheet).
    DownloadAndRun,
    /// Open the Downloaded assets sheet.
    ManageAssets,
    /// Start a Run, which asks for the missing secrets first.
    ConfigureAndRun,
    /// Open the Credentials sheet.
    ManageCredentials,
}

/// What a run needs done about packs before it is handed to `arc`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Needed {
    /// Every pack the run reads is installed: run now.
    Nothing,
    /// Download these packs without asking, then run. `force` downloads again a pack whose
    /// installed copy is damaged.
    Download {
        packs: Vec<PreflightPack>,
        force: bool,
    },
    /// Ask with the Download confirmation sheet first: at least one pack is at or over the
    /// auto-download threshold.
    Confirm,
}

/// What a run whose preflight answered `report` needs done before it starts.
///
/// A pin naming a revision this build's catalogue does not have is left to `arc`, whose refusal
/// says to upgrade: no download would help.
#[must_use]
pub fn needed(report: &PreflightReport) -> Needed {
    if !report.confirm_required.is_empty() {
        return Needed::Confirm;
    }
    let packs = to_download(report);
    if packs.is_empty() {
        return Needed::Nothing;
    }
    Needed::Download {
        force: !report.corrupt.is_empty(),
        packs,
    }
}

/// The packs `report` says a run would download: the large ones, the small ones, and any whose
/// installed copy is damaged, each once
/// (`a_large_pack_asks_and_the_sheet_lists_every_pack_to_download_once`).
fn to_download(report: &PreflightReport) -> Vec<PreflightPack> {
    let mut packs: Vec<PreflightPack> = Vec::new();
    for pack in report
        .confirm_required
        .iter()
        .chain(&report.auto_download)
        .chain(&report.corrupt)
    {
        if !packs.iter().any(|p| p.pack_id == pack.pack_id) {
            packs.push(pack.clone());
        }
    }
    packs
}

/// The canvas banner's headline over a Protocol needing the large `packs` it does not have:
/// `Needs <name> (<size>)`, the names joined when there are several.
#[must_use]
pub fn banner_headline(packs: &[PreflightPack]) -> String {
    let named: Vec<String> = packs
        .iter()
        .map(|p| {
            format!(
                "{} ({})",
                p.name,
                crate::protocol::human_bytes(p.download_bytes)
            )
        })
        .collect();
    let list = match named.as_slice() {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    };
    format!("Needs {list}")
}

/// What a step needing `pack` reads it for, in the sheet: `Step <name>: <reason>`, each step once.
fn used_by(pack: &PreflightPack) -> Vec<String> {
    let reason = pack.reasons.first().map(String::as_str);
    pack.steps
        .iter()
        .map(|step| match reason {
            Some(why) => format!("Step {step}: {why}"),
            None => format!("Step {step}"),
        })
        .collect()
}

/// Draw the Download confirmation sheet's body inside the window's modal layer. Answers the
/// button the analyst pressed this frame.
pub fn body(ui: &mut egui::Ui, sheet: &AssetConfirmSheet) -> Option<AssetConfirmAction> {
    use meridian_egui::MeridianUi as _;
    let gap = ui.tokens().section_gap;
    let sem = meridian_design::semantic(ui.visuals().dark_mode);
    let quiet = chrome::colour(sem.text.secondary);
    let mut action = None;
    ui.label(
        "This Protocol's steps read data that is downloaded once and kept on this computer for \
         every Protocol that needs it.",
    );
    ui.add_space(gap);
    for pack in &sheet.packs {
        ui.label(egui::RichText::new(&pack.name).strong());
        ui.label(
            egui::RichText::new(format!(
                "{} download · {} on disk",
                crate::protocol::human_bytes(pack.download_bytes),
                crate::protocol::human_bytes(pack.unpacked_bytes)
            ))
            .color(quiet),
        );
        for line in used_by(pack) {
            ui.label(egui::RichText::new(line).color(quiet));
        }
        ui.add_space(ui.tokens().space[2]);
    }
    if sheet.packs.len() > 1 {
        ui.label(format!(
            "Together: {} download · {} on disk",
            crate::protocol::human_bytes(sheet.download_bytes()),
            crate::protocol::human_bytes(sheet.unpacked_bytes())
        ));
    }
    ui.label(egui::RichText::new(SHA256_VERIFIED).strong())
        .on_hover_text("Every file is checked against its published SHA-256 digest before use");
    ui.add_space(gap);
    let font = egui::TextStyle::Monospace.resolve(ui.style());
    let room = ui.available_width();
    ui.label(
        egui::RichText::new(crate::preferences::elide_path(
            ui,
            &sheet.assets_root,
            &font,
            room,
        ))
        .monospace(),
    )
    .on_hover_text(sheet.assets_root.display().to_string());
    let free = format!(
        "{} free on this disk",
        crate::protocol::human_bytes(sheet.free_bytes)
    );
    if sheet.fits() {
        ui.label(egui::RichText::new(free).color(quiet));
    } else {
        ui.label(
            egui::RichText::new(format!("{free}: not enough for these packs"))
                .color(chrome::colour(meridian_design::viz::STATUS.critical)),
        );
    }
    ui.add_space(gap);
    ui.horizontal_wrapped(|ui| {
        let mut run =
            meridian_egui::Button::new(DOWNLOAD_AND_RUN).weight(meridian_egui::Weight::Primary);
        if !sheet.fits() {
            run = run.unavailable("There is not enough free space for these packs");
        }
        if meridian_egui::button(ui, run).clicked {
            action = Some(AssetConfirmAction::DownloadAndRun);
        }
        if meridian_egui::button(ui, meridian_egui::Button::new("Cancel")).clicked {
            action = Some(AssetConfirmAction::Cancel);
        }
        if meridian_egui::button(
            ui,
            meridian_egui::Button::new(MANAGE_DOWNLOADED_ASSETS)
                .weight(meridian_egui::Weight::Quiet),
        )
        .clicked
        {
            action = Some(AssetConfirmAction::ManageAssets);
        }
    });
    action
}

/// Draw the inline banner's contents at the top of the canvas for a Protocol that needs the large
/// `packs` it does not have, the `secrets` nothing supplies, or both, in one band: what it needs,
/// Configure & run when a secret is missing and Download & run otherwise (greyed with `refused`
/// where Run cannot act on the Protocol), and the sheets that manage each.
pub fn banner_ui(
    ui: &mut egui::Ui,
    packs: &[PreflightPack],
    secrets: &[String],
    refused: Option<&str>,
) -> Option<BannerAction> {
    let sem = meridian_design::semantic(ui.visuals().dark_mode);
    ui.label(egui::RichText::new(combined_headline(packs, secrets)).strong());
    let body = match (packs.is_empty(), secrets.is_empty()) {
        (false, true) => {
            "Its steps read data this computer has not downloaded yet. Nothing downloads until \
             you say so."
        }
        (true, false) => {
            "Its steps read secrets nothing supplies yet. Run asks for them first; nothing is \
             read from your Keychain until then."
        }
        _ => {
            "Its steps read secrets nothing supplies yet and data this computer has not \
             downloaded. Run asks for both first."
        }
    };
    ui.label(egui::RichText::new(body).color(chrome::colour(sem.text.secondary)));
    let mut action = None;
    ui.horizontal_wrapped(|ui| {
        let (run_label, run_action) = if secrets.is_empty() {
            (DOWNLOAD_AND_RUN, BannerAction::DownloadAndRun)
        } else {
            (
                crate::secrets_run_sheet::CONFIGURE_AND_RUN,
                BannerAction::ConfigureAndRun,
            )
        };
        let mut button = meridian_egui::Button::new(run_label);
        if let Some(reason) = refused {
            button = button.unavailable(reason);
        }
        let drawn = meridian_egui::button(ui, button);
        if let (Some(anchor), Some(reason)) = (drawn.pointed_unavailable, refused) {
            let _ = meridian_egui::Popover::show_reason(
                ui.ctx(),
                "missing-packs-run-reason",
                anchor,
                reason,
                None,
            );
        }
        if drawn.clicked {
            action = Some(run_action);
        }
        if !secrets.is_empty()
            && meridian_egui::button(
                ui,
                meridian_egui::Button::new(crate::credentials_sheet::MANAGE_LABEL)
                    .weight(meridian_egui::Weight::Quiet),
            )
            .clicked
        {
            action = Some(BannerAction::ManageCredentials);
        }
        if !packs.is_empty()
            && meridian_egui::button(
                ui,
                meridian_egui::Button::new(MANAGE_DOWNLOADED_ASSETS)
                    .weight(meridian_egui::Weight::Quiet),
            )
            .clicked
        {
            action = Some(BannerAction::ManageAssets);
        }
    });
    action
}

/// The canvas banner's headline for a Protocol missing `secrets`: `Needs 2 secrets (A, B)`, or
/// `Needs a secret (A)`.
#[must_use]
pub fn secrets_headline(secrets: &[String]) -> String {
    match secrets {
        [] => String::new(),
        [one] => format!("Needs a secret ({one})"),
        many => format!("Needs {} secrets ({})", many.len(), many.join(", ")),
    }
}

/// One headline for what the banner names: the packs, the secrets, or both joined.
#[must_use]
pub fn combined_headline(packs: &[PreflightPack], secrets: &[String]) -> String {
    match (packs.is_empty(), secrets.is_empty()) {
        (false, true) => banner_headline(packs),
        (true, _) => secrets_headline(secrets),
        (false, false) => format!(
            "{} and {}",
            banner_headline(packs),
            secrets_headline(secrets).trim_start_matches("Needs ")
        ),
    }
}

/// Which part of a pack's download is under way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadPhase {
    /// Its bytes are arriving.
    Downloading,
    /// Its files are being checked against their digests.
    Verifying,
    /// Its archive is being unpacked.
    Extracting,
}

/// What the title band says of the packs downloading for a run: the pack under way, how much of
/// it has arrived, and how many packs the run is waiting on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadProgress {
    /// The pack under way.
    pub pack_id: String,
    /// Its display name.
    pub name: String,
    /// The bytes of it that have arrived.
    pub downloaded: u64,
    /// The bytes it downloads in all; 0 before `arc` says.
    pub total: u64,
    /// Which part of its download is under way.
    pub phase: DownloadPhase,
    /// The packs downloading for this run, in order, by id and display name.
    pub packs: Vec<(String, String)>,
}

impl DownloadProgress {
    /// Progress at the start of downloading `packs`, before `arc` has reported.
    #[must_use]
    pub fn starting(packs: &[PreflightPack]) -> Self {
        let first = packs.first();
        Self {
            pack_id: first.map(|p| p.pack_id.clone()).unwrap_or_default(),
            name: first.map(|p| p.name.clone()).unwrap_or_default(),
            downloaded: 0,
            total: first.map_or(0, |p| p.download_bytes),
            phase: DownloadPhase::Downloading,
            packs: packs
                .iter()
                .map(|p| (p.pack_id.clone(), p.name.clone()))
                .collect(),
        }
    }

    /// Take in one event of `arc assets pull --json`'s stream.
    pub fn apply(&mut self, event: &DownloadEvent) {
        match event {
            DownloadEvent::PackStart {
                pack_id,
                download_bytes,
                ..
            } => {
                self.switch_to(pack_id);
                self.downloaded = 0;
                self.total = *download_bytes;
                self.phase = DownloadPhase::Downloading;
            }
            DownloadEvent::PackProgress {
                pack_id,
                downloaded_bytes,
                total_bytes,
                ..
            } => {
                self.switch_to(pack_id);
                self.downloaded = *downloaded_bytes;
                if *total_bytes > 0 {
                    self.total = *total_bytes;
                }
                self.phase = DownloadPhase::Downloading;
            }
            DownloadEvent::PackVerifying { pack_id } => {
                self.switch_to(pack_id);
                self.phase = DownloadPhase::Verifying;
            }
            DownloadEvent::PackExtracting { pack_id } => {
                self.switch_to(pack_id);
                self.phase = DownloadPhase::Extracting;
            }
            DownloadEvent::PackComplete { .. } | DownloadEvent::PackError { .. } => {}
        }
    }

    fn switch_to(&mut self, pack_id: &str) {
        if self.pack_id == pack_id {
            return;
        }
        self.pack_id = pack_id.to_string();
        self.name = self
            .packs
            .iter()
            .find(|(id, _)| id == pack_id)
            .map_or_else(|| pack_id.to_string(), |(_, name)| name.clone());
    }

    /// How much of the pack under way has arrived, as a whole percentage; `None` before its size
    /// is known.
    #[must_use]
    pub fn percent(&self) -> Option<u8> {
        if self.total == 0 {
            return None;
        }
        let pct = (self.downloaded.min(self.total) * 100) / self.total;
        Some(u8::try_from(pct).unwrap_or(100))
    }

    /// The words before the percentage: `Downloading <pack>`, `Verifying <pack>` or
    /// `Unpacking <pack>`, with `(2 of 3)` when the run waits on several.
    #[must_use]
    pub fn label(&self) -> String {
        let verb = match self.phase {
            DownloadPhase::Downloading => "Downloading",
            DownloadPhase::Verifying => "Verifying",
            DownloadPhase::Extracting => "Unpacking",
        };
        let place = if self.packs.len() > 1 {
            let at = self
                .packs
                .iter()
                .position(|(id, _)| *id == self.pack_id)
                .map_or(1, |i| i + 1);
            format!(" ({at} of {})", self.packs.len())
        } else {
            String::new()
        };
        format!("{verb} {}{place}", self.name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pack(id: &str, bytes: u64) -> PreflightPack {
        PreflightPack {
            pack_id: id.into(),
            name: format!("Pack {id}"),
            policy: "rolling".into(),
            rev: "2026-01".into(),
            pack_sha256: "0".repeat(64),
            download_bytes: bytes,
            unpacked_bytes: bytes * 2,
            steps: vec!["load".into()],
            reasons: vec!["reads addresses".into()],
            pull: id.into(),
        }
    }

    fn report() -> PreflightReport {
        PreflightReport {
            assets_root: PathBuf::from("/assets"),
            free_bytes: 10_000,
            threshold_bytes: 1_000,
            satisfied: Vec::new(),
            auto_download: Vec::new(),
            confirm_required: Vec::new(),
            corrupt: Vec::new(),
            unknown_pins: Vec::new(),
        }
    }

    #[test]
    fn a_large_pack_asks_and_the_sheet_lists_every_pack_to_download_once() {
        let mut r = report();
        r.confirm_required = vec![pack("big", 2_000)];
        r.auto_download = vec![pack("small", 10)];
        r.corrupt = vec![pack("small", 10)];
        assert_eq!(needed(&r), Needed::Confirm);
        let sheet = AssetConfirmSheet::from_report(PathBuf::from("/p"), &r);
        let ids: Vec<&str> = sheet.packs.iter().map(|p| p.pack_id.as_str()).collect();
        assert_eq!(ids, ["big", "small"]);
        assert_eq!(sheet.download_bytes(), 2_010);
        assert_eq!(sheet.unpacked_bytes(), 4_020);
        assert!(sheet.fits());
    }

    #[test]
    fn small_and_damaged_packs_download_without_asking() {
        let mut r = report();
        assert_eq!(needed(&r), Needed::Nothing);
        r.auto_download = vec![pack("small", 10)];
        assert_eq!(
            needed(&r),
            Needed::Download {
                packs: vec![pack("small", 10)],
                force: false
            }
        );
        r.corrupt = vec![pack("bad", 10)];
        assert!(matches!(needed(&r), Needed::Download { force: true, packs } if packs.len() == 2));
    }

    #[test]
    fn the_banner_names_each_pack_with_its_download_size() {
        assert_eq!(banner_headline(&[pack("a", 2048)]), "Needs Pack a (2.0 KB)");
        assert_eq!(
            banner_headline(&[pack("a", 2048), pack("b", 10), pack("c", 3 * 1024 * 1024)]),
            "Needs Pack a (2.0 KB), Pack b (10 B) and Pack c (3.0 MB)"
        );
    }

    #[test]
    fn progress_follows_the_stream_across_packs() {
        let mut p = DownloadProgress::starting(&[pack("a", 100), pack("b", 400)]);
        assert_eq!(p.label(), "Downloading Pack a (1 of 2)");
        assert_eq!(p.percent(), Some(0));
        p.apply(&DownloadEvent::PackProgress {
            pack_id: "a".into(),
            downloaded_bytes: 50,
            total_bytes: 100,
            bytes_per_sec: 0,
        });
        assert_eq!(p.percent(), Some(50));
        p.apply(&DownloadEvent::PackStart {
            pack_id: "b".into(),
            rev: "r".into(),
            download_bytes: 400,
            unpacked_bytes: 400,
        });
        assert_eq!(p.label(), "Downloading Pack b (2 of 2)");
        assert_eq!(p.percent(), Some(0));
        p.apply(&DownloadEvent::PackVerifying {
            pack_id: "b".into(),
        });
        assert_eq!(p.label(), "Verifying Pack b (2 of 2)");
    }
}
