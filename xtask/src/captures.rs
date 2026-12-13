//! Actual CLI output for the README, as text and as a rendered PNG.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use ab_glyph::{Font, FontVec, PxScale, ScaleFont, point};
use serde::{Deserialize, Serialize};

use crate::package::sha256;
use crate::{Result, io};

/// This file is part of the digest: changing the renderer marks captures stale.
const RENDERER: &str = "xtask/src/captures.rs";
const NAMES: [&str; 4] = ["cli-help", "cli-setup", "cli-status", "cli-add"];

#[derive(Serialize, Deserialize)]
struct Manifest {
    schema_version: u32,
    captured_at: String,
    platform: String,
    version: String,
    source_digest: String,
    captures: Vec<Capture>,
}

#[derive(Serialize, Deserialize)]
struct Capture {
    command: String,
    output: String,
    image: String,
    output_sha256: String,
    image_sha256: String,
}

fn assets(root: &Path) -> PathBuf {
    root.join("docs").join("assets")
}

fn rust_sources(root: &Path, folder: &Path, files: &mut Vec<String>) -> Result<()> {
    for entry in fs::read_dir(folder).map_err(io(folder.display()))? {
        let entry = entry.map_err(io(folder.display()))?;
        let path = entry.path();
        if entry.file_type().map_err(io(path.display()))?.is_dir() {
            if entry.file_name() != "tests" {
                rust_sources(root, &path, files)?;
            }
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            files.push(relative(root, &path));
        }
    }
    Ok(())
}

fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .components()
        .map(|part| part.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

/// SHA-256 over the product source, lockfile, license texts, and this renderer.
pub fn source_digest(root: &Path) -> Result<String> {
    let mut files = vec![
        "Cargo.toml".to_owned(),
        "Cargo.lock".to_owned(),
        RENDERER.to_owned(),
    ];
    rust_sources(root, &root.join("src"), &mut files)?;
    let licenses = root.join("resources").join("licenses");
    for entry in fs::read_dir(&licenses).map_err(io(licenses.display()))? {
        let path = entry.map_err(io(licenses.display()))?.path();
        if path.extension().is_some_and(|ext| ext == "txt") {
            files.push(relative(root, &path));
        }
    }
    files.sort();
    let mut record = String::new();
    for name in files {
        let text = fs::read_to_string(root.join(&name)).map_err(io(&name))?;
        record.push_str(&name);
        record.push('\n');
        record.push_str(&text.replace("\r\n", "\n"));
        record.push('\n');
    }
    Ok(sha256(record.as_bytes()))
}

pub fn check(root: &Path) -> Result<()> {
    let folder = assets(root);
    let text = fs::read_to_string(folder.join("captures.json")).map_err(io("captures.json"))?;
    let manifest: Manifest =
        serde_json::from_str(&text).map_err(|e| format!("captures.json: {e}"))?;
    if manifest.schema_version != 1
        || manifest.source_digest != source_digest(root)?
        || manifest.captures.len() != NAMES.len()
    {
        return Err("CLI captures are stale; run cargo xtask capture".into());
    }
    for (name, capture) in NAMES.iter().zip(&manifest.captures) {
        if capture.output != format!("{name}.txt") || capture.image != format!("{name}.png") {
            return Err("Invalid capture paths".into());
        }
        for (file, digest) in [
            (&capture.output, &capture.output_sha256),
            (&capture.image, &capture.image_sha256),
        ] {
            let bytes = fs::read(folder.join(file)).map_err(io(file))?;
            if &sha256(&bytes) != digest {
                return Err(format!("Capture changed: {file}"));
            }
        }
    }
    println!("Current CLI capture source and image/output checksums pass.");
    Ok(())
}

fn platform() -> &'static str {
    match std::env::consts::OS {
        "linux" => "Linux",
        "macos" => "Darwin",
        "windows" => "Windows",
        other => other,
    }
}

fn execute(binary: &Path, args: &[&str], cwd: &Path) -> Result<String> {
    // A pipe is not a terminal. This asks for the same text a terminal shows.
    let output = Command::new(binary)
        .args(args)
        .current_dir(cwd)
        .env("MODELPREPPER_TEXT", "1")
        .env("NO_COLOR", "1")
        .output()
        .map_err(io(binary.display()))?;
    if !output.status.success() {
        return Err(format!(
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n"))
}

pub fn capture(root: &Path) -> Result<()> {
    crate::run::check(
        Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
            .args([
                "build",
                "--locked",
                "--release",
                "--package",
                "modelprepper",
            ])
            .current_dir(root),
    )?;
    let target =
        std::env::var_os("CARGO_TARGET_DIR").map_or_else(|| root.join("target"), PathBuf::from);
    let binary = root
        .join(target)
        .join("release")
        .join(format!("modelprepper{}", std::env::consts::EXE_SUFFIX));
    let folder = assets(root);
    fs::create_dir_all(&folder).map_err(io(folder.display()))?;
    let font = load_font()?;
    let demo = tempfile::Builder::new()
        .prefix("modelprepper-demo-")
        .tempdir()
        .map_err(io("temporary folder"))?;
    let demo = demo.path();
    let setup = vec![
        "setup",
        "--root",
        "vault",
        "--config",
        "config.toml",
        "--reserve",
        "1GB",
        "--budget",
        "1GB",
    ];
    let mut create = setup.clone();
    create.push("--yes");
    let mut captures = Vec::new();
    for (name, args) in NAMES.iter().zip([
        vec!["--help"],
        setup,
        vec!["status", "--config", "config.toml"],
        vec![
            "add",
            "Qwen/Qwen2.5-0.5B-Instruct",
            "--config",
            "config.toml",
        ],
    ]) {
        if *name == "cli-status" {
            execute(&binary, &create, demo)?;
        }
        let command = std::iter::once("modelprepper")
            .chain(args.iter().copied())
            .collect::<Vec<_>>()
            .join(" ");
        let raw = execute(&binary, &args, demo)?;
        let output = format!("{name}.txt");
        let image = format!("{name}.png");
        fs::write(folder.join(&output), &raw).map_err(io(&output))?;
        let png = render(&font, &command, &raw)?;
        fs::write(folder.join(&image), &png).map_err(io(&image))?;
        captures.push(Capture {
            command,
            output,
            image,
            output_sha256: sha256(raw.as_bytes()),
            image_sha256: sha256(&png),
        });
    }
    let manifest = Manifest {
        schema_version: 1,
        captured_at: utc_now(),
        platform: platform().to_owned(),
        version: execute(&binary, &["--version"], demo)?.trim().to_owned(),
        source_digest: source_digest(root)?,
        captures,
    };
    let mut json = serde_json::to_string_pretty(&manifest).expect("serializable");
    json.push('\n');
    fs::write(folder.join("captures.json"), json).map_err(io("captures.json"))?;
    println!("Captured current native CLI help, setup, status and offline model preview.");
    Ok(())
}

fn load_font() -> Result<FontVec> {
    let candidates = [
        "C:/Windows/Fonts/consola.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
        "/usr/share/fonts/TTF/DejaVuSansMono.ttf",
        "/usr/share/fonts/liberation/LiberationMono-Regular.ttf",
        "/System/Library/Fonts/Menlo.ttc",
    ];
    let path = candidates
        .iter()
        .map(Path::new)
        .find(|path| path.exists())
        .ok_or("A monospace system font is required for capture rendering")?;
    let bytes = fs::read(path).map_err(io(path.display()))?;
    FontVec::try_from_vec_and_index(bytes, 0).map_err(|e| format!("{}: {e}", path.display()))
}

/// Wrap at 98 columns, breaking after the last space that fits.
fn wrap(line: &str) -> Vec<String> {
    const WIDTH: usize = 98;
    let mut rows = Vec::new();
    let mut rest: Vec<char> = line.chars().collect();
    while rest.len() > WIDTH {
        let cut = rest[..WIDTH]
            .iter()
            .rposition(|c| c.is_whitespace())
            .map_or(WIDTH, |space| space + 1);
        rows.push(rest[..cut].iter().collect());
        rest.drain(..cut);
    }
    rows.push(rest.into_iter().collect());
    rows
}

struct Canvas {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

impl Canvas {
    fn new(width: u32, height: u32, color: [u8; 3]) -> Self {
        let pixels = color.repeat((width * height) as usize);
        Self {
            width,
            height,
            pixels,
        }
    }

    fn blend(&mut self, x: i64, y: i64, color: [u8; 3], alpha: f32) {
        if x < 0 || y < 0 || x >= i64::from(self.width) || y >= i64::from(self.height) {
            return;
        }
        let index = ((y as u32 * self.width + x as u32) * 3) as usize;
        let alpha = alpha.clamp(0.0, 1.0);
        for (channel, value) in color.iter().enumerate() {
            let old = f32::from(self.pixels[index + channel]);
            let new = old + (f32::from(*value) - old) * alpha;
            self.pixels[index + channel] = new.round() as u8;
        }
    }

    fn text(&mut self, font: &FontVec, x: f32, top: f32, text: &str, color: [u8; 3]) {
        // Size 20 means a 20 pixel em, as terminal and image tools use it.
        let scale =
            PxScale::from(20.0 * font.height_unscaled() / font.units_per_em().unwrap_or(1000.0));
        let scaled = font.as_scaled(scale);
        let baseline = top + scaled.ascent();
        let mut caret = x;
        for character in text.chars() {
            let glyph = scaled.scaled_glyph(character);
            let advance = scaled.h_advance(glyph.id);
            let glyph = glyph
                .id
                .with_scale_and_position(scale, point(caret, baseline));
            if let Some(outline) = font.outline_glyph(glyph) {
                let bounds = outline.px_bounds();
                outline.draw(|gx, gy, coverage| {
                    self.blend(
                        bounds.min.x as i64 + i64::from(gx),
                        bounds.min.y as i64 + i64::from(gy),
                        color,
                        coverage,
                    );
                });
            }
            caret += advance;
        }
    }
}

const fn rgb(value: u32) -> [u8; 3] {
    [(value >> 16) as u8, (value >> 8) as u8, value as u8]
}

fn render(font: &FontVec, command: &str, output: &str) -> Result<Vec<u8>> {
    let lines: Vec<String> = output.trim_end().lines().flat_map(wrap).collect();
    let height = 150 + u32::try_from(lines.len()).expect("short capture") * 28;
    let mut canvas = Canvas::new(1280, height, rgb(0x10_18_20));
    let header = format!("ModelPrepper | actual CLI output | {}", platform());
    canvas.text(font, 40.0, 24.0, &header, rgb(0xae_bb_c6));
    for x in 40..=1240 {
        canvas.blend(x, 65, rgb(0x33_43_4f), 1.0);
    }
    canvas.text(font, 40.0, 86.0, &format!("$ {command}"), rgb(0x72_c9_e7));
    for (index, line) in lines.iter().enumerate() {
        let top = 128.0 + index as f32 * 28.0;
        canvas.text(font, 40.0, top, line, rgb(0xe4_ed_f3));
    }
    let mut png_bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut png_bytes, canvas.width, canvas.height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::High);
    let mut writer = encoder.write_header().map_err(|e| format!("png: {e}"))?;
    writer
        .write_image_data(&canvas.pixels)
        .map_err(|e| format!("png: {e}"))?;
    writer.finish().map_err(|e| format!("png: {e}"))?;
    Ok(png_bytes)
}

/// RFC 3339 UTC time with seconds, from the system clock.
fn utc_now() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    format_utc(seconds)
}

fn format_utc(seconds: u64) -> String {
    let days = (seconds / 86_400) as i64;
    let rest = seconds % 86_400;
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}+00:00",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_dates_format_across_leap_years_and_month_ends() {
        assert_eq!(format_utc(0), "1970-01-01T00:00:00+00:00");
        assert_eq!(format_utc(951_782_400), "2000-02-29T00:00:00+00:00");
        assert_eq!(format_utc(1_798_761_599), "2026-12-31T23:59:59+00:00");
    }

    #[test]
    fn long_lines_wrap_after_a_space_or_at_the_width() {
        let words = "word ".repeat(30);
        let rows = wrap(&words);
        assert!(rows.iter().all(|row| row.chars().count() <= 98));
        assert_eq!(rows.concat(), words);
        assert_eq!(wrap(&"x".repeat(200)).len(), 3);
        assert_eq!(wrap(""), vec![String::new()]);
    }
}
