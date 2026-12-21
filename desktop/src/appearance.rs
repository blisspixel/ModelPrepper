//! Store local preferences separately from vault paths and catalog state.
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

fn config_dir() -> Option<PathBuf> {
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
    Some(base)
}

fn read_cli(path: &Path) -> io::Result<String> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || meta.len() > 4096 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let value = fs::read_to_string(path)?;
    let binary = value
        .strip_prefix("cli-v1\n")
        .ok_or(io::ErrorKind::InvalidData)?;
    if !Path::new(binary).is_absolute() || binary.chars().any(char::is_control) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(binary.into())
}

fn save_cli(path: &Path, binary: &str) -> io::Result<()> {
    if !Path::new(binary).is_absolute()
        || binary.len() > 4089
        || binary.chars().any(char::is_control)
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(parent)?;
    let replace = match read_cli(path) {
        Ok(_) => true,
        Err(e) if e.kind() == io::ErrorKind::NotFound => false,
        Err(e) => return Err(e),
    };
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    write!(tmp, "cli-v1\n{binary}")?;
    tmp.as_file().sync_all()?;
    if replace {
        tmp.persist(path)?;
    } else {
        tmp.persist_noclobber(path)?;
    }
    Ok(())
}

pub fn remember_cli(binary: &str) -> bool {
    config_dir().is_some_and(|dir| save_cli(&dir.join("desktop-cli"), binary).is_ok())
}

pub fn suggested_cli() -> Option<String> {
    if let Some(saved) = config_dir().and_then(|dir| read_cli(&dir.join("desktop-cli")).ok()) {
        return Some(saved);
    }
    let path = if cfg!(windows) {
        PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("ModelPrepper/bin/modelprepper.exe")
    } else {
        PathBuf::from(std::env::var_os("HOME")?).join(".local/bin/modelprepper")
    };
    (path.is_absolute() && path.is_file()).then(|| path.to_str().map(str::to_owned))?
}

fn location() -> Option<PathBuf> {
    Some(config_dir()?.join("desktop-appearance"))
}

fn language_location() -> Option<PathBuf> {
    Some(config_dir()?.join("desktop-language"))
}

fn is_valid_language_value(raw: &str) -> bool {
    raw == "system"
        || modelprepper::i18n::LocaleId::ALL
            .iter()
            .any(|loc| loc.tag() == raw)
}

fn read_language(path: &Path) -> io::Result<Option<String>> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || meta.len() > 16 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let text = fs::read_to_string(path)?;
    let trimmed = text.trim();
    if !is_valid_language_value(trimmed) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok((trimmed != "system").then(|| trimmed.to_owned()))
}

fn save_language_at(path: &Path, tag: Option<&str>) -> io::Result<()> {
    let value = tag.unwrap_or("system");
    if !is_valid_language_value(value) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(parent)?;
    let replace = match read_language(path) {
        Ok(_) => true,
        Err(e) if e.kind() == io::ErrorKind::NotFound => false,
        Err(e) => return Err(e),
    };
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    writeln!(tmp, "{value}")?;
    tmp.as_file().sync_all()?;
    if replace {
        tmp.persist(path)?;
    } else {
        tmp.persist_noclobber(path)?;
    }
    Ok(())
}

pub fn load_language() -> Option<String> {
    language_location()
        .as_deref()
        .and_then(|p| read_language(p).ok())
        .flatten()
}

pub fn persist_language(tag: Option<&str>) -> bool {
    language_location()
        .as_deref()
        .is_some_and(|p| save_language_at(p, tag).is_ok())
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
            let label = ui
                .label(
                    RichText::new("Appearance")
                        .size(12.)
                        .color(super::colors(ui).muted),
                )
                .id;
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
                })
                .response
                .labelled_by(label);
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
    #[test]
    fn cli_path_round_trips_without_replacing_other_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("desktop-cli");
        let binary = dir.path().join("my cli");
        let text = binary.to_str().unwrap();
        save_cli(&path, text).unwrap();
        assert_eq!(read_cli(&path).unwrap(), text);
        assert!(save_cli(&path, "relative").is_err());
        fs::write(&path, "unrelated").unwrap();
        assert!(save_cli(&path, text).is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), "unrelated");
    }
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

    #[test]
    fn language_preference_round_trips_without_overwriting_unrelated_files() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("new/desktop-language");
        save_language_at(&path, Some("haw")).unwrap();
        assert_eq!(read_language(&path).unwrap().as_deref(), Some("haw"));
        save_language_at(&path, None).unwrap();
        assert_eq!(read_language(&path).unwrap(), None);
        assert!(save_language_at(&path, Some("../../etc/passwd")).is_err());
        assert!(save_language_at(&path, Some("en-US")).is_err());
        assert!(save_language_at(&path, Some("it.txt")).is_err());
        // Unrelated file that looks like a suffixed tag must not be overwritten.
        fs::write(&path, "it.txt").unwrap();
        assert!(read_language(&path).is_err());
        assert!(save_language_at(&path, Some("en")).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "it.txt");
        // Oversized (> 16 bytes) file is rejected.
        fs::write(&path, "en".repeat(12)).unwrap();
        assert!(read_language(&path).is_err());
        assert!(save_language_at(&path, Some("en")).is_err());
        #[cfg(unix)]
        {
            let link = temp.path().join("new/link-lang");
            std::os::unix::fs::symlink(&path, &link).unwrap();
            assert!(read_language(&link).is_err());
            assert!(save_language_at(&link, Some("en")).is_err());
        }
    }
}
