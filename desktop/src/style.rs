use eframe::egui::{self, *};

pub const INK: Color32 = Color32::from_rgb(21, 36, 56);
pub const SOFT: Color32 = Color32::from_rgb(75, 94, 116);
pub const GREEN: Color32 = Color32::from_rgb(4, 112, 101);
pub const PAPER: Color32 = Color32::from_rgb(245, 248, 251);
pub const EDGE: Color32 = Color32::from_rgb(210, 221, 232);
const MINT: Color32 = Color32::from_rgb(135, 235, 211);
const AMBER: Color32 = Color32::from_rgb(253, 182, 97);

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
    ctx.set_theme(Theme::Light);
    ctx.global_style_mut(|s| {
        s.spacing.item_spacing = vec2(10., 10.);
        s.spacing.button_padding = vec2(15., 9.);
        s.spacing.interact_size.y = 36.;
        s.visuals.override_text_color = Some(INK);
        s.visuals.extreme_bg_color = Color32::WHITE;
        s.visuals.selection.bg_fill = MINT;
        s.visuals.widgets.inactive.bg_fill = Color32::WHITE;
        s.visuals.widgets.inactive.weak_bg_fill = Color32::WHITE;
        s.visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(227, 245, 242);
        s.visuals.widgets.active.weak_bg_fill = MINT;
        s.visuals.widgets.noninteractive.bg_stroke = Stroke::new(1., EDGE);
        s.visuals.widgets.noninteractive.fg_stroke = Stroke::new(1., SOFT);
        for state in [
            &mut s.visuals.widgets.inactive,
            &mut s.visuals.widgets.hovered,
            &mut s.visuals.widgets.active,
            &mut s.visuals.widgets.noninteractive,
        ] {
            state.corner_radius = CornerRadius::same(7);
            state.expansion = 0.;
        }
        s.visuals.weak_text_color = Some(Color32::from_rgb(95, 111, 131));
        s.text_styles
            .insert(TextStyle::Heading, FontId::new(18., emphasis()));
        s.visuals.widgets.inactive.bg_stroke = Stroke::new(1., EDGE);
        s.visuals.widgets.hovered.bg_fill = MINT;
        s.visuals.widgets.hovered.bg_stroke = Stroke::new(2., GREEN);
        s.visuals.widgets.active.bg_stroke = Stroke::new(2., GREEN);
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
                if y < 32 { INK } else { AMBER }
            } else if (16..=32).contains(&x) && dy <= 1 {
                INK
            } else if (9..=54).contains(&x) && dy <= 8 {
                MINT
            } else if (x - x.clamp(12, 51)).pow(2) + (y - y.clamp(12, 51)).pow(2) > 144 {
                Color32::TRANSPARENT
            } else {
                INK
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
            .color(INK),
    );
}
pub fn note(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).color(SOFT));
}
pub fn warning(ui: &mut Ui, text: &str) {
    Frame::new()
        .fill(Color32::from_rgb(255, 240, 214))
        .inner_margin(12)
        .corner_radius(7)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(RichText::new(text).color(Color32::from_rgb(113, 53, 5)));
        });
}
pub fn row(ui: &mut Ui, key: &str, value: &str) {
    if ui.available_width() < 420. {
        ui.label(RichText::new(key).size(14.).color(SOFT));
        ui.add(egui::Label::new(value).wrap());
    } else {
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(vec2(156., 0.), Layout::top_down(Align::Min), |ui| {
                ui.set_min_width(156.);
                note(ui, key);
            });
            ui.add(egui::Label::new(value).wrap());
        });
    }
}

pub fn card(ui: &mut Ui, draw: impl FnOnce(&mut Ui)) {
    Frame::new()
        .fill(Color32::WHITE)
        .stroke(Stroke::new(1., EDGE))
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
                .color(Color32::WHITE),
        )
        .fill(GREEN)
        .corner_radius(7),
    );
    if response.has_focus() || response.hovered() {
        ui.painter().rect_stroke(
            response.rect.expand(2.),
            8,
            Stroke::new(2., INK),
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
        p.rect_filled(Rect::from_min_size(corner, vec2(32., 13.)), 3, MINT);
        p.line_segment(
            [corner + vec2(5., 6.5), corner + vec2(16., 6.5)],
            Stroke::new(2., INK),
        );
        p.circle_filled(corner + vec2(25., 6.5), 2.6, INK);
    }
    p.circle_filled(rect.min + vec2(25., 24.5), 1.8, AMBER);
    ui.label(
        RichText::new("ModelPrepper")
            .size(17.)
            .family(emphasis())
            .strong()
            .color(Color32::WHITE),
    );
}

pub fn section(ui: &mut Ui, text: &str) {
    ui.add_space(6.);
    ui.label(
        RichText::new(text)
            .size(11.5)
            .family(emphasis())
            .strong()
            .color(GREEN)
            .extra_letter_spacing(1.1),
    );
}

pub enum Pick {
    Folder,
    Config,
    SaveConfig,
    Snapshot,
}

pub fn path_input(ui: &mut Ui, label: &str, value: &mut String, hint: &str, kind: Pick) {
    let id = ui.label(RichText::new(label).strong()).id;
    ui.horizontal(|ui| {
        let width = (ui.available_width() - 102.).max(80.);
        ui.add(
            TextEdit::singleline(value)
                .margin(vec2(10., 9.))
                .desired_width(width - 20.)
                .hint_text(hint),
        )
        .labelled_by(id);
        if ui
            .button("Browse...")
            .on_hover_text(format!("Choose {label}"))
            .clicked()
        {
            let dialog = rfd::FileDialog::new().set_title(label);
            let picked = match kind {
                Pick::Folder => dialog.pick_folder(),
                Pick::Config => dialog.add_filter("Configuration", &["toml"]).pick_file(),
                Pick::SaveConfig => dialog.set_file_name("config.toml").save_file(),
                Pick::Snapshot => dialog.set_file_name("catalog-backup.sqlite3").save_file(),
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
    });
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
            p.circle_filled(
                point(x as f32 * 10., y as f32 * 10.),
                1.,
                Color32::from_rgb(189, 209, 219),
            );
        }
    }
    for y in [12., -6., -24.] {
        let poly = |pts: [(f32, f32); 4], fill| {
            p.add(Shape::convex_polygon(
                pts.map(|(dx, dy)| point(dx, dy + y)).to_vec(),
                fill,
                Stroke::new(1.4, PAPER),
            ));
        };
        poly(
            [(-53., 0.), (0., -22.), (53., 0.), (0., 22.)],
            if y < -20. {
                Color32::from_rgb(109, 221, 199)
            } else {
                SLATE_BLUE
            },
        );
        poly([(-53., 0.), (0., 22.), (0., 36.), (-53., 14.)], INK);
        poly(
            [(0., 22.), (53., 0.), (53., 14.), (0., 36.)],
            if y < -20. { GREEN } else { SLATE_BLUE },
        );
        p.circle_filled(
            point(-11., y + 24.),
            2.,
            if y == 12. { AMBER } else { MINT },
        );
        p.line_segment(
            [point(-45., y + 10.), point(-25., y + 18.)],
            Stroke::new(2., MINT),
        );
    }
}
const SLATE_BLUE: Color32 = Color32::from_rgb(54, 90, 118);
