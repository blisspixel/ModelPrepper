use super::*;

#[derive(Clone, Copy, PartialEq)]
enum Destination {
    Library,
    Add,
    Reviews,
    Events,
    Settings,
    Switch,
    Create,
    Open,
}
use Destination::*;

impl Desktop {
    pub(super) fn navigation(&mut self, ui: &mut Ui, wide: bool, submit: &mut Option<Job>) {
        let selected = if self.in_vault {
            match &self.page {
                Page::Add => Add,
                Page::Report(r) => match **r {
                    Report::Settings(_) | Report::Locator(_) | Report::DesktopUpdate(_) => Settings,
                    Report::Events(_) => Events,
                    Report::Preview(_) | Report::Discovery(_) | Report::NewsInbox(_) => Add,
                    Report::List(_) | Report::Review(_) | Report::Local(_) => Reviews,
                    _ => Library,
                },
                Page::Confirm(..) | Page::Reopen(..) | Page::RetryLocal(_) | Page::Local(_) => {
                    Reviews
                }
                _ => Library,
            }
        } else if self.opening {
            Open
        } else {
            Create
        };
        let items: &[_] = if self.in_vault {
            &[
                (Library, "Library"),
                (Add, "Add model"),
                (Reviews, "Saved reviews"),
                (Events, "Source events"),
                (Settings, "Settings"),
                (Switch, "Switch vault"),
            ]
        } else {
            &[(Create, "New vault"), (Open, "Open existing")]
        };
        let editable = self.in_vault || matches!(self.page, Page::Start);
        if wide {
            ui.add_space(9.);
            ui.horizontal(brand);
            ui.add_space(28.);
            ui.label(
                RichText::new(if self.in_vault {
                    "WORKSPACE"
                } else {
                    "GET STARTED"
                })
                .size(11.)
                .color(colors(ui).muted),
            );
            ui.add_space(3.);
        }
        if editable {
            // Avoid a third tab spilling past the window with wider system
            // fonts. Keep the six destinations in three keyboard-ordered rows.
            let paired = !wide && ui.available_width() < 460.;
            for (index, &(dest, label)) in items.iter().enumerate() {
                if paired && index > 0 && index.is_multiple_of(2) {
                    ui.end_row();
                }
                let active = dest == selected;
                if dest == Switch && wide {
                    ui.add_space(14.);
                }
                let clicked = if wide {
                    nav_item(ui, dest, label, active)
                } else {
                    ui.selectable_label(active, label).clicked()
                };
                if clicked {
                    match dest {
                        Library => *submit = Some(Job::Open),
                        Add => self.navigate(Page::Add),
                        Settings => *submit = Some(Job::Settings),
                        Events => *submit = Some(Job::Events),
                        Reviews => *submit = Some(Job::List(None)),
                        Switch => {
                            self.in_vault = false;
                            self.opening = true;
                            self.forms = Forms {
                                config: self.forms.config.clone(),
                                revision: "main".into(),
                                language_override: self.forms.language_override.clone(),
                                language_unsaved: self.forms.language_unsaved,
                                update_preview: self.forms.update_preview,
                                ..Default::default()
                            };
                            self.navigate(Page::Start);
                        }
                        Create | Open => {
                            self.opening = dest == Open;
                            self.navigate(Page::Start);
                        }
                    }
                }
            }
        } else if wide {
            ui.label(
                RichText::new(if self.opening {
                    "Open existing"
                } else {
                    "New vault"
                })
                .color(colors(ui).ink),
            );
        }
        if wide {
            ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                ui.label(
                    RichText::new(concat!("v", env!("CARGO_PKG_VERSION")))
                        .size(13.)
                        .color(colors(ui).muted),
                );
                if self.in_vault {
                    ui.label(
                        RichText::new("Shortcuts: Ctrl/Cmd+1-5, R, Esc")
                            .size(11.)
                            .color(colors(ui).muted),
                    );
                }
                self.appearance.selector(ui, false);
                ui.add_space(6.);
                ui.painter().hline(
                    ui.max_rect().x_range(),
                    ui.cursor().bottom(),
                    Stroke::new(1., colors(ui).edge),
                );
            });
        }
    }
}

fn nav_item(ui: &mut Ui, dest: Destination, label: &str, selected: bool) -> bool {
    let (rect, res) = ui.allocate_exact_size(vec2(ui.available_width(), 42.), Sense::click());
    res.widget_info(|| WidgetInfo::selected(Role::Button, ui.is_enabled(), selected, label));
    let p = ui.painter();
    let c = colors(ui);
    if selected || res.hovered() {
        p.rect_filled(rect, 8, if selected { c.selected } else { c.hover });
    }
    if res.gained_focus() {
        res.scroll_to_me(None);
    }
    if res.has_focus() {
        p.rect_stroke(rect, 8, Stroke::new(2., c.focus), StrokeKind::Inside);
    }
    let fg = c.ink;
    let base = rect.left_center() + vec2(22., 0.);
    let line = Stroke::new(1.65, fg);
    let draw = |a, b| {
        p.line_segment([base + a, base + b], line);
    };
    match dest {
        Library => {
            for x in [-5., 5.] {
                for y in [-5., 5.] {
                    p.rect_stroke(
                        Rect::from_center_size(base + vec2(x, y), Vec2::splat(7.)),
                        2,
                        line,
                        StrokeKind::Middle,
                    );
                }
            }
        }
        Create | Add => {
            p.circle_stroke(base, 9., line);
            draw(vec2(-4., 0.), vec2(4., 0.));
            draw(vec2(0., -4.), vec2(0., 4.));
        }
        Events => {
            p.add(Shape::line(
                [
                    (-10., 0.),
                    (-6., 0.),
                    (-3., -8.),
                    (2., 8.),
                    (5., 0.),
                    (10., 0.),
                ]
                .map(|(x, y)| base + vec2(x, y))
                .to_vec(),
                line,
            ));
        }
        Settings => {
            for (y, x) in [(-6., 4.), (0., -4.), (6., 2.)] {
                draw(vec2(-9., y), vec2(x - 2., y));
                draw(vec2(x + 2., y), vec2(9., y));
                p.circle_stroke(base + vec2(x, y), 2., line);
            }
        }
        Reviews => {
            p.rect_stroke(
                Rect::from_center_size(base, vec2(15., 18.)),
                2,
                line,
                StrokeKind::Middle,
            );
            for y in [-4., 0., 4.] {
                draw(vec2(-4., y), vec2(if y == 4. { 1. } else { 4. }, y));
            }
        }
        Open => {
            p.add(Shape::closed_line(
                [
                    (-9., -7.),
                    (-2., -7.),
                    (1., -4.),
                    (9., -4.),
                    (9., 7.),
                    (-9., 7.),
                ]
                .map(|(x, y)| base + vec2(x, y))
                .to_vec(),
                line,
            ));
        }
        Switch => {
            for sign in [-1., 1.] {
                let pt = vec2(8., -4.) * sign;
                draw(vec2(-8., -4.) * sign, pt);
                draw(pt, pt + vec2(-4., -4.) * sign);
                draw(pt, pt + vec2(-4., 4.) * sign);
            }
        }
    }
    p.text(
        rect.left_center() + vec2(44., 0.),
        Align2::LEFT_CENTER,
        label,
        if selected {
            FontId::new(14., emphasis())
        } else {
            FontId::proportional(14.)
        },
        fg,
    );
    res.on_hover_cursor(CursorIcon::PointingHand).clicked()
}
