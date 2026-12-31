use super::{Action, Format, Grid, Job, Palette, Source, count, filename};
use crate::input::{self, Dialect};
use pulse_ui::egui::*;

fn landing(ui: &mut Ui, t: Palette, action: &mut Action) {
    let hovered = ui.input(|i| !i.raw.hovered_files.is_empty());
    pulse_ui::card(t)
        .stroke(Stroke::new(1_f32, if hovered { t.accent } else { t.line }))
        .fill(if hovered { t.hover } else { t.panel })
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.vertical_centered(|ui| {
                ui.add_space(14.);
                ui.label(
                    RichText::new("\u{e8b7}")
                        .font(pulse_ui::symbol(38.))
                        .color(t.accent),
                );
                ui.label(RichText::new("Drop one file here").font(pulse_ui::bold(23.)));
                ui.label(pulse_ui::small(
                    t,
                    "CSV, TSV, Excel, OpenDocument or Parquet",
                ));
                ui.add_space(4.);
                if pulse_ui::primary(ui, t, "Choose file")
                    .on_hover_text("Ctrl+O")
                    .clicked()
                {
                    *action = Action::Browse;
                }
                ui.add_space(16.);
            });
        });
    ui.columns(2, |columns| {
        for (ui, (title, detail)) in columns.iter_mut().zip([
            ("Explore the full file", "Review the import settings, then search and sort every row. Analyze a field or group values by category."),
            ("Work locally", "Grid builds a private disk index without editing the source. Closing the table removes the index. Allow free space for a working copy."),
        ]) {
            pulse_ui::panel(ui, t, |ui| {
                ui.set_min_height(116.);
                ui.label(pulse_ui::section(title));
                ui.add(Label::new(pulse_ui::small(t, detail)).wrap());
            });
        }
    });
}

fn dialect_controls(ui: &mut Ui, dialect: &mut Dialect) {
    ui.horizontal_wrapped(|ui| {
        const SEPARATORS: [(u8, &str); 4] = [
            (b',', "Comma"),
            (b'\t', "Tab"),
            (b';', "Semicolon"),
            (b'|', "Pipe"),
        ];
        ui.label("Separator");
        ComboBox::from_id_salt("separator")
            .width(122.)
            .selected_text(
                SEPARATORS
                    .iter()
                    .find(|s| s.0 == dialect.separator)
                    .unwrap()
                    .1,
            )
            .show_ui(ui, |ui| {
                for (value, name) in SEPARATORS {
                    ui.selectable_value(&mut dialect.separator, value, name);
                }
            });
        ui.label("Quotes");
        ComboBox::from_id_salt("quote")
            .width(110.)
            .selected_text(match dialect.quote {
                Some(b'"') => "Double",
                Some(_) => "Single",
                None => "Off",
            })
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut dialect.quote, Some(b'"'), "Double");
                ui.selectable_value(&mut dialect.quote, Some(b'\''), "Single");
                ui.selectable_value(&mut dialect.quote, None, "Off");
            });
        ComboBox::from_id_salt("encoding")
            .width(166.)
            .selected_text(if dialect.windows_1252 {
                "Windows-1252"
            } else {
                "UTF-8 / BOM"
            })
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut dialect.windows_1252, false, "UTF-8 / BOM");
                ui.selectable_value(&mut dialect.windows_1252, true, "Windows-1252");
            });
    });
}

fn preview(ui: &mut Ui, t: Palette, rows: &[Vec<String>], header: bool) {
    pulse_ui::panel(ui, t, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(pulse_ui::section("Sample"));
            ui.label(pulse_ui::small(
                t,
                "First 64 KiB  ·  up to 5 records and 12 fields",
            ));
        });
        if rows.is_empty() {
            ui.label(pulse_ui::small(
                t,
                "No records left in this sample. Import to read beyond it.",
            ));
            return;
        }
        let width = rows.iter().map(Vec::len).max().unwrap_or_default() as f32 * 150.;
        ScrollArea::horizontal().id_salt("sample").show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.;
            for (index, row) in rows.iter().enumerate() {
                let (rect, _) = ui.allocate_exact_size(vec2(width, 28.), Sense::hover());
                let names = header && index == 0;
                if index.is_multiple_of(2) {
                    ui.painter().rect_filled(rect, 4, t.surface);
                }
                for (i, cell) in row.iter().enumerate() {
                    let r = Rect::from_min_size(
                        rect.min + vec2(i as f32 * 150. + 8., 0.),
                        vec2(134., 28.),
                    );
                    pulse_ui::text(
                        ui,
                        r,
                        cell,
                        if names {
                            pulse_ui::bold(14.)
                        } else {
                            FontId::proportional(14.)
                        },
                        if names { t.accent } else { t.ink },
                        Align::Min,
                    );
                }
            }
        });
    });
}

fn setup(
    ui: &mut Ui,
    t: Palette,
    source: &mut Source,
    rows: &mut Vec<Vec<String>>,
    action: &mut Action,
) {
    let old_skip = source.skip;
    pulse_ui::panel(ui, t, |ui| {
        ui.horizontal(|ui| {
            pulse_ui::badge(ui, t, &pulse_ui::bytes(source.size));
            ui.add(Label::new(pulse_ui::section(filename(&source.path))).truncate())
                .on_hover_text(source.path.display().to_string());
        });
        ui.add(Label::new(pulse_ui::small(t, source.path.display().to_string())).truncate());
        ui.separator();
        if !matches!(source.format, Format::Parquet { .. }) {
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut source.header, "First record contains field names");
                ui.add_space(12.);
                ui.label("Skip first");
                ui.add(
                    DragValue::new(&mut source.skip)
                        .speed(1.)
                        .range(0..=1_000_000),
                );
                ui.label("records");
            });
        }
        match &mut source.format {
            Format::Text { dialect, sample } => {
                let before = *dialect;
                dialect_controls(ui, dialect);
                if before != *dialect || source.skip != old_skip {
                    *rows = input::sample(sample, *dialect, source.skip);
                }
            }
            Format::Book { sheets, selected } => {
                ui.horizontal(|ui| {
                    ui.label("Worksheet");
                    ComboBox::from_id_salt("worksheet")
                        .width(260.)
                        .truncate()
                        .selected_text(&sheets[*selected])
                        .show_ui(ui, |ui| {
                            for (i, name) in sheets.iter().enumerate() {
                                ui.selectable_value(selected, i, name);
                            }
                        });
                    ui.label(pulse_ui::small(t, format!("{} sheets", sheets.len())));
                });
                ui.label(pulse_ui::small(
                    t,
                    "Uses saved cell values, not formulas. Completely empty rows are skipped.",
                ));
            }
            Format::Parquet { fields, rows } => {
                ui.label(format!(
                    "{} rows  ·  {} fields from the Parquet schema",
                    count(*rows),
                    fields.len()
                ));
            }
        }
        ui.horizontal_wrapped(|ui| {
            if pulse_ui::primary(ui, t, "Import table").clicked() {
                *action = Action::Run(Job::Import(source.clone()));
            }
            ui.label(pulse_ui::small(
                t,
                "Replaces the current view only after a successful import.",
            ));
        });
    });
    match &source.format {
        Format::Text { .. } => preview(ui, t, rows, source.header),
        Format::Parquet { fields, .. } => pulse_ui::panel(ui, t, |ui| {
            ui.label(pulse_ui::section("Schema"));
            ui.horizontal_wrapped(|ui| {
                for name in fields.iter().take(30) {
                    pulse_ui::badge(ui, t, &name.chars().take(60).collect::<String>());
                }
                if fields.len() > 30 {
                    ui.label(pulse_ui::small(t, format!("+ {} more", fields.len() - 30)));
                }
            });
        }),
        Format::Book { .. } => (),
    }
}

impl Grid {
    pub(super) fn open_page(&mut self, ui: &mut Ui, t: Palette, action: &mut Action) {
        ScrollArea::vertical().id_salt("open").show(ui, |ui| {
            if let Some(source) = &mut self.source {
                setup(ui, t, source, &mut self.sample, action);
            } else {
                landing(ui, t, action);
            }
        });
    }
}
