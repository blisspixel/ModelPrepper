//! Produce desktop notices from the host's locked, already downloaded crates.
use std::{collections::BTreeMap, fs, path::PathBuf, process::Command};

use crate::Result;
use serde::Deserialize;

#[derive(Deserialize)]
struct Metadata {
    packages: Vec<Package>,
}

#[derive(Deserialize)]
struct Package {
    name: String,
    version: String,
    source: Option<String>,
    manifest_path: PathBuf,
    license: Option<String>,
    license_file: Option<PathBuf>,
}

pub fn desktop() -> Result<Vec<u8>> {
    let target = crate::package::native_target()?;
    let output = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
        .current_dir(crate::root())
        .args([
            "metadata",
            "--locked",
            "--manifest-path",
            "desktop/Cargo.toml",
            "--offline",
            "--format-version",
            "1",
            "--filter-platform",
            &target,
        ])
        .output()
        .map_err(|error| format!("could not run Cargo for desktop notices: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "offline desktop metadata failed for {target}. Fetch the locked desktop dependencies before packaging. {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    render(&target, &output.stdout)
}

fn render(target: &str, metadata: &[u8]) -> Result<Vec<u8>> {
    let Metadata { mut packages } = serde_json::from_slice(metadata)
        .map_err(|error| format!("invalid desktop metadata: {error}"))?;
    // Local workspace crates ship with ModelPrepper's own license.
    packages.retain(|package| package.source.is_some());
    packages.sort_by(|a, b| (&a.name, &a.version).cmp(&(&b.name, &b.version)));
    if packages.is_empty() {
        return Err("desktop dependency inventory is empty".into());
    }
    let mut text = format!(
        "ModelPrepper desktop third-party notices ({target})\n\n\
         This inventory covers the Cargo dependency graph for this platform.\n\
         It can include build tools and optional dependencies. License declarations\n\
         come from the package metadata. File names are relative to each crate.\n"
    );
    for package in packages {
        let Package {
            name,
            version,
            license,
            ..
        } = &package;
        if package.source.as_deref()
            != Some("registry+https://github.com/rust-lang/crates.io-index")
        {
            return Err(format!("unrecognized source for {name} {version}"));
        }
        let files = notice_files(&package)?;
        let declaration = match (license.as_deref(), &package.license_file) {
            (Some(expression), _) => expression,
            (None, Some(_)) => "See the declared license file below.",
            (None, None) => {
                return Err(format!("missing license declaration for {name} {version}"));
            }
        };
        text.push_str(&format!(
            "\n===== {name} {version} =====\nDeclared license: {declaration}\n\
             Source: https://crates.io/crates/{name}/{version}\n"
        ));
        // Some workspace publishers ship license files only in their upstream
        // repository. Do not fabricate a copyright holder or substitute another
        // crate's notice for a missing text.
        if files.is_empty() {
            text.push_str("No separate license or notice file found in the published crate.\n");
        }
        for (relative, path) in files {
            let contents = fs::read_to_string(path)
                .map_err(|error| format!("reading {name} {version} {relative}: {error}"))?;
            if contents.trim().is_empty() {
                return Err(format!("empty notice in {name} {version} {relative}"));
            }
            text.push_str(&format!("\n--- {relative} ---\n"));
            text.push_str(&contents);
            if !contents.ends_with('\n') {
                text.push('\n');
            }
        }
    }
    Ok(text.into_bytes())
}

const FONT_LICENSES: [&str; 4] = [
    "fonts/Hack-Regular.txt",
    "fonts/OFL.txt",
    "fonts/UFL.txt",
    "fonts/emoji-icon-font-mit-license.txt",
];

fn notice_files(package: &Package) -> Result<BTreeMap<String, PathBuf>> {
    let root = package
        .manifest_path
        .parent()
        .ok_or("invalid registry package root")?;
    let declared = package.license_file.as_ref().map(|path| root.join(path));
    let fonts = package.name == "epaint_default_fonts";
    let mut files = BTreeMap::new();
    let mut dirs = vec![root.to_owned()];
    let read_error = |error| format!("reading notices for {}: {error}", package.name);
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(dir).map_err(read_error)? {
            let entry = entry.map_err(read_error)?;
            let kind = entry.file_type().map_err(read_error)?;
            let path = entry.path();
            if kind.is_dir() {
                dirs.push(path);
                continue;
            }
            if !kind.is_file() {
                return Err(format!("unexpected non-file in {}", package.name));
            }
            let relative = path
                .strip_prefix(root)
                .map_err(|_| "invalid package path")?
                .to_str()
                .ok_or("non-UTF-8 package path")?
                .replace('\\', "/");
            let name = entry.file_name().to_string_lossy().to_ascii_uppercase();
            let legal = [
                "LICENSE",
                "LICENCE",
                "COPYING",
                "NOTICE",
                "COPYRIGHT",
                "UNLICENSE",
                "PATENTS",
                "AUTHORS",
            ]
            .iter()
            .any(|prefix| name.starts_with(prefix))
                && !name.ends_with(".RS");
            if legal
                || declared.as_ref() == Some(&path)
                || (fonts && relative.starts_with("fonts/") && name.ends_with(".TXT"))
            {
                files.insert(relative, path);
            }
        }
    }
    if declared.is_some_and(|path| !files.values().any(|file| file == &path)) {
        return Err(format!(
            "declared license file missing for {}",
            package.name
        ));
    }
    if fonts {
        for required in FONT_LICENSES {
            if !files.contains_key(required) {
                return Err(format!("missing bundled font license {required}"));
            }
        }
    }
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::path::Path;

    fn package(root: &Path, name: &str) -> Value {
        json!({
            "name": name, "version": "1.2.3", "license": "MIT OR Apache-2.0",
            "manifest_path": root.join("Cargo.toml"),
            "source": "registry+https://github.com/rust-lang/crates.io-index",
        })
    }

    fn generate(packages: &[Value]) -> Result<String> {
        let metadata = json!({ "packages": packages }).to_string();
        render("test-host", metadata.as_bytes()).map(|bytes| String::from_utf8(bytes).unwrap())
    }

    #[test]
    fn sorted_notices_include_nested_credits_without_host_paths() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::create_dir(root.join("nested")).unwrap();
        fs::write(root.join("nested/NOTICES.md"), "nested credit").unwrap();
        fs::write(root.join("LICENSE-MIT"), "root credit\n").unwrap();
        fs::write(root.join("copying.rs"), "source code").unwrap();
        let beta = package(&root.join("nested"), "beta");
        let alpha = package(root, "alpha");
        let mut local = package(root, "local");
        local["source"] = Value::Null;
        let output = generate(&[beta.clone(), local, alpha.clone()]).unwrap();
        assert_eq!(output, generate(&[alpha, beta]).unwrap());
        assert!(!output.contains(root.to_str().unwrap()));
        assert!(!output.contains("source code"));
        assert!(output.contains("https://crates.io/crates/alpha/1.2.3"));
        assert!(output.contains("--- LICENSE-MIT ---\nroot credit\n"));
        assert!(output.contains("--- nested/NOTICES.md ---\nnested credit\n"));
    }

    #[test]
    fn metadata_only_and_explicit_licenses_are_distinct() {
        let temp = tempfile::tempdir().unwrap();
        let mut entry = package(temp.path(), "example");
        let one = |entry| generate(&[entry]);
        let output = one(entry.clone()).unwrap();
        assert!(output.contains("MIT OR Apache-2.0"));
        assert!(output.contains("No separate license"));
        entry["license"] = Value::Null;
        assert!(one(entry.clone()).is_err());
        entry["license_file"] = json!("terms.txt");
        assert!(one(entry.clone()).is_err());
        fs::write(temp.path().join("terms.txt"), "custom text").unwrap();
        assert!(one(entry).unwrap().contains("custom text"));
    }

    #[test]
    fn all_font_licenses_and_icon_attribution_travel_with_the_app() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::create_dir(root.join("fonts")).unwrap();
        fs::write(root.join("fonts/egui-icons.txt"), "icon credit").unwrap();
        let entry = package(root, "epaint_default_fonts");
        let render = || generate(std::slice::from_ref(&entry));
        for name in FONT_LICENSES {
            assert!(render().is_err());
            fs::write(root.join(name), format!("text of {name}")).unwrap();
        }
        let output = render().unwrap();
        for name in FONT_LICENSES {
            assert!(output.contains(&format!("text of {name}")));
        }
        assert!(output.contains("icon credit"));
    }
}
