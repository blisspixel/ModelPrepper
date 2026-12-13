use eframe::egui::{self, *};

pub const INK: Color32 = Color32::from_rgb(23, 47, 48);
pub const SOFT: Color32 = Color32::from_rgb(73, 96, 97);
pub const GREEN: Color32 = Color32::from_rgb(13, 105, 84);
pub const PAPER: Color32 = Color32::from_rgb(242, 245, 241);
pub const EDGE: Color32 = Color32::from_rgb(203, 215, 210);
const MINT: Color32 = Color32::from_rgb(183, 236, 209);
const AMBER: Color32 = Color32::from_rgb(253, 182, 97);

pub fn install(ctx: &Context) {
    ctx.set_theme(Theme::Light);
    ctx.global_style_mut(|s| {
        s.spacing.item_spacing = vec2(10., 9.);
        s.spacing.button_padding = vec2(15., 9.);
        s.spacing.interact_size.y = 36.;
        s.visuals.override_text_color = Some(INK);
        s.visuals.extreme_bg_color = Color32::WHITE;
        s.visuals.selection.bg_fill = MINT;
        s.visuals.widgets.inactive.bg_fill = PAPER;
        s.visuals.widgets.inactive.bg_stroke = Stroke::new(1., EDGE);
        s.visuals.widgets.hovered.bg_fill = MINT;
        s.visuals.widgets.hovered.bg_stroke = Stroke::new(2., GREEN);
        s.visuals.widgets.active.bg_stroke = Stroke::new(2., GREEN);
        for t in [TextStyle::Body, TextStyle::Button] {
            s.text_styles.insert(t, FontId::proportional(16.));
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
    ui.heading(RichText::new(text).size(28.).strong().color(INK));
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
        egui::Button::new(RichText::new(text).strong().color(Color32::WHITE))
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
            .size(21.)
            .strong()
            .color(Color32::WHITE),
    );
}

pub fn banner(ui: &mut Ui) {
    let width = ui.available_width();
    let large = width >= 550.;
    Frame::new().fill(INK).corner_radius(13).inner_margin(24).show(ui,|ui|{
        let w=ui.available_width();
        ui.set_min_width(w);
        let top=ui.cursor().min;
        let content_width = if large {w-164.} else {w};
        ui.allocate_ui_with_layout(vec2(content_width,0.),Layout::top_down(Align::Min),|ui|{
            ui.label(RichText::new("LOCAL STORAGE").size(12.).strong().color(MINT));
            ui.heading(RichText::new("Your model vault").size(30.).color(Color32::WHITE));
            ui.label(RichText::new("Keep model files on a disk you control. Setup works offline and creates an empty vault.").color(Color32::from_gray(224)));
        });
        if large {
            let p=ui.painter();
            let base=top+vec2(w-131.,6.);
            for i in 0..3 {
                let corner=base+vec2(0.,i as f32*31.);
                p.rect_filled(Rect::from_min_size(corner,vec2(126.,26.)),5,Color32::from_rgb(48,81,80));
                p.rect_stroke(Rect::from_min_size(corner,vec2(126.,26.)),5,Stroke::new(1.,MINT),StrokeKind::Inside);
                for j in 0..6 {
                    let a=corner+vec2(12.+6.*j as f32,9.);
                    p.line_segment([a,a+vec2(0.,8.)],Stroke::new(2.,MINT));
                }
                p.circle_filled(corner+vec2(111.,13.),3.,if i==2 {AMBER}else{MINT});
            }
        }
    });
}
