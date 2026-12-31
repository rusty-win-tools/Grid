mod analyze;
mod fields;
mod filters;
mod source;
mod table;

use crate::{
    data::{Column, Export, Info, Page, Query, Report, Study},
    input::{self, EXTENSIONS, Format, Source},
    jobs::{Job, Output, Worker},
};
use pulse_ui::{
    Palette, Shell, eframe,
    egui::{self, *},
};
use std::{path::Path, time::Duration};

const OPEN: usize = 0;
const TABLE: usize = 1;
const FILTERS: usize = 2;
const ANALYZE: usize = 3;
const FIELDS: usize = 4;
const PAGES: &[(&str, &str)] = &[
    ("\u{e8e5}", "Open"),
    ("\u{e80a}", "Table"),
    ("\u{e71c}", "Filter & sort"),
    ("\u{e9d2}", "Analyze"),
    ("\u{e74e}", "Fields & export"),
];

#[derive(Default)]
enum Action {
    #[default]
    None,
    Go(usize),
    Browse,
    Save,
    Run(Job),
}

struct Workspace {
    info: Info,
    rows: Page,
    shown: Vec<bool>,
    draft: Query,
    applied: Query,
    study: Study,
    report: Option<Report>,
    field_search: String,
    protect_formulas: bool,
    bom: bool,
    jump: String,
    jump_target: Option<u64>,
    scroll_to: Option<u64>,
    reset_horizontal: bool,
    width: f32,
    focus_search: bool,
}

impl Workspace {
    fn new(info: Info, rows: Page) -> Self {
        let field = info.fields.iter().position(Column::numeric).unwrap_or(0);
        Self {
            shown: vec![true; info.fields.len()],
            info,
            rows,
            draft: Query::default(),
            applied: Query::default(),
            study: Study { field, group: None },
            report: None,
            field_search: String::new(),
            protect_formulas: true,
            bom: true,
            jump: String::new(),
            jump_target: None,
            scroll_to: Some(0),
            reset_horizontal: true,
            width: 170.,
            focus_search: false,
        }
    }

    fn visible(&self) -> Vec<usize> {
        self.shown
            .iter()
            .enumerate()
            .filter_map(|(i, &show)| show.then_some(i))
            .collect()
    }

    fn dirty(&self) -> bool {
        self.draft != self.applied
    }

    fn status(&self, ui: &mut Ui, t: Palette) {
        ui.horizontal(|ui| {
            let rows = if self.applied.active() {
                format!(
                    "{} of {} rows",
                    count(self.rows.total),
                    count(self.info.rows)
                )
            } else {
                format!("{} rows", count(self.info.rows))
            };
            pulse_ui::badge(ui, t, &rows);
            ui.label(pulse_ui::small(
                t,
                format!("{} fields", self.info.fields.len()),
            ));
            if self.dirty() {
                ui.colored_label(t.warning, "Unapplied edits");
            }
            let mut name = filename(&self.info.path);
            if let Some(sheet) = &self.info.sheet {
                name.push_str("  /  ");
                name.push_str(sheet);
            }
            ui.add(Label::new(pulse_ui::small(t, name)).truncate())
                .on_hover_text(self.info.path.display().to_string());
        });
    }
}

pub struct Grid {
    shell: Shell,
    worker: Worker,
    page: usize,
    source: Option<Source>,
    sample: Vec<Vec<String>>,
    table: Option<Workspace>,
    cell: Option<(u64, String, String)>,
    error: Option<String>,
    expanded_error: bool,
    closing: bool,
}

impl Grid {
    pub fn new(cc: &eframe::CreationContext<'_>, shell: Shell) -> Self {
        Self {
            worker: Worker::new(shell.dir.clone(), &cc.egui_ctx),
            shell,
            page: OPEN,
            source: None,
            sample: Vec::new(),
            table: None,
            cell: None,
            error: None,
            expanded_error: false,
            closing: false,
        }
    }

    fn receive(&mut self, output: Output) {
        match output {
            Output::Inspected(source) => {
                self.sample.clear();
                if let Format::Text { dialect, sample } = &source.format {
                    self.sample = input::sample(sample, *dialect, source.skip);
                }
                self.source = Some(source);
                self.page = OPEN;
            }
            Output::Opened(info, page) => {
                self.table = Some(Workspace::new(info, page));
                self.page = TABLE;
            }
            Output::Closed => {
                self.table = None;
                self.source = None;
                self.sample.clear();
                self.page = OPEN;
            }
            Output::Saved(path) => self.shell.notice(format!("Saved {}", path.display())),
            result => {
                let Some(view) = &mut self.table else { return };
                match result {
                    Output::Applied(query, page) => {
                        view.applied = query.clone();
                        view.draft = query;
                        view.rows = page;
                        view.jump.clear();
                        view.jump_target = None;
                        view.scroll_to = Some(0);
                        view.report = None;
                        self.page = TABLE;
                    }
                    Output::Page(page) => {
                        view.rows = page;
                        view.scroll_to = Some(view.jump_target.take().unwrap_or(0));
                        view.jump.clear();
                    }
                    Output::Cell { row, field, value } => {
                        self.cell = Some((row, view.info.fields[field].name.clone(), value));
                    }
                    Output::Analyzed(report) => view.report = Some(report),
                    _ => unreachable!(),
                }
            }
        }
    }

    fn run(&mut self, job: Job) {
        self.error = None;
        self.expanded_error = false;
        if let Err(err) = self.worker.start(job) {
            self.error = Some(err.to_string());
        }
    }

    fn act(&mut self, action: Action, frame: &eframe::Frame) {
        match action {
            Action::None => (),
            Action::Run(job) => self.run(job),
            Action::Go(page) => self.page = page,
            Action::Browse => {
                if let Some(path) = rfd::FileDialog::new()
                    .set_parent(frame)
                    .set_title("Open a table in Rusty Grid")
                    .add_filter("Supported tables", EXTENSIONS)
                    .add_filter("Delimited text", &["csv", "tsv"])
                    .add_filter("Workbooks", &["xlsx", "xls", "xlsm", "xlsb", "ods"])
                    .add_filter("Parquet", &["parquet"])
                    .pick_file()
                {
                    self.run(Job::Inspect(path));
                }
            }
            Action::Save => {
                let Some(view) = &self.table else { return };
                let stem = view
                    .info
                    .path
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy();
                if let Some(path) = rfd::FileDialog::new()
                    .set_parent(frame)
                    .set_title("Export the applied view")
                    .add_filter("CSV file", &["csv"])
                    .set_file_name(format!("{stem}-view.csv"))
                    .save_file()
                {
                    self.run(Job::Export(Export {
                        path,
                        fields: view.visible(),
                        protect_formulas: view.protect_formulas,
                        bom: view.bom,
                    }));
                }
            }
        }
    }

    fn progress(&self, ui: &mut Ui, t: Palette) {
        let Some(start) = self.worker.running else {
            return;
        };
        ui.ctx().request_repaint_after(Duration::from_millis(100));
        let status = &self.worker.status;
        pulse_ui::panel(ui, t, |ui| {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new(status.stage).font(pulse_ui::bold(pulse_ui::BODY)));
                if status.records != 0 {
                    ui.label(pulse_ui::small(
                        t,
                        format!("{} rows", count(status.records)),
                    ));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if self.worker.stopping() {
                        ui.label("Stopping…");
                    } else if ui.button("Cancel").clicked() {
                        self.worker.stop();
                    }
                    ui.label(pulse_ui::small(
                        t,
                        format!("{}s", start.elapsed().as_secs()),
                    ));
                    if let Some(part) = status.fraction {
                        ui.label(pulse_ui::small(t, format!("{:.0}%", 100. * part)));
                    }
                });
            });
            if let Some(part) = status.fraction {
                pulse_ui::meter(ui, t, part, t.accent);
            }
        });
    }

    fn warning(&mut self, ui: &mut Ui, t: Palette) {
        let Some(message) = &self.error else { return };
        let mut dismiss = false;
        pulse_ui::panel(ui, t, |ui| {
            ui.horizontal(|ui| {
                dismiss = pulse_ui::glyph_button(ui, "\u{e711}", "Dismiss").clicked();
                if ui.button("Details").clicked() {
                    self.expanded_error = true;
                }
                ui.add(Label::new(RichText::new(message).color(t.danger)).truncate());
            });
        });
        if dismiss {
            self.error = None;
        }
    }

    fn dialogs(&mut self, ctx: &Context, t: Palette) {
        if self.expanded_error
            && let Some(message) = &self.error
        {
            self.expanded_error = !pulse_ui::dialog(ctx, t, "Operation failed", |ui| {
                ScrollArea::vertical().max_height(220.).show(ui, |ui| {
                    ui.add(Label::new(message).wrap().selectable(true));
                });
                ui.button("Close").clicked()
            });
        }
        if let Some((row, field, value)) = &self.cell {
            let close = pulse_ui::dialog(ctx, t, "Cell details", |ui| {
                ui.add(
                    Label::new(pulse_ui::small(
                        t,
                        format!("Source row {}  ·  {field}", count(*row)),
                    ))
                    .truncate(),
                );
                let end = value.floor_char_boundary(16 * 1024);
                ScrollArea::vertical().max_height(240.).show(ui, |ui| {
                    if value.is_empty() {
                        ui.label(pulse_ui::small(t, "Blank cell"));
                    } else {
                        ui.add(Label::new(&value[..end]).selectable(true).wrap());
                    }
                });
                if end < value.len() {
                    ui.label(pulse_ui::small(
                        t,
                        "Showing the first 16 KiB. Copy includes the entire value.",
                    ));
                }
                ui.horizontal(|ui| {
                    if pulse_ui::primary(ui, t, "Copy value").clicked() {
                        ctx.copy_text(value.clone());
                        return true;
                    }
                    ui.button("Close").clicked()
                })
                .inner
            });
            if close {
                self.cell = None;
            }
        }
    }

    fn shortcuts(&mut self, ctx: &Context, action: &mut Action) {
        let files = pulse_ui::dropped(ctx);
        if !files.is_empty() {
            if self.worker.busy() {
                self.shell
                    .notice("Finish or cancel the current operation, then drop the file again.");
            } else if files.len() != 1 {
                self.error = Some("Drop exactly one data file at a time.".to_owned());
            } else {
                self.cell = None;
                self.expanded_error = false;
                self.run(Job::Inspect(files.into_iter().next().unwrap()));
            }
            return;
        }
        if self.worker.busy()
            || self.cell.is_some()
            || self.expanded_error
            || ctx.memory(|m| m.top_modal_layer().is_some())
        {
            return;
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::O)) {
            *action = Action::Browse;
        }
        if let Some(view) = &mut self.table {
            if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::F)) {
                self.page = TABLE;
                view.focus_search = true;
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::E)) {
                self.page = FIELDS;
            }
        }
    }
}

impl eframe::App for Grid {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        if let Some(answer) = self.worker.poll() {
            match answer {
                Ok(output) => self.receive(output),
                Err(_) if self.worker.stopping() => self.shell.notice("Operation cancelled."),
                Err(error) => {
                    let message = format!("{error:#}");
                    self.error = Some(message[..message.floor_char_boundary(4096)].to_string());
                }
            }
        }
        if self.worker.busy() && ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.worker.stop();
            self.closing = true;
        }
        if self.closing && !self.worker.busy() {
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return;
        }
        self.shell
            .nav(ctx, &mut self.page, PAGES, "Ctrl+O  Open file");
        let t = self.shell.t;
        let mut action = Action::None;
        self.shortcuts(ctx, &mut action);
        pulse_ui::body(t).show(ctx, |ui| {
            let busy = self.worker.busy();
            ui.add_enabled_ui(!busy, |ui| {
                pulse_ui::header(ui, PAGES[self.page].1, |ui| {
                    if (self.page != OPEN || self.source.is_some())
                        && pulse_ui::primary(ui, t, "Open file")
                            .on_hover_text("Ctrl+O")
                            .clicked()
                    {
                        action = Action::Browse;
                    }
                    if self.table.is_some() {
                        if self.page == TABLE {
                            if ui.button("Export").on_hover_text("Ctrl+E").clicked() {
                                action = Action::Go(FIELDS);
                            }
                        } else if ui.button("View table").clicked() {
                            action = Action::Go(TABLE);
                        }
                        if ui
                            .button("Close table")
                            .on_hover_text("Discard the local index and view")
                            .clicked()
                        {
                            action = Action::Run(Job::Close);
                        }
                    }
                });
            });
            self.progress(ui, t);
            self.warning(ui, t);
            ui.add_enabled_ui(!busy, |ui| {
                if self.page == OPEN {
                    self.open_page(ui, t, &mut action);
                } else if let Some(view) = &mut self.table {
                    view.status(ui, t);
                    match self.page {
                        TABLE => view.table(ui, t, &mut action),
                        FILTERS => view.filters(ui, t, &mut action),
                        ANALYZE => view.analyze(ui, t, &mut action),
                        FIELDS => view.fields(ui, t, &mut action),
                        _ => (),
                    }
                } else {
                    pulse_ui::empty(
                        ui,
                        t,
                        PAGES[self.page].0,
                        "No table open",
                        "Choose an input or drop one data file to start.",
                    );
                    if ui.button("Open data").clicked() {
                        action = Action::Go(OPEN);
                    }
                }
            });
        });
        if !self.worker.busy() && !matches!(action, Action::None) {
            self.act(action, frame);
            ctx.request_repaint();
        }
        self.dialogs(ctx, t);
        self.shell.finish(ctx);
    }
}

fn filename(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

fn count(n: u64) -> String {
    let text = n.to_string();
    let mut out = String::new();
    for (idx, digit) in text.chars().enumerate() {
        if idx > 0 && (text.len() - idx).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

fn choose_field(ui: &mut Ui, id: &str, fields: &[Column], index: &mut usize, width: f32) -> bool {
    let before = *index;
    ComboBox::from_id_salt(id)
        .width(width)
        .truncate()
        .selected_text(&fields[*index].name)
        .show_ui(ui, |ui| {
            ui.set_max_width(310.);
            for (i, field) in fields.iter().enumerate() {
                ui.selectable_value(index, i, &field.name)
                    .on_hover_text(&field.name);
            }
        });
    before != *index
}
