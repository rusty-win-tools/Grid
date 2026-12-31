use super::{Action, FILTERS, Palette, Workspace, count};
use pulse_ui::egui::*;

impl Workspace {
    pub(super) fn fields(&mut self, ui: &mut Ui, t: Palette, action: &mut Action) {
        let visible = self.shown.iter().filter(|&&s| s).count();
        pulse_ui::panel(ui, t, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(pulse_ui::section("Export CSV"));
                ui.label(pulse_ui::small(
                    t,
                    format!("{} rows  ·  {visible} shown fields", count(self.rows.total)),
                ));
                if self.dirty() {
                    if ui.button("Review edits").clicked() {
                        *action = Action::Go(FILTERS);
                    }
                } else if ui
                    .add_enabled_ui(visible != 0, |ui| {
                        pulse_ui::primary(ui, t, "Save CSV…").clicked()
                    })
                    .inner
                {
                    *action = Action::Save;
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut self.protect_formulas, "Prefix potential formulas")
                    .on_hover_text(
                        "Adds an apostrophe before formula-like text. Turn off for exact raw text.",
                    );
                ui.checkbox(&mut self.bom, "UTF-8 BOM")
                    .on_hover_text("Helps Excel detect UTF-8 when opening the CSV.");
            });
            let note = if self.dirty() {
                "Apply or undo your filter edits before exporting."
            } else {
                "Exports the entire applied view in its current order, not just this page."
            };
            ui.label(pulse_ui::small(t, note));
        });
        pulse_ui::panel(ui, t, |ui| {
            ui.horizontal(|ui| {
                ui.label(pulse_ui::section("Fields"));
                ui.add(
                    TextEdit::singleline(&mut self.field_search)
                        .hint_text("Filter names")
                        .char_limit(120)
                        .desired_width((ui.available_width() - 224.).max(90.)),
                );
                if ui.button("Show all").clicked() {
                    self.shown.fill(true);
                    self.reset_horizontal = true;
                }
                if ui.button("Hide all").clicked() {
                    self.shown.fill(false);
                    self.reset_horizontal = true;
                }
            });
            let mut filter = pulse_ui::TextFilter::new(&self.field_search);
            let shown: Vec<_> = self
                .info
                .fields
                .iter()
                .enumerate()
                .filter_map(|(i, f)| filter.matches(&f.name).then_some(i))
                .collect();
            if shown.is_empty() {
                ui.label(pulse_ui::small(t, "No field names match."));
                return;
            }
            ui.label(pulse_ui::small(
                t,
                "Check fields for both table and CSV. Counts refer to the original file.",
            ));
            ui.spacing_mut().item_spacing.y = 4.;
            ScrollArea::vertical().id_salt("fields").show_rows(
                ui,
                pulse_ui::CONTROL,
                shown.len(),
                |ui, range| {
                    for &idx in &shown[range] {
                        let field = &self.info.fields[idx];
                        ui.push_id(idx, |ui| {
                            ui.horizontal(|ui| {
                                if ui.checkbox(&mut self.shown[idx], "").changed() {
                                    self.reset_horizontal = true;
                                }
                                if ui
                                    .button("Only")
                                    .on_hover_text("Show only this field")
                                    .clicked()
                                {
                                    self.shown.fill(false);
                                    self.shown[idx] = true;
                                    self.reset_horizontal = true;
                                }
                                let blanks = count(self.info.rows - field.filled);
                                let numbers = count(field.numbers);
                                let cells = [
                                    (field.name.as_str(), 0.36, Align::Min),
                                    (field.kind(), 0.16, Align::Min),
                                    (&format!("{numbers} numeric"), 0.24, Align::Max),
                                    (&format!("{blanks} blank"), 0.24, Align::Max),
                                ];
                                let width = ui.available_width();
                                let (rect, r) = ui.allocate_exact_size(
                                    vec2(width, pulse_ui::CONTROL),
                                    Sense::click(),
                                );
                                if r.clicked() {
                                    self.shown[idx] = !self.shown[idx];
                                    self.reset_horizontal = true;
                                }
                                if self.shown[idx] || r.hovered() {
                                    ui.painter().rect_filled(
                                        rect,
                                        4,
                                        if r.hovered() { t.hover } else { t.surface },
                                    );
                                }
                                r.on_hover_text(&field.name);
                                let mut x = rect.left();
                                for (text, part, align) in cells {
                                    let w = part * width;
                                    let cell = Rect::from_min_size(
                                        pos2(x, rect.top()),
                                        vec2(w, rect.height()),
                                    );
                                    pulse_ui::text(
                                        ui,
                                        cell.shrink2(vec2(8., 0.)),
                                        text,
                                        FontId::proportional(14.),
                                        t.ink,
                                        align,
                                    );
                                    x += w;
                                }
                            });
                        });
                    }
                },
            );
        });
    }
}
