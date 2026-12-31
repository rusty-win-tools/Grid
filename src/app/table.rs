use super::{ANALYZE, Action, FIELDS, FILTERS, Job, Palette, Workspace, count};
use crate::data::{Filter, PAGE_SIZE, Sort};
use pulse_ui::egui::*;

const HEIGHT: f32 = 32.;
const HEADER: f32 = 38.;
const GUTTER: f32 = 99.;

enum Hit {
    Cell(u64, usize),
    Sort(usize),
    Filter(usize),
    Analyze(usize),
    Hide(usize),
}

impl Workspace {
    fn navigate(&mut self, ui: &mut Ui, t: Palette, action: &mut Action) {
        let from = self.rows.offset;
        let end = from + self.rows.rows.len() as u64;
        let last = self.rows.total.saturating_sub(1) / PAGE_SIZE * PAGE_SIZE;
        let mut go = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.;
            ui.add_enabled_ui(from > 0, |ui| {
                if ui.button("First").clicked() {
                    go = Some(0);
                }
                if pulse_ui::glyph_button(ui, "\u{e76b}", "Previous page").clicked() {
                    go = Some(from.saturating_sub(PAGE_SIZE));
                }
            });
            ui.add_enabled_ui(from < last, |ui| {
                if pulse_ui::glyph_button(ui, "\u{e76c}", "Next page").clicked() {
                    go = Some(from + PAGE_SIZE);
                }
                if ui.button("Last").clicked() {
                    go = Some(last);
                }
            });
            ui.label(pulse_ui::small(
                t,
                format!("{}–{}", count(from + 1), count(end)),
            ));
            let jump = ui.add(
                TextEdit::singleline(&mut self.jump)
                    .hint_text("Row #")
                    .char_limit(26)
                    .desired_width(88.),
            );
            let target = self
                .jump
                .trim()
                .replace(',', "")
                .parse::<u64>()
                .ok()
                .filter(|&n| (1..=self.rows.total).contains(&n));
            let button = ui
                .add_enabled(target.is_some(), Button::new("Go"))
                .on_disabled_hover_text("Enter a row number in this view");
            if (button.clicked() || jump.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)))
                && let Some(n) = target
            {
                go = Some(n - 1);
            }
            ui.add(
                DragValue::new(&mut self.width)
                    .range(90.0..=440.0)
                    .speed(1.)
                    .prefix("Width "),
            )
            .on_hover_text("Drag to resize columns, or click to enter a width");
        });
        if let Some(row) = go {
            let offset = row / PAGE_SIZE * PAGE_SIZE;
            if offset == from {
                self.scroll_to = Some(row - from);
                self.jump.clear();
            } else {
                self.jump_target = Some(row - offset);
                *action = Action::Run(Job::Page(offset));
            }
        }
    }

    fn find(&mut self, ui: &mut Ui, t: Palette, action: &mut Action) {
        ui.horizontal(|ui| {
            let response = ui.add(
                TextEdit::singleline(&mut self.draft.search)
                    .hint_text("Find in all fields  ·  Ctrl+F")
                    .char_limit(2048)
                    .desired_width((ui.available_width() - 334.).max(90.))
                    .margin(Margin::symmetric(10, 8)),
            );
            if std::mem::take(&mut self.focus_search) {
                response.request_focus();
            }
            let enter = response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            if pulse_ui::glyph_button(ui, "\u{e711}", "Clear search and keep conditions").clicked()
            {
                self.draft.search.clear();
                *action = Action::Run(Job::Apply(self.draft.clone()));
            }
            if pulse_ui::primary(ui, t, "Apply").clicked() || enter {
                *action = Action::Run(Job::Apply(self.draft.clone()));
            }
            let conditions = self.draft.filters.len();
            let label = if conditions == 0 {
                "Filters".to_owned()
            } else {
                format!("Filters ({conditions})")
            };
            if ui.button(label).clicked() {
                *action = Action::Go(FILTERS);
            }
            if ui.button("Fields").clicked() {
                *action = Action::Go(FIELDS);
            }
        });
    }

    pub(super) fn table(&mut self, ui: &mut Ui, t: Palette, action: &mut Action) {
        pulse_ui::panel(ui, t, |ui| {
            self.find(ui, t, action);
            if self.rows.total == 0 {
                ui.add_space(12.);
                if self.info.rows == 0 {
                    ui.label("This table has field names but no data rows.");
                } else {
                    ui.label("No rows matched. Change the search or clear the filters.");
                    if ui.button("Clear search, conditions and sort").clicked() {
                        *action = Action::Run(Job::Apply(Default::default()));
                    }
                }
                return;
            }
            let fields = self.visible();
            if fields.is_empty() {
                ui.label("Every field is hidden.");
                if ui.button("Show all fields").clicked() {
                    self.shown.fill(true);
                }
                return;
            }
            self.navigate(ui, t, action);
            let mut scroll = ScrollArea::both()
                .id_salt("grid")
                .max_height(ui.available_height().max(95.))
                .auto_shrink([false, false]);
            if let Some(row) = self.scroll_to.take() {
                scroll = scroll.vertical_scroll_offset(row as f32 * HEIGHT);
            }
            if std::mem::take(&mut self.reset_horizontal) {
                scroll = scroll.horizontal_scroll_offset(0.);
            }
            let event = scroll
                .show_viewport(ui, |ui, viewport| self.draw(ui, t, viewport, &fields))
                .inner;
            match event {
                Some(Hit::Cell(row, field)) => *action = Action::Run(Job::Cell { row, field }),
                Some(Hit::Sort(field)) => {
                    self.draft.sort = match self.draft.sort {
                        Some(sort) if sort.field == field => (!sort.descending).then_some(Sort {
                            descending: true,
                            ..sort
                        }),
                        _ => Some(Sort {
                            field,
                            numeric: self.info.fields[field].numeric(),
                            descending: false,
                        }),
                    };
                    *action = Action::Run(Job::Apply(self.draft.clone()));
                }
                Some(Hit::Filter(field)) => {
                    self.draft.filters.push(Filter {
                        field,
                        ..Default::default()
                    });
                    *action = Action::Go(FILTERS);
                }
                Some(Hit::Analyze(field)) => {
                    self.study.field = field;
                    *action = Action::Go(ANALYZE);
                }
                Some(Hit::Hide(field)) => self.shown[field] = false,
                None => (),
            }
        });
    }

    // Keep the header and the position column fixed. Allocate space for a
    // bounded page, but lay out text and interactions only inside the viewport.
    fn draw(&self, ui: &mut Ui, t: Palette, viewport: Rect, fields: &[usize]) -> Option<Hit> {
        let origin = ui.max_rect().min;
        let window = viewport.translate(origin.to_vec2());
        let width = self.width;
        ui.set_min_size(vec2(
            GUTTER + width * fields.len() as f32,
            HEADER + self.rows.rows.len() as f32 * HEIGHT,
        ));
        let first = (viewport.top() / HEIGHT).floor() as usize;
        let end = ((viewport.bottom() / HEIGHT).ceil() as usize).min(self.rows.rows.len());
        let left = ((viewport.left() / width).floor() as usize).min(fields.len());
        let right = ((viewport.right() / width).ceil() as usize).min(fields.len());
        let xy = |col: usize, row: usize| {
            origin + vec2(GUTTER + width * col as f32, HEADER + HEIGHT * row as f32)
        };
        let clip = ui.clip_rect().intersect(window);
        let body =
            Rect::from_min_max(window.min + vec2(GUTTER, HEADER), window.max).intersect(clip);
        let mut hit = None;
        let saved = ui.clip_rect();
        ui.set_clip_rect(body);
        for i in first..end {
            let row = &self.rows.rows[i];
            let rect = Rect::from_min_size(
                pos2(window.left(), xy(0, i).y),
                vec2(window.width(), HEIGHT),
            );
            let hovered = ui.rect_contains_pointer(rect);
            if hovered || i.is_multiple_of(2) {
                ui.painter()
                    .rect_filled(rect, 0, if hovered { t.hover } else { t.surface });
            }
            for (col, &field) in fields.iter().enumerate().take(right).skip(left) {
                let rect = Rect::from_min_size(xy(col, i), vec2(width, HEIGHT));
                let area = rect.intersect(body);
                if !area.is_positive() {
                    continue;
                }
                let value = &row.cells[field];
                let response = ui.interact(area, ui.id().with((row.source, field)), Sense::click());
                if response.clicked() {
                    hit = Some(Hit::Cell(row.source, field));
                }
                if response.hovered() || response.has_focus() {
                    ui.painter().rect_stroke(
                        rect,
                        3,
                        Stroke::new(1_f32, t.accent),
                        StrokeKind::Inside,
                    );
                }
                response
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .on_hover_ui(|ui| {
                        ui.set_max_width(380.);
                        ui.label(pulse_ui::small(
                            t,
                            format!("Source row {}  ·  click to inspect", count(row.source)),
                        ));
                        ui.add(Label::new(value).wrap());
                    });
                let align = if self.info.fields[field].numeric() {
                    Align::Max
                } else {
                    Align::Min
                };
                pulse_ui::text(
                    ui,
                    rect.shrink2(vec2(10., 0.)),
                    value,
                    FontId::proportional(14.),
                    t.ink,
                    align,
                );
            }
        }
        let gutter = Rect::from_min_max(
            pos2(window.left(), body.top()),
            pos2(body.left(), body.bottom()),
        );
        ui.set_clip_rect(gutter.intersect(clip));
        ui.painter().rect_filled(gutter, 0, t.surface);
        for i in first..end {
            let rect =
                Rect::from_min_size(pos2(window.left(), xy(0, i).y), vec2(GUTTER - 12., HEIGHT));
            pulse_ui::text(
                ui,
                rect,
                &count(self.rows.offset + i as u64 + 1),
                pulse_ui::bold(13.),
                t.sub,
                Align::Max,
            );
        }
        let head = Rect::from_min_size(window.min, vec2(window.width(), HEADER));
        ui.set_clip_rect(clip);
        ui.painter().rect_filled(head, 4, t.hover);
        pulse_ui::text(
            ui,
            head.shrink2(vec2(12., 0.)),
            "Row",
            pulse_ui::bold(14.),
            t.sub,
            Align::Min,
        );
        let header = Rect::from_min_max(head.min + vec2(GUTTER, 0.), head.max).intersect(clip);
        ui.set_clip_rect(header);
        for (col, &field) in fields.iter().enumerate().take(right).skip(left) {
            let rect = Rect::from_min_size(pos2(xy(col, 0).x, head.top()), vec2(width, HEADER));
            let area = rect.intersect(header);
            if !area.is_positive() {
                continue;
            }
            let column = &self.info.fields[field];
            let response = ui.interact(area, ui.id().with(("header", field)), Sense::click());
            if response.clicked() {
                hit = Some(Hit::Sort(field));
            }
            response.context_menu(|ui| {
                if ui
                    .add_enabled(self.draft.filters.len() < 12, Button::new("Add condition"))
                    .clicked()
                {
                    hit = Some(Hit::Filter(field));
                    ui.close();
                }
                if ui.button("Analyze field").clicked() {
                    hit = Some(Hit::Analyze(field));
                    ui.close();
                }
                if ui.button("Hide field").clicked() {
                    hit = Some(Hit::Hide(field));
                    ui.close();
                }
            });
            if response.hovered() || response.has_focus() {
                ui.painter()
                    .rect_stroke(rect, 4, Stroke::new(1_f32, t.accent), StrokeKind::Inside);
            }
            response
                .on_hover_cursor(CursorIcon::PointingHand)
                .on_hover_ui(|ui| {
                    ui.set_max_width(350.);
                    ui.add(Label::new(&column.name).wrap());
                    ui.label(pulse_ui::small(
                        t,
                        format!("{}  ·  click to sort, right-click for more", column.kind()),
                    ));
                });
            let key = self.applied.sort.filter(|s| s.field == field);
            let mut label = rect.shrink2(vec2(10., 0.));
            if let Some(sort) = key {
                let arrow = if sort.descending {
                    "\u{e70d}"
                } else {
                    "\u{e70e}"
                };
                pulse_ui::text(
                    ui,
                    label,
                    arrow,
                    pulse_ui::symbol(13.),
                    t.accent,
                    Align::Max,
                );
                label.max.x -= 22.;
            }
            pulse_ui::text(
                ui,
                label,
                &column.name,
                pulse_ui::bold(14.),
                if key.is_some() { t.accent } else { t.ink },
                Align::Min,
            );
            ui.painter()
                .vline(rect.left(), rect.y_range(), Stroke::new(1_f32, t.line));
        }
        ui.set_clip_rect(saved);
        hit
    }
}
