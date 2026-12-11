//! Exercise the optional image with tiny offline fixtures and durable bind mounts.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde_json::Value;

use crate::package::sha256;
use crate::{Result, ensure, io};

struct Fixture<'a> {
    image: &'a str,
    paths: Vec<(&'static str, PathBuf)>,
    owner: String,
}

impl Fixture<'_> {
    fn path(&self, name: &str) -> &Path {
        &self
            .paths
            .iter()
            .find(|(n, _)| *n == name)
            .expect("named path")
            .1
    }

    /// A recovery container cannot see the original catalog or primary.
    fn run(&self, args: &[&str], recovery: bool, success: bool) -> Result<Value> {
        let names: &[&str] = if recovery {
            &["recovery", "backup"]
        } else {
            &["state", "primary", "backup", "incoming"]
        };
        let mut command = Command::new("docker");
        command.args([
            "run",
            "--rm",
            "--pull=never",
            "--network=none",
            "--read-only",
            "--cap-drop=ALL",
            "--security-opt=no-new-privileges",
            "--pids-limit=64",
            "--user",
            &self.owner,
        ]);
        for name in names {
            let mode = if *name == "incoming" { ",readonly" } else { "" };
            let destination = if *name == "recovery" { "state" } else { name };
            command.args([
                "--mount".to_owned(),
                format!(
                    "type=bind,src={},dst=/{destination}{mode}",
                    self.path(name).display()
                ),
            ]);
        }
        command.arg(self.image).args(args);
        let output = crate::run::capture(&mut command, Duration::from_secs(120))?;
        if success {
            ensure!(output.ok(), "{args:?}: {}", output.stderr);
            serde_json::from_str(&output.stdout).map_err(|e| format!("{args:?}: {e}"))
        } else {
            ensure!(!output.ok(), "unexpected success: {args:?}");
            let body = if output.stdout.trim().is_empty() {
                &output.stderr
            } else {
                &output.stdout
            };
            serde_json::from_str(body).map_err(|e| format!("{args:?}: {e}"))
        }
    }
}

pub fn main(image: &str) -> Result<()> {
    if !cfg!(unix) {
        return Err("run this fixture on Linux with a local Docker engine".into());
    }
    let directory = tempfile::Builder::new()
        .prefix("modelprepper-container-")
        .tempdir()
        .map_err(io("temporary folder"))?;
    let root = directory.path();
    let mut paths = Vec::new();
    for name in ["state", "primary", "backup", "incoming", "recovery"] {
        let path = root.join(name);
        fs::create_dir(&path).map_err(io(path.display()))?;
        paths.push((name, path));
    }
    let fixture = Fixture {
        image,
        paths,
        owner: owner(root)?,
    };
    let payload = b"synthetic intake\n";
    fs::write(fixture.path("incoming").join("weights.txt"), payload).map_err(io("weights.txt"))?;

    let config = "/state/config.toml";
    let init = [
        "config",
        "init",
        "--output",
        config,
        "--catalog",
        "/state/catalog",
    ];
    fixture.run(
        &[&init[..], &["--volume", "/primary"]].concat(),
        false,
        true,
    )?;
    let file = fixture.path("state").join("config.toml");
    let text = fs::read_to_string(&file).map_err(io(file.display()))?;
    let text = small_reserve(&text);
    fs::write(
        &file,
        text + "\n[[volumes]]\nlabel = \"backup\"\npath = \"/backup\"\n",
    )
    .map_err(io(file.display()))?;
    fixture.run(&["init", "--config", config], false, true)?;
    let status = fixture.run(&["status", "--config", config], false, true)?;
    let volumes = status["volumes"].as_array().cloned().unwrap_or_default();
    ensure!(
        !volumes.is_empty() && volumes.iter().all(|v| v["state"] == "mounted"),
        "{status}"
    );
    let revision = format!("{}1", "0".repeat(39));
    let imported = fixture.run(
        &[
            "import",
            "--config",
            config,
            "--path",
            "/incoming",
            "--repo",
            "local/fixture",
            "--revision",
            &revision,
            "--volume",
            "primary",
        ],
        false,
        true,
    )?;
    ensure!(imported["provenance"] == "local-baseline", "{imported}");
    let plan = imported["plan_id"]
        .as_str()
        .ok_or("import has no plan_id")?
        .to_owned();
    fixture.run(
        &[
            "replica", "--config", config, "--plan", &plan, "--volume", "backup",
        ],
        false,
        true,
    )?;
    let snapshot = fixture.run(
        &[
            "catalog-backup",
            "--config",
            config,
            "--output",
            "/state/snapshot.sqlite3",
        ],
        false,
        true,
    )?;
    let saved = fs::read(fixture.path("state").join("snapshot.sqlite3")).map_err(io("snapshot"))?;
    ensure!(snapshot["sha256"] == sha256(&saved).as_str(), "{snapshot}");

    // Fresh catalog; only the independently marked backup path is visible.
    fixture.run(&[&init[..], &["--volume", "/backup"]].concat(), true, true)?;
    let recovery = fixture.path("recovery").join("config.toml");
    let text = fs::read_to_string(&recovery).map_err(io(recovery.display()))?;
    fs::write(&recovery, text.replace("\"primary\"", "\"backup\""))
        .map_err(io(recovery.display()))?;
    fixture.run(&["rebuild", "--config", config], true, true)?;
    let verified = fixture.run(
        &["verify-sealed", "--config", config, "--plan", &plan],
        true,
        true,
    )?;
    ensure!(verified["matched"] == true, "{verified}");
    let kept = fixture
        .path("backup")
        .join("preserved/local/fixture")
        .join(&revision)
        .join("weights.txt");
    ensure!(fs::read(&kept).ok().as_deref() == Some(&payload[..]));
    ensure!(
        fs::read(fixture.path("incoming").join("weights.txt"))
            .ok()
            .as_deref()
            == Some(&payload[..])
    );

    // A different mounted marker must not be adopted by a restarted process.
    let marker = fixture.path("backup").join(".modelprepper-volume.json");
    let original = fs::read(&marker).map_err(io(marker.display()))?;
    let mut identity: Value =
        serde_json::from_slice(&original).map_err(|e| format!("marker: {e}"))?;
    identity["volume_id"] = "00000000-0000-4000-8000-000000000001".into();
    fs::write(&marker, identity.to_string()).map_err(io(marker.display()))?;
    let refused = fixture.run(
        &["verify-sealed", "--config", config, "--plan", &plan],
        true,
        false,
    )?;
    ensure!(refused["ok"] == false, "{refused}");
    ensure!(refused["volume_state"] == "identity_mismatch", "{refused}");
    fs::write(&marker, original).map_err(io(marker.display()))?;
    println!("Offline container intake, restart, replica-only recovery and marker refusal passed.");
    Ok(())
}

/// A tiny fixture must fit on a small test disk.
pub fn small_reserve(text: &str) -> String {
    text.lines()
        .map(|line| {
            if line.starts_with("min_free_bytes =") {
                "min_free_bytes = 1048576"
            } else {
                line
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(unix)]
fn owner(path: &Path) -> Result<String> {
    use std::os::unix::fs::MetadataExt;
    let meta = fs::metadata(path).map_err(io(path.display()))?;
    Ok(format!("{}:{}", meta.uid(), meta.gid()))
}

#[cfg(not(unix))]
fn owner(_: &Path) -> Result<String> {
    Err("run this fixture on Linux with a local Docker engine".into())
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_reserve_line_is_replaced_whatever_its_unit() {
        let text = "[storage]\nmin_free_bytes = \"20 GB\"  # keep free\nmax = 1";
        assert_eq!(
            super::small_reserve(text),
            "[storage]\nmin_free_bytes = 1048576\nmax = 1"
        );
    }
}
