//! A window over a spec a test writes, driven by a pointer placed on data
//! values, for the clicks, hovers and regions a spec declares.

#![allow(dead_code)]

use brightfield_engine::coordinator::Coordinator;
use brightfield_engine::RecordBatch;
use brightfield_render::channel::Channel;
use brightfield_render::scale::Scale;
use brightfield_shell::design::Mode;
use brightfield_shell::legend::{act_of, dimmed, DrawnLegend, LegendPart};
use brightfield_shell::pipeline::live_spec;
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_spec::ast::SpecValue;

use super::harness::screen;

/// Shift, held while a click is made.
pub const SHIFT: egui::Modifiers = egui::Modifiers::SHIFT;
/// No key held.
pub const PLAIN: egui::Modifiers = egui::Modifiers::NONE;

/// A value on an axis: a category of a band, or a number.
#[derive(Clone, Copy)]
pub enum On {
    Band(&'static str),
    Number(f64),
}

pub struct Stage {
    pub app: MeridianApp,
    ctx: egui::Context,
    /// Kept so the spec's folder outlives the session.
    _folder: tempfile::TempDir,
}

impl Stage {
    /// Open `spec` in a window with a live session behind it.
    pub fn open(spec: &str) -> Self {
        let folder = tempfile::tempdir().expect("a folder");
        let path = folder.path().join("spec.yaml");
        std::fs::write(&path, spec).expect("written");
        let (live, composed) =
            live_spec(path.to_str().expect("utf-8 path")).expect("the spec loads live");
        let mut boot = Boot::charts(composed);
        boot.live = Some(live);
        boot.spec_path = Some(path);
        let mut stage = Self {
            app: MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light),
            ctx: egui::Context::default(),
            _folder: folder,
        };
        stage.frame(Vec::new());
        stage.frame(Vec::new());
        stage
    }

    pub fn frame(&mut self, events: Vec<egui::Event>) {
        let modifiers = events
            .iter()
            .find_map(|event| match event {
                egui::Event::PointerButton { modifiers, .. } => Some(*modifiers),
                _ => None,
            })
            .unwrap_or_default();
        let raw = egui::RawInput {
            screen_rect: Some(screen()),
            events,
            modifiers,
            ..Default::default()
        };
        let app = &mut self.app;
        let _ = self.ctx.run_ui(raw, |ui| app.draw(ui));
    }

    /// Where `x` and `y` are drawn on `plot`, on the screen.
    pub fn at(&self, plot: usize, x: On, y: On) -> egui::Pos2 {
        let doc = self.app.chart_doc();
        let raster = doc.raster_rect.expect("the page was drawn");
        let handle = &doc.composed.plots[plot];
        let place = |channel, on: On| {
            let scale: &Scale = handle.scales.get(channel).expect("the axis is drawn");
            match on {
                On::Band(name) => scale.map_category(name).expect("a category of the axis"),
                On::Number(value) => scale.map_f64(value),
            }
        };
        raster.min
            + egui::vec2(
                (handle.rect.x + place(Channel::X, x)) as f32,
                (handle.rect.y + place(Channel::Y, y)) as f32,
            )
    }

    fn button(pos: egui::Pos2, pressed: bool, modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        }
    }

    pub fn click(&mut self, pos: egui::Pos2, modifiers: egui::Modifiers) {
        self.frame(vec![
            egui::Event::PointerMoved(pos),
            Self::button(pos, true, modifiers),
        ]);
        self.frame(vec![Self::button(pos, false, modifiers)]);
        self.frame(Vec::new());
    }

    pub fn drag(&mut self, from: egui::Pos2, to: egui::Pos2) {
        self.frame(vec![
            egui::Event::PointerMoved(from),
            Self::button(from, true, PLAIN),
        ]);
        self.frame(vec![egui::Event::PointerMoved(to)]);
        self.frame(vec![Self::button(to, false, PLAIN)]);
        self.frame(Vec::new());
    }

    /// Turn the wheel over `pos`, and let the zoom settle.
    pub fn zoom(&mut self, pos: egui::Pos2, points: f32) {
        self.pass(pos);
        self.frame(vec![egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, points),
            phase: egui::TouchPhase::Move,
            modifiers: PLAIN,
        }]);
        self.frame(Vec::new());
        self.frame(Vec::new());
    }

    /// Move the pointer to `pos` and draw one frame, on which it is moving.
    pub fn pass(&mut self, pos: egui::Pos2) {
        self.frame(vec![egui::Event::PointerMoved(pos)]);
    }

    /// Move the pointer to `pos` and leave it there.
    pub fn rest(&mut self, pos: egui::Pos2) {
        self.pass(pos);
        self.frame(Vec::new());
        self.frame(Vec::new());
    }

    /// Take the pointer off the window.
    pub fn leave(&mut self) {
        self.frame(vec![egui::Event::PointerGone]);
        self.frame(Vec::new());
    }

    /// The clauses the selection `name` holds, as SQL.
    pub fn held(&mut self, name: &str) -> Vec<String> {
        self.coordinator()
            .session()
            .current_selections()
            .get(name)
            .map(|held| held.iter().map(|(_, clause)| clause.to_string()).collect())
            .unwrap_or_default()
    }

    /// What the plain value `name` is set to.
    pub fn value(&self, name: &str) -> Option<SpecValue> {
        self.app.chart_doc().param_value(name).cloned()
    }

    /// How many rows the query behind mark `mark` returns now.
    pub fn rows(&mut self, mark: usize) -> usize {
        self.coordinator()
            .chart_rows(mark)
            .expect("the mark's query runs")
            .iter()
            .map(RecordBatch::num_rows)
            .sum()
    }

    /// The legends the chart pane drew on the last frame, in the order it drew
    /// them: those at a plot's right, those that stand by themselves, then
    /// those under a plot.
    pub fn legends(&self) -> &[DrawnLegend] {
        &self.app.chart_doc().legends_drawn
    }

    /// The labels of the rows legend `legend` lists, in order.
    pub fn legend_labels(&self, legend: usize) -> Vec<String> {
        let spec = &self.legends()[legend].legend.spec;
        spec.labels().into_iter().map(str::to_string).collect()
    }

    /// Which rows of legend `legend` the page draws dimmed, in order: what the
    /// drawing reads, the clause the page was composed with.
    pub fn legend_dimmed(&self, legend: usize) -> Vec<bool> {
        let drawn = &self.legends()[legend];
        let composed = &self.app.chart_doc().composed;
        let held = act_of(composed, &drawn.legend, &drawn.plot_path).and_then(|a| a.held.as_ref());
        dimmed(&drawn.legend.spec.labels(), held)
    }

    /// The middle of the row labelled `label` of legend `legend`, on the
    /// screen.
    pub fn legend_entry(&self, legend: usize, label: &str) -> egui::Pos2 {
        let drawn = &self.legends()[legend];
        let at = drawn
            .legend
            .spec
            .labels()
            .iter()
            .position(|l| *l == label)
            .unwrap_or_else(|| panic!("no row {label}"));
        drawn
            .parts
            .iter()
            .find_map(|part| match part {
                LegendPart::Entry { index, rect } if *index == at => Some(rect.center()),
                _ => None,
            })
            .expect("the row is drawn")
    }

    /// The point `fraction` of the way along the ramp of legend `legend` from
    /// its low end, on the screen.
    pub fn legend_ramp(&self, legend: usize, fraction: f32) -> egui::Pos2 {
        self.legends()[legend]
            .parts
            .iter()
            .find_map(|part| match part {
                LegendPart::Ramp {
                    rect,
                    horizontal: true,
                    ..
                } => Some(egui::pos2(
                    rect.left() + fraction * rect.width(),
                    rect.center().y,
                )),
                LegendPart::Ramp {
                    rect,
                    horizontal: false,
                    ..
                } => Some(egui::pos2(
                    rect.center().x,
                    rect.bottom() - fraction * rect.height(),
                )),
                _ => None,
            })
            .expect("the legend draws a ramp")
    }

    /// The middle of step `step` of legend `legend`, counted from the lowest.
    pub fn legend_step(&self, legend: usize, step: usize) -> egui::Pos2 {
        self.legends()[legend]
            .parts
            .iter()
            .find_map(|part| match part {
                LegendPart::Step { index, rect } if *index == step => Some(rect.center()),
                _ => None,
            })
            .expect("the step is drawn")
    }

    fn coordinator(&mut self) -> &mut Coordinator {
        self.app
            .chart_doc_mut()
            .live_coordinator()
            .expect("a live document")
    }
}
