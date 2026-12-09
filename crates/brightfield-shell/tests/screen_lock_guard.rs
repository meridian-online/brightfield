//! Window and GPU test entry points fail fast when the Mac's screen is locked.
//!
//! Uses `BRIGHTFIELD_TEST_SCREEN_LOCKED=1` (a strictly restrictive test hook) to exercise the
//! locked-screen branch of `MeridianApp::headless`, `ChartDoc::headless`,
//! `ProtocolDoc::headless`, `capture::headless_device`, and `VelloRenderer::new` without
//! locking the host display.

use std::ffi::OsString;
use std::sync::{Mutex, PoisonError};

use brightfield_protocol::layout::Flow;
use brightfield_render::screen_lock::SCREEN_LOCKED_ENV;
use brightfield_shell::app::ChartDoc;
use brightfield_shell::capture::{headless_device, render_export};
use brightfield_shell::design::Mode;
use brightfield_shell::pipeline::Composed;
use brightfield_shell::protocol::{ProtocolDoc, ProtocolInputs, ProtocolModel};
use brightfield_shell::window::{Boot, MeridianApp};

/// Serialise env-var mutations across tests in this binary so `cargo test` never races on
/// `SCREEN_LOCKED_ENV`.
static ENV_LOCK: Mutex<()> = Mutex::new(());

struct EnvGuard {
    previous: Option<OsString>,
}

impl EnvGuard {
    fn set(value: Option<&str>) -> Self {
        let previous = std::env::var_os(SCREEN_LOCKED_ENV);
        match value {
            Some(v) => std::env::set_var(SCREEN_LOCKED_ENV, v),
            None => std::env::remove_var(SCREEN_LOCKED_ENV),
        }
        Self { previous }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        match &self.previous {
            Some(v) => std::env::set_var(SCREEN_LOCKED_ENV, v),
            None => std::env::remove_var(SCREEN_LOCKED_ENV),
        }
    }
}

fn panic_text(payload: Box<dyn std::any::Any + Send>) -> String {
    if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_owned()
    } else {
        String::new()
    }
}

#[test]
fn headless_window_panics_immediately_when_screen_is_locked() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let _env = EnvGuard::set(Some("1"));

    let err = std::panic::catch_unwind(|| MeridianApp::headless(Boot::empty(), Mode::Light))
        .err()
        .expect("MeridianApp::headless must panic while screen is locked");
    let msg = panic_text(err);
    assert!(msg.contains("MeridianApp::headless"), "{msg}");
    assert!(msg.contains("CGSSessionScreenIsLocked = Yes"), "{msg}");
}

#[test]
fn headless_documents_panic_immediately_when_screen_is_locked() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let _env = EnvGuard::set(Some("1"));

    let chart_err = std::panic::catch_unwind(|| ChartDoc::headless(Composed::empty()))
        .err()
        .expect("ChartDoc::headless must panic while screen is locked");
    let chart_msg = panic_text(chart_err);
    assert!(chart_msg.contains("ChartDoc::headless"), "{chart_msg}");
    assert!(
        chart_msg.contains("CGSSessionScreenIsLocked = Yes"),
        "{chart_msg}"
    );

    let proto_err = std::panic::catch_unwind(|| {
        ProtocolDoc::headless(ProtocolModel::new(ProtocolInputs::empty(), Flow::Vertical))
    })
    .err()
    .expect("ProtocolDoc::headless must panic while screen is locked");
    let proto_msg = panic_text(proto_err);
    assert!(proto_msg.contains("ProtocolDoc::headless"), "{proto_msg}");
    assert!(
        proto_msg.contains("CGSSessionScreenIsLocked = Yes"),
        "{proto_msg}"
    );
}

#[test]
fn headless_gpu_device_and_vello_fail_immediately_when_screen_is_locked() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let _env = EnvGuard::set(Some("1"));

    let dev_err =
        headless_device().expect_err("capture::headless_device must fail while screen is locked");
    assert!(dev_err.contains("capture::headless_device"), "{dev_err}");
    assert!(
        dev_err.contains("CGSSessionScreenIsLocked = Yes"),
        "{dev_err}"
    );

    let vello_try_err = brightfield_render::VelloRenderer::try_new()
        .err()
        .expect("VelloRenderer::try_new must return Err while screen is locked");
    assert!(
        vello_try_err.contains("VelloRenderer::try_new"),
        "{vello_try_err}"
    );
    assert!(
        vello_try_err.contains("CGSSessionScreenIsLocked = Yes"),
        "{vello_try_err}"
    );

    let export_err = render_export(&Composed::empty(), 1.0)
        .expect_err("capture::render_export must return Err (not panic) while screen is locked");
    assert!(
        export_err.contains("CGSSessionScreenIsLocked = Yes"),
        "{export_err}"
    );

    let vello_err = std::panic::catch_unwind(brightfield_render::VelloRenderer::new)
        .err()
        .expect("VelloRenderer::new must panic while screen is locked");
    let vello_msg = panic_text(vello_err);
    assert!(vello_msg.contains("VelloRenderer::new"), "{vello_msg}");
    assert!(
        vello_msg.contains("CGSSessionScreenIsLocked = Yes"),
        "{vello_msg}"
    );
}

#[test]
fn headless_window_opens_when_screen_is_unlocked() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let _env = EnvGuard::set(None);

    let app = MeridianApp::headless(Boot::empty(), Mode::Light);
    assert!(app.front_door_is_live());
}
