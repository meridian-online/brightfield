//! An operation that writes a file, for the tests of the Destination modal.
//! arc names no such operation among those the window offers, so this one is a
//! stand-in with a description of its own.

#![allow(dead_code)]

use std::collections::BTreeMap;

use brightfield_shell::destination_picker::{draft_field, DestinationOptions};
use brightfield_shell::operation::{Descriptions, OperationDescription, Parameter, ValueShape};
use brightfield_shell::operation_ui::{
    Begin, By, Draft, FormCx, FormEvent, Keeps, NameRule, OperationUi, Stage, Start,
};

use super::operations::OpWindow;

pub const EVERYWHERE: DestinationOptions = DestinationOptions {
    default_ext: "csv",
    allow_directory: true,
    allow_remote: true,
    inside_only: false,
};

pub const WRITER: &str = "test-write-file";

fn begin_writer(b: &Begin<'_>) -> Result<Draft, String> {
    let mut draft = Draft::empty(WRITER);
    draft.on = b.table.map(str::to_string);
    Ok(draft)
}

fn writer_form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    draft_field(ui, draft, "target", false, EVERYWHERE, cx.protocol_dir)
}

/// An operation that writes a file, whose output is not called `path`, so the
/// window must find it by arc's mark.
pub static WRITER_LIKE: OperationUi = OperationUi {
    long_name: WRITER,
    verb: WRITER,
    stage: Stage::Shape,
    icon: "download",
    starts: &[Start::DestinationModal {
        default_ext: "csv",
        allow_directory: true,
        allow_remote: true,
    }],
    begin: begin_writer,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(writer_form),
    name: NameRule {
        word: "written",
        from: By::Nothing,
        with_by: false,
    },
};

/// The descriptions of a window that offers [`WRITER_LIKE`].
pub fn descriptions() -> Descriptions {
    Descriptions::from_ready(BTreeMap::from([(WRITER.to_string(), description())]))
}

fn description() -> OperationDescription {
    OperationDescription {
        long_name: WRITER.to_string(),
        title: "Write a file".to_string(),
        sentence: String::new(),
        aliases: Vec::new(),
        summary: String::new(),
        reads: Vec::new(),
        parameters: vec![Parameter {
            key: "target".to_string(),
            description: "Where the file goes.".to_string(),
            offered: Vec::new(),
            shape: ValueShape::OutputPath,
            required: true,
        }],
        needed_together: Vec::new(),
    }
}

/// Start [`WRITER_LIKE`], which opens the Destination modal.
pub fn start_writer(win: &mut OpWindow) {
    let ctx = win.ctx.clone();
    let started = win
        .app
        .start_operation_spec(&ctx, &WRITER_LIKE, WRITER_LIKE.starts[0], None);
    assert!(started, "{:?}", win.said());
    win.settle();
    assert_eq!(win.app.open_overlay(), Some("destination"));
}
