//! A form for arc's `write-delimited`, which the window has none for yet: the
//! operation is arc's own, so a step made through this stand-in is recorded, run
//! and rewritten by arc as any other.

#![allow(dead_code)]

use std::collections::BTreeMap;

use brightfield_shell::destination_picker::draft_field;
use brightfield_shell::operation::{describe, Descriptions};
use brightfield_shell::operation_ui::{
    Begin, By, Draft, FormCx, FormEvent, Keeps, NameRule, OperationUi, Stage, Start,
};

use super::operations::{runner, OpWindow};
use super::writer::EVERYWHERE;

/// arc's name for the operation.
pub const WRITE_DELIMITED: &str = "write-delimited";

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let mut draft = Draft::empty(WRITE_DELIMITED);
    draft.on = b.table.map(str::to_string);
    Ok(draft)
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    draft_field(ui, draft, "path", false, EVERYWHERE, cx.protocol_dir)
}

/// The stand-in's slot.
pub static WRITE_DELIMITED_FORM: OperationUi = OperationUi {
    long_name: WRITE_DELIMITED,
    verb: "test-write-delimited",
    stage: Stage::Shape,
    icon: "download",
    starts: &[Start::DestinationModal {
        default_ext: "csv",
        allow_directory: true,
        allow_remote: true,
    }],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "written",
        from: By::Nothing,
        with_by: false,
    },
};

/// arc's own description of the operation, read once from the suite's runner.
pub fn descriptions() -> Descriptions {
    let description = describe(&runner(), WRITE_DELIMITED).expect("arc describes it");
    Descriptions::from_ready(BTreeMap::from([(WRITE_DELIMITED.to_string(), description)]))
}

/// Start the stand-in, which opens the Destination modal.
pub fn start(win: &mut OpWindow) {
    let ctx = win.ctx.clone();
    let started = win.app.start_operation_spec(
        &ctx,
        &WRITE_DELIMITED_FORM,
        WRITE_DELIMITED_FORM.starts[0],
        None,
    );
    assert!(started, "{:?}", win.said());
    win.settle();
    assert_eq!(win.app.open_overlay(), Some("destination"));
}
