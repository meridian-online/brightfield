//! Hosted-runner pixel baseline handling for `brightfield-shell` snapshot tests.
//!
//! The reference machine is an Apple M5 Max: every committed baseline is drawn
//! on it, and on it every test keeps `kittest.toml`'s floor, with no pixel past
//! the per-pixel threshold. GitHub's hosted macOS runner renders through a
//! paravirtual adapter (`Apple Paravirtual device`) whose output drifts from
//! the reference Mac's baselines. Because the Mac Studio nightly already holds
//! every baseline to zero diff and hosted `test.yml` runs exist for clean-Mac
//! build and non-pixel checks, pixel snapshot comparisons are skipped on the
//! hosted runner's paravirtual adapter alone while rendering and structural
//! assertions still run. Every other GPU, the reference machine included, keeps
//! `kittest.toml`'s floor of zero.

#![allow(dead_code)]

use std::sync::OnceLock;

use egui_kittest::{Harness, SnapshotOptions, SnapshotResult};

/// The adapter name the hosted macOS runner's paravirtual GPU reports.
pub const HOSTED_RUNNER: &str = "Apple Paravirtual device";

/// Whether `name` identifies the hosted macOS runner's paravirtual GPU.
pub fn is_hosted_adapter(name: &str) -> bool {
    name == HOSTED_RUNNER
}

/// The name of the default wgpu adapter, or an empty string when there is
/// none. Asked once per test binary, and written to stderr then, past
/// libtest's capture, so a run's log names the GPU each binary rendered on,
/// failing or not.
pub fn adapter_name() -> &'static str {
    static NAME: OnceLock<String> = OnceLock::new();
    NAME.get_or_init(|| {
        brightfield_render::screen_lock::require_unlocked("gpu_jitter::adapter_name");
        use std::io::Write;
        use vello::wgpu;
        let instance = wgpu::Instance::default();
        let name =
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
                .map(|adapter| adapter.get_info().name)
                .unwrap_or_default();
        let _ = writeln!(std::io::stderr(), "wgpu default adapter: {name:?}");
        name
    })
}

/// Whether this process renders on the hosted macOS runner's paravirtual GPU,
/// where pixel baseline comparisons against the reference Mac's PNGs are
/// skipped.
pub fn is_hosted_runner() -> bool {
    brightfield_render::screen_lock::require_unlocked("gpu_jitter::is_hosted_runner");
    is_hosted_adapter(adapter_name())
}

/// Compare `image` against the committed baseline `name` under `kittest.toml`'s
/// floor. On the hosted macOS runner's paravirtual GPU, asserts the rendered
/// image is non-empty and skips the pixel comparison.
pub fn image_snapshot(image: &image::RgbaImage, name: impl Into<String>) {
    let name = name.into();
    if is_hosted_runner() {
        assert!(
            image.width() > 0 && image.height() > 0,
            "{name}: empty capture on hosted runner"
        );
        return;
    }
    egui_kittest::image_snapshot(image, name);
}

/// Compare `image` against the committed baseline `name` under `options`,
/// returning any diff error instead of panicking. On the hosted macOS runner's
/// paravirtual GPU, asserts the rendered image is non-empty and skips the pixel
/// comparison.
pub fn try_image_snapshot_options(
    image: &image::RgbaImage,
    name: impl Into<String>,
    options: &SnapshotOptions,
) -> SnapshotResult {
    let name = name.into();
    if is_hosted_runner() {
        assert!(
            image.width() > 0 && image.height() > 0,
            "{name}: empty capture on hosted runner"
        );
        return Ok(());
    }
    egui_kittest::try_image_snapshot_options(image, name, options)
}

/// Render `harness` and compare against the committed baseline `name` under
/// `kittest.toml`'s floor. On the hosted macOS runner's paravirtual GPU, still
/// runs the wgpu render pass and asserts a non-empty image, skipping only the
/// pixel comparison.
pub fn harness_snapshot<State>(harness: &mut Harness<'_, State>, name: impl Into<String>) {
    let name = name.into();
    if is_hosted_runner() {
        let image = harness
            .render()
            .unwrap_or_else(|e| panic!("render {name} on hosted runner: {e}"));
        assert!(
            image.width() > 0 && image.height() > 0,
            "{name}: empty render on hosted runner"
        );
        return;
    }
    harness.snapshot(name);
}

/// Render `harness` and compare against the committed baseline `name` under
/// `options`. On the hosted macOS runner's paravirtual GPU, still runs the
/// wgpu render pass and asserts a non-empty image, skipping only the pixel
/// comparison.
pub fn harness_snapshot_options<State>(
    harness: &mut Harness<'_, State>,
    name: impl Into<String>,
    options: &SnapshotOptions,
) {
    let name = name.into();
    if is_hosted_runner() {
        let image = harness
            .render()
            .unwrap_or_else(|e| panic!("render {name} on hosted runner: {e}"));
        assert!(
            image.width() > 0 && image.height() > 0,
            "{name}: empty render on hosted runner"
        );
        return;
    }
    harness.snapshot_options(name, options);
}
