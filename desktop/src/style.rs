use eframe::egui::{self, *};

#[derive(Clone, Copy)]
pub struct Palette {
    pub ink: Color32,
    pub muted: Color32,
    pub canvas: Color32,
    pub sidebar: Color32,
    pub panel: Color32,
    pub edge: Color32,
    pub hover: Color32,
    pub selected: Color32,
    pub focus: Color32,
    pub good: Color32,
    pub good_fill: Color32,
    pub caution: Color32,
    pub caution_fill: Color32,
}

impl Palette {
    pub fn new(dark: bool) -> Self {
        let gray = Color32::from_gray;
        let rgb = Color32::from_rgb;
        if dark {
            Self {
                ink: gray(244),
                muted: gray(180),
                canvas: gray(28),
                sidebar: gray(20),
                panel: gray(36),
                edge: gray(63),
                hover: gray(49),
                selected: gray(62),
                focus: rgb(150, 185, 255),
                good: rgb(142, 218, 162),
                good_fill: rgb(37, 62, 44),
                caution: rgb(255, 202, 127),
                caution_fill: rgb(67, 49, 30),
            }
        } else {
            Self {
                ink: gray(25),
                muted: gray(96),
                canvas: gray(255),
                sidebar: gray(248),
                panel: gray(255),
                edge: gray(226),
                hover: gray(241),
                selected: gray(231),
                focus: rgb(50, 90, 179),
                good: rgb(36, 107, 60),
                good_fill: rgb(230, 246, 233),
                caution: rgb(137, 70, 8),
                caution_fill: rgb(255, 242, 221),
            }
        }
    }
}

pub fn colors(ui: &Ui) -> Palette {
    Palette::new(ui.visuals().dark_mode)
}

pub fn emphasis() -> FontFamily {
    FontFamily::Name("emphasis".into())
}

// Prefer installed UI faces. Keep the bundled fonts for missing glyphs,
// minimal systems and desktop environments without these families.
fn typography(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    let mut bold = fonts.families[&FontFamily::Proportional].clone();
    let paths: &[(&str, &str, &str)] = if cfg!(windows) {
        &[(r"C:\Windows\Fonts", "segoeui.ttf", "seguisb.ttf")]
    } else if cfg!(target_os = "macos") {
        &[(
            "/System/Library/Fonts/Supplemental",
            "Arial.ttf",
            "Arial Bold.ttf",
        )]
    } else {
        &[
            (
                "/usr/share/fonts/noto",
                "NotoSans-Regular.ttf",
                "NotoSans-Bold.ttf",
            ),
            (
                "/usr/share/fonts/truetype/noto",
                "NotoSans-Regular.ttf",
                "NotoSans-Bold.ttf",
            ),
            (
                "/usr/share/fonts/truetype/dejavu",
                "DejaVuSans.ttf",
                "DejaVuSans-Bold.ttf",
            ),
            (
                "/usr/share/fonts/dejavu",
                "DejaVuSans.ttf",
                "DejaVuSans-Bold.ttf",
            ),
        ]
    };
    for (dir, body, title) in paths {
        let read = |name: &str| std::fs::read(std::path::Path::new(dir).join(name));
        if let (Ok(body), Ok(title)) = (read(body), read(title)) {
            fonts
                .font_data
                .insert("body".into(), FontData::from_owned(body).into());
            fonts
                .font_data
                .insert("titles".into(), FontData::from_owned(title).into());
            fonts
                .families
                .entry(FontFamily::Proportional)
                .or_default()
                .insert(0, "body".into());
            bold.insert(0, "titles".into());
            break;
        }
    }
    fonts.families.insert(emphasis(), bold);
    ctx.set_fonts(fonts);
}

pub fn install(ctx: &Context) {
    typography(ctx);
    ctx.options_mut(|o| o.fallback_theme = Theme::Light);
    ctx.all_styles_mut(|s| {
        let c = Palette::new(s.visuals.dark_mode);
        s.spacing.item_spacing = vec2(10., 10.);
        s.spacing.button_padding = vec2(15., 9.);
        s.spacing.interact_size.y = 36.;
        s.visuals.override_text_color = Some(c.ink);
        s.visuals.panel_fill = c.canvas;
        s.visuals.window_fill = c.panel;
        s.visuals.window_stroke = Stroke::new(1., c.edge);
        s.visuals.extreme_bg_color = c.canvas;
        s.visuals.faint_bg_color = c.hover;
        s.visuals.collapsing_header_frame = true;
        s.visuals.selection.bg_fill = c.selected;
        s.visuals.selection.stroke = Stroke::new(2., c.focus);
        s.visuals.hyperlink_color = c.focus;
        s.visuals.widgets.inactive.bg_fill = c.panel;
        s.visuals.widgets.inactive.weak_bg_fill = c.panel;
        s.visuals.widgets.active.weak_bg_fill = c.selected;
        s.visuals.widgets.active.bg_fill = c.selected;
        s.visuals.widgets.hovered.weak_bg_fill = c.hover;
        s.visuals.widgets.noninteractive.bg_stroke = Stroke::new(1., c.edge);
        s.visuals.widgets.noninteractive.fg_stroke = Stroke::new(1., c.muted);
        for state in [
            &mut s.visuals.widgets.inactive,
            &mut s.visuals.widgets.hovered,
            &mut s.visuals.widgets.active,
            &mut s.visuals.widgets.noninteractive,
        ] {
            state.corner_radius = CornerRadius::same(7);
            state.expansion = 0.;
        }
        s.visuals.weak_text_color = Some(c.muted);
        s.text_styles
            .insert(TextStyle::Heading, FontId::new(18., emphasis()));
        s.visuals.widgets.inactive.bg_stroke = Stroke::new(1., c.edge);
        s.visuals.widgets.hovered.bg_fill = c.hover;
        s.visuals.widgets.hovered.bg_stroke = Stroke::new(1.5, c.focus);
        s.visuals.widgets.active.bg_stroke = Stroke::new(2., c.focus);
        for t in [TextStyle::Body, TextStyle::Button] {
            s.text_styles.insert(t, FontId::proportional(14.));
        }
    });
}

/// Use the same two drawers as the header for the native window icon.
pub fn window_icon() -> IconData {
    let mut rgba = Vec::with_capacity(64 * 64 * 4);
    for y in 0..64_i32 {
        for x in 0..64_i32 {
            let dy = (y - 21).abs().min((y - 43).abs());
            let pixel = if (x - 45).pow(2) + dy.pow(2) <= 9 {
                if y < 32 {
                    Color32::from_gray(24)
                } else {
                    Color32::from_gray(112)
                }
            } else if (16..=32).contains(&x) && dy <= 1 {
                Color32::from_gray(24)
            } else if (9..=54).contains(&x) && dy <= 8 {
                Color32::WHITE
            } else if (x - x.clamp(12, 51)).pow(2) + (y - y.clamp(12, 51)).pow(2) > 144 {
                Color32::TRANSPARENT
            } else {
                Color32::from_gray(24)
            };
            rgba.extend(pixel.to_array());
        }
    }
    IconData {
        width: 64,
        height: 64,
        rgba,
    }
}

pub fn bytes(n: u64) -> String {
    if n < 1000 {
        return format!("{n} bytes");
    }
    let (scale, unit) = [
        (1e15, "PB"),
        (1e12, "TB"),
        (1e9, "GB"),
        (1e6, "MB"),
        (1e3, "KB"),
    ]
    .into_iter()
    .find(|(scale, _)| n as f64 >= *scale)
    .unwrap();
    format!("{:.2} {unit}", n as f64 / scale)
}

pub fn title(ui: &mut Ui, text: &str) {
    ui.heading(
        RichText::new(text)
            .size(29.)
            .family(emphasis())
            .strong()
            .color(colors(ui).ink),
    );
}
pub fn note(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).color(colors(ui).muted));
}
pub fn warning(ui: &mut Ui, text: &str) {
    Frame::new()
        .fill(colors(ui).caution_fill)
        .inner_margin(12)
        .corner_radius(7)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(RichText::new(text).color(colors(ui).caution));
        });
}
pub fn row(ui: &mut Ui, key: &str, value: &str) {
    if ui.available_width() < 420. {
        ui.label(RichText::new(key).size(14.).color(colors(ui).muted));
        ui.add(egui::Label::new(value).wrap().selectable(true));
    } else {
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(vec2(156., 0.), Layout::top_down(Align::Min), |ui| {
                ui.set_min_width(156.);
                note(ui, key);
            });
            ui.add(egui::Label::new(value).wrap().selectable(true));
        });
    }
}

pub fn card(ui: &mut Ui, draw: impl FnOnce(&mut Ui)) {
    Frame::new()
        .fill(colors(ui).panel)
        .stroke(Stroke::new(1., colors(ui).edge))
        .corner_radius(12)
        .inner_margin(if ui.available_width() > 460. { 22 } else { 13 })
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            draw(ui);
        });
}

pub fn action(ui: &mut Ui, text: &str) -> bool {
    let response = ui.add(
        egui::Button::new(
            RichText::new(text)
                .family(emphasis())
                .strong()
                .color(colors(ui).canvas),
        )
        .wrap()
        .fill(colors(ui).ink)
        .stroke(Stroke::NONE)
        .corner_radius(7),
    );
    if response.gained_focus() {
        response.scroll_to_me(Some(Align::Center));
    }
    if response.has_focus() || response.hovered() {
        ui.painter().rect_stroke(
            response.rect.expand(2.),
            8,
            Stroke::new(2., colors(ui).focus),
            StrokeKind::Outside,
        );
    }
    response.clicked()
}

pub fn input(ui: &mut Ui, label: &str, text: &mut String, hint: &str) {
    let id = ui.label(RichText::new(label).strong()).id;
    ui.add(
        TextEdit::singleline(text)
            .hint_text(hint)
            .margin(vec2(10., 8.))
            .desired_width(f32::INFINITY),
    )
    .labelled_by(id);
}

// A pair of archive drawers. Draw at the current screen scale without image assets.
pub fn brand(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(34., 34.), Sense::hover());
    let p = ui.painter();
    for y in [2., 18.] {
        let corner = rect.min + vec2(0., y);
        p.rect_filled(
            Rect::from_min_size(corner, vec2(32., 13.)),
            3,
            colors(ui).ink,
        );
        p.line_segment(
            [corner + vec2(5., 6.5), corner + vec2(16., 6.5)],
            Stroke::new(2., colors(ui).sidebar),
        );
        p.circle_filled(corner + vec2(25., 6.5), 2.6, colors(ui).sidebar);
    }
    p.circle_filled(rect.min + vec2(25., 24.5), 1.8, colors(ui).muted);
    ui.label(
        RichText::new("ModelPrepper")
            .size(17.)
            .family(emphasis())
            .strong()
            .color(colors(ui).ink),
    );
}

pub fn section(ui: &mut Ui, text: &str) {
    ui.add_space(6.);
    ui.label(
        RichText::new(text)
            .size(11.5)
            .family(emphasis())
            .strong()
            .color(colors(ui).muted)
            .extra_letter_spacing(1.1),
    );
}

pub enum Pick {
    Folder,
    Binary,
    Config,
    SaveConfig,
    Snapshot,
    Feed,
    LocatorManifest,
}

pub fn path_input(ui: &mut Ui, label: &str, value: &mut String, hint: &str, kind: Pick) {
    let id = ui.label(RichText::new(label).strong()).id;
    let mut browse_clicked = false;
    let stacked = ui.available_width() < 260.;
    if stacked {
        ui.add(
            TextEdit::singleline(value)
                .margin(vec2(10., 9.))
                .desired_width(f32::INFINITY)
                .hint_text(hint),
        )
        .labelled_by(id);
        let browse = ui
            .button("Browse...")
            .on_hover_text(format!("Choose {label}"));
        browse.widget_info(|| {
            WidgetInfo::labeled(Role::Button, ui.is_enabled(), format!("Browse...: {label}"))
        });
        browse_clicked = browse.clicked();
    } else {
        ui.horizontal(|ui| {
            let width = (ui.available_width() - 118.).max(80.);
            ui.add(
                TextEdit::singleline(value)
                    .margin(vec2(10., 9.))
                    .desired_width((width - 20.).max(40.))
                    .hint_text(hint),
            )
            .labelled_by(id);
            let browse = ui
                .button("Browse...")
                .on_hover_text(format!("Choose {label}"));
            browse.widget_info(|| {
                WidgetInfo::labeled(Role::Button, ui.is_enabled(), format!("Browse...: {label}"))
            });
            browse_clicked = browse.clicked();
        });
    }
    if browse_clicked {
        let dialog = rfd::FileDialog::new().set_title(label);
        let picked = match kind {
            Pick::Folder => dialog.pick_folder(),
            Pick::Binary => dialog.pick_file(),
            Pick::Config => dialog.add_filter("Configuration", &["toml"]).pick_file(),
            Pick::SaveConfig => dialog.set_file_name("config.toml").save_file(),
            Pick::Snapshot => dialog.set_file_name("catalog-backup.sqlite3").save_file(),
            Pick::Feed => dialog
                .add_filter("Feed files", &["json", "xml", "rss", "atom"])
                .pick_file(),
            Pick::LocatorManifest => dialog.add_filter("JSON manifest", &["json"]).pick_file(),
        };
        if let Some(path) = picked {
            if let Some(s) = path.to_str() {
                *value = s.to_owned();
                ui.data_mut(|d| d.remove::<bool>(id));
            } else {
                value.clear();
                ui.data_mut(|d| d.insert_temp(id, true));
            }
        }
    }
    if ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false) {
        warning(
            ui,
            "This path cannot be used. Choose a folder with a UTF-8 name.",
        );
        if ui.button("Dismiss").clicked() {
            ui.data_mut(|d| d.remove::<bool>(id));
        }
    }
}

pub fn welcome(ui: &mut Ui, opening: bool) {
    let wide = ui.available_width() > 560.;
    ui.horizontal_top(|ui|{
        let w=ui.available_width()-if wide{175.}else{0.};
        ui.allocate_ui_with_layout(vec2(w,0.), Layout::top_down(Align::Min),|ui|{
            ui.set_width(w);
            section(ui,"MODEL STORAGE");
            title(ui,if opening {"Open your vault"}else{"Create your vault"});
            note(ui,if opening {"Choose the configuration that connects your catalog and disks."}else{"Choose where to keep your models. Setup works offline and starts with an empty library."});
        });
        if wide{illustration(ui);}
    });
    ui.add_space(7.);
}

fn illustration(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(155., 106.), Sense::hover());
    let p = ui.painter();
    let center = rect.center() + vec2(0., -2.);
    let point = |x, y| center + vec2(x, y);
    for x in -7..=7 {
        for y in -5..=5 {
            p.circle_filled(point(x as f32 * 10., y as f32 * 10.), 1., colors(ui).edge);
        }
    }
    for y in [12., -6., -24.] {
        let poly = |pts: [(f32, f32); 4], fill| {
            p.add(Shape::convex_polygon(
                pts.map(|(dx, dy)| point(dx, dy + y)).to_vec(),
                fill,
                Stroke::new(1.4, colors(ui).canvas),
            ));
        };
        poly(
            [(-53., 0.), (0., -22.), (53., 0.), (0., 22.)],
            if y < -20. {
                Color32::from_gray(173)
            } else {
                Color32::from_gray(81)
            },
        );
        poly(
            [(-53., 0.), (0., 22.), (0., 36.), (-53., 14.)],
            Color32::from_gray(34),
        );
        poly(
            [(0., 22.), (53., 0.), (53., 14.), (0., 36.)],
            if y < -20. {
                Color32::from_gray(120)
            } else {
                Color32::from_gray(81)
            },
        );
        p.circle_filled(point(-11., y + 24.), 2., Color32::WHITE);
        p.line_segment(
            [point(-45., y + 10.), point(-25., y + 18.)],
            Stroke::new(2., Color32::WHITE),
        );
    }
}
