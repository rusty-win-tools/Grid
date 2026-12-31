use super::{Action, Job, Palette, Workspace, choose_field};
use crate::data::{Filter, Op, Query, Sort};
use pulse_ui::egui::*;

impl Workspace {
    pub(super) fn filters(&mut self, ui: &mut Ui, t: Palette, action: &mut Action) {
        ui.horizontal_wrapped(|ui| {
            if pulse_ui::primary(ui, t, "Apply to table").clicked() {
                *action = Action::Run(Job::Apply(self.draft.clone()));
            }
            if ui
                .add_enabled(self.dirty(), Button::new("Undo edits"))
                .clicked()
            {
                self.draft = self.applied.clone();
            }
            if ui.button("Clear and apply").clicked() {
                *action = Action::Run(Job::Apply(Query::default()));
            }
        });
        ScrollArea::vertical().id_salt("conditions").show(ui, |ui| {
            pulse_ui::panel(ui, t, |ui| {
                ui.horizontal(|ui| {
                    ui.label(pulse_ui::section("Search"));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.checkbox(&mut self.draft.case_sensitive, "Match case for text");
                    });
                });
                ui.add(
                    TextEdit::singleline(&mut self.draft.search)
                        .hint_text("Contains this text in any field, including hidden fields")
                        .char_limit(2048)
                        .desired_width(f32::INFINITY),
                );
            });
            pulse_ui::panel(ui, t, |ui| {
                ui.horizontal(|ui| {
                    ui.label(pulse_ui::section("Match all conditions"));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add_enabled(
                                self.draft.filters.len() < 12,
                                Button::new("Add condition"),
                            )
                            .clicked()
                        {
                            self.draft.filters.push(Filter::default());
                        }
                    });
                });
                let mut remove = None;
                for (i, filter) in self.draft.filters.iter_mut().enumerate() {
                    ui.push_id(i, |ui| {
                        ui.horizontal(|ui| {
                            let width = ui.available_width();
                            choose_field(
                                ui,
                                "field",
                                &self.info.fields,
                                &mut filter.field,
                                width * 0.29,
                            );
                            ComboBox::from_id_salt("operator")
                                .width(176.)
                                .selected_text(filter.op.label())
                                .show_ui(ui, |ui| {
                                    for op in Op::ALL {
                                        ui.selectable_value(&mut filter.op, op, op.label());
                                    }
                                });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if pulse_ui::glyph_button(ui, "\u{e711}", "Remove condition")
                                    .clicked()
                                {
                                    remove = Some(i);
                                }
                                if filter.op.takes_value() {
                                    ui.add(
                                        TextEdit::singleline(&mut filter.value)
                                            .char_limit(2048)
                                            .hint_text("Value")
                                            .desired_width(f32::INFINITY),
                                    );
                                }
                            });
                        });
                    });
                }
                if let Some(i) = remove {
                    self.draft.filters.remove(i);
                }
                ui.label(pulse_ui::small(
                    t,
                    "Use up to 12 conditions. Numeric tests skip blanks and non-numbers.",
                ));
            });
            pulse_ui::panel(ui, t, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(pulse_ui::section("Order"));
                    let mut enabled = self.draft.sort.is_some();
                    if ui.checkbox(&mut enabled, "Sort by").changed() {
                        self.draft.sort = enabled.then(|| Sort {
                            numeric: self.info.fields[0].numeric(),
                            ..Default::default()
                        });
                    }
                    if let Some(sort) = &mut self.draft.sort {
                        if choose_field(ui, "sort", &self.info.fields, &mut sort.field, 175.) {
                            sort.numeric = self.info.fields[sort.field].numeric();
                        }
                        ui.checkbox(&mut sort.numeric, "Numeric");
                        ui.checkbox(&mut sort.descending, "Descending");
                    }
                });
                ui.label(pulse_ui::small(
                    t,
                    "Uncheck Sort by for file order. Numeric sorts put non-numbers last.",
                ));
            });
        });
    }
}
