use super::{Action, FILTERS, Job, Palette, Report, Workspace, choose_field, count};
use pulse_ui::egui::*;

fn metric(value: Option<f64>) -> String {
    match value {
        None => "—".to_owned(),
        Some(n) if !n.is_finite() => "Overflow".to_owned(),
        Some(0.) => "0".to_owned(),
        Some(n) if !(0.0001..1e10).contains(&n.abs()) => format!("{n:.5e}"),
        Some(n) => format!("{n:.6}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_owned(),
    }
}

fn summary(ui: &mut Ui, t: Palette, report: &Report) {
    let number = |n| metric((report.numbers > 0).then_some(n));
    let metrics = [
        ("Matching rows", count(report.rows)),
        ("Numbers", count(report.numbers)),
        ("Blank", count(report.blanks)),
        (
            "Other text",
            count(report.rows - report.numbers - report.blanks),
        ),
        ("Minimum", number(report.min)),
        ("Maximum", number(report.max)),
        ("Sum", number(report.sum)),
        ("Mean", number(report.mean)),
    ];
    for row in metrics.chunks(4) {
        ui.columns(4, |columns| {
            for (ui, (label, value)) in columns.iter_mut().zip(row) {
                pulse_ui::panel(ui, t, |ui| {
                    ui.label(pulse_ui::small(t, *label));
                    ui.add(
                        Label::new(
                            RichText::new(value)
                                .font(pulse_ui::bold(18.))
                                .color(t.accent),
                        )
                        .truncate(),
                    )
                    .on_hover_text(value);
                });
            }
        });
    }
}

fn group_row(ui: &mut Ui, t: Palette, values: [&str; 5], header: bool) {
    pulse_ui::row(
        ui,
        t,
        &[
            (values[0], 0.29, Align::Min),
            (values[1], 0.15, Align::Max),
            (values[2], 0.16, Align::Max),
            (values[3], 0.20, Align::Max),
            (values[4], 0.20, Align::Max),
        ],
        header,
        false,
    )
    .on_hover_text(values.join("  ·  "));
}

impl Workspace {
    pub(super) fn analyze(&mut self, ui: &mut Ui, t: Palette, action: &mut Action) {
        ScrollArea::vertical().id_salt("analysis").show(ui, |ui| {
            pulse_ui::panel(ui, t, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label("Measure");
                    choose_field(ui, "measure", &self.info.fields, &mut self.study.field, 175.);
                    let mut grouping = self.study.group.is_some();
                    if ui.checkbox(&mut grouping, "Group by").changed() {
                        self.study.group = grouping.then_some(0);
                    }
                    if let Some(group) = &mut self.study.group {
                        choose_field(ui, "group", &self.info.fields, group, 155.);
                    }
                    if self.dirty() {
                        if ui.button("Review edits").clicked() {
                            *action = Action::Go(FILTERS);
                        }
                    } else if pulse_ui::primary(ui, t, "Analyze").clicked() {
                        *action = Action::Run(Job::Analyze(self.study));
                    }
                });
                ui.label(pulse_ui::small(t, if self.dirty() {
                    "Apply or undo the edited filters to analyze the view."
                } else {
                    "Summarize all matching rows. Calculations ignore blanks and values that aren’t finite numbers."
                }));
            });
            if let Some(report) = &self.report && report.study == self.study {
                summary(ui, t, report);
                if let Some(group) = report.study.group {
                    pulse_ui::panel(ui, t, |ui| {
                        ui.add(Label::new(pulse_ui::section(format!("Top groups  ·  {}", self.info.fields[group].name))).truncate());
                        ui.label(pulse_ui::small(t, "Up to 50 exact values, most rows first. Case and whitespace are significant."));
                        ui.spacing_mut().item_spacing.y = 2.;
                        group_row(ui, t, ["Group", "Rows", "Numbers", "Sum", "Mean"], true);
                        for g in &report.groups {
                            group_row(ui, t, [
                                if g.value.is_empty() { "(blank)" } else { &g.value },
                                &count(g.rows), &count(g.numbers), &metric(g.sum), &metric(g.mean),
                            ], false);
                        }
                    });
                }
            } else {
                let column = &self.info.fields[self.study.field];
                pulse_ui::panel(ui, t, |ui| {
                    ui.label(pulse_ui::section("Field in the original file"));
                    pulse_ui::property(ui, t, "Name", &column.name);
                    pulse_ui::property(ui, t, "Values", column.kind());
                    pulse_ui::property(ui, t, "Numbers", &count(column.numbers));
                    pulse_ui::property(ui, t, "Blanks", &count(self.info.rows - column.filled));
                });
            }
        });
    }
}
