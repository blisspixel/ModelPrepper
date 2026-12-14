//! Only the display preference belongs here. Never persist vault paths or UI state.
use eframe::egui::{Button, ComboBox, Context, RichText, ThemePreference, Ui, vec2};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

const CHOICES: [(ThemePreference, &str); 3] = [
    (ThemePreference::System, "System"),
    (ThemePreference::Light, "Light"),
    (ThemePreference::Dark, "Dark"),
];

fn location() -> Option<PathBuf> {
    let dir = |key: &str| {
        std::env::var_os(key)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    let base = if cfg!(windows) {
        dir("APPDATA")?.join("ModelPrepper")
    } else if cfg!(target_os = "macos") {
        dir("HOME")?.join("Library/Application Support/ModelPrepper")
    } else {
        dir("XDG_CONFIG_HOME")
            .or_else(|| dir("HOME").map(|p| p.join(".config")))?
            .join("modelprepper")
    };
    Some(base.join("desktop-appearance"))
}

fn read(path: &Path) -> io::Result<ThemePreference> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || meta.len() > 16 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let text = fs::read_to_string(path)?;
    CHOICES
        .into_iter()
        .find(|(_, label)| *label == text.trim())
        .map(|(mode, _)| mode)
        .ok_or(io::ErrorKind::InvalidData.into())
}

fn save(path: &Path, label: &str) -> io::Result<()> {
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(parent)?;
    let replace = match read(path) {
        Ok(_) => true,
        Err(e) if e.kind() == io::ErrorKind::NotFound => false,
        Err(e) => return Err(e),
    };
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    writeln!(tmp, "{label}")?;
    tmp.as_file().sync_all()?;
    if replace {
        tmp.persist(path)?;
    } else {
        tmp.persist_noclobber(path)?;
    }
    Ok(())
}

#[derive(Default)]
pub struct Appearance {
    path: Option<PathBuf>,
    pub unsaved: bool,
}

impl Appearance {
    pub fn load(ctx: &Context) -> Self {
        let path = location();
        ctx.set_theme(
            path.as_deref()
                .and_then(|p| read(p).ok())
                .unwrap_or_default(),
        );
        Self {
            path,
            unsaved: false,
        }
    }

    pub fn selector(&mut self, ui: &mut Ui, compact: bool) {
        let current = ui.ctx().options(|o| o.theme_preference);
        let mut chosen = None;
        if compact {
            let name = CHOICES.iter().find(|(p, _)| *p == current).unwrap().1;
            ComboBox::from_id_salt("appearance")
                .width(95.)
                .selected_text(name)
                .show_ui(ui, |ui| {
                    ui.strong("Appearance");
                    for (pref, label) in CHOICES {
                        if ui.selectable_label(pref == current, label).clicked() {
                            chosen = Some((pref, label));
                        }
                    }
                });
        } else {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.;
                ui.spacing_mut().button_padding = vec2(5., 6.);
                for (pref, label) in CHOICES {
                    if ui
                        .add(
                            Button::selectable(pref == current, RichText::new(label).size(13.))
                                .min_size(vec2(54., 32.)),
                        )
                        .clicked()
                    {
                        chosen = Some((pref, label));
                    }
                }
            });
            ui.label(
                RichText::new("Appearance")
                    .size(13.)
                    .color(super::colors(ui).muted),
            );
        }
        if let Some((pref, label)) = chosen
            && (pref != current || self.unsaved)
        {
            ui.ctx().set_theme(pref);
            ui.ctx().request_repaint();
            self.unsaved = !self.path.as_deref().is_some_and(|p| save(p, label).is_ok());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preference_round_trips_without_overwriting_unrelated_files() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("new/appearance");
        for (mode, name) in CHOICES {
            save(&path, name).unwrap();
            assert_eq!(read(&path).unwrap(), mode);
        }
        fs::write(&path, "other data").unwrap();
        assert!(save(&path, "Light").is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), "other data");
    }
}
