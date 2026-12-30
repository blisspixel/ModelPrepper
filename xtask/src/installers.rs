//! Exercise the real native installer offline, without changing the user PATH.
//!
//! `install.sh` runs on Linux and macOS, `install.ps1` on Windows. Each case
//! packages a fresh archive into its own folder under `target/`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde_json::Value;

use crate::archive::{TarEntry, TarKind, ZipEntry, tar_gz, zip};
use crate::package::{ENTRY_LIMIT, package, sha256, sha512};
use crate::run::Output;
use crate::{Result, ensure, io};

const WINDOWS: bool = cfg!(windows);

struct Case {
    binary: PathBuf,
    version: String,
    _temp: tempfile::TempDir,
    root: PathBuf,
    destination: PathBuf,
    archive: PathBuf,
    digest: String,
    executable: PathBuf,
}

impl Case {
    fn new(binary: &Path, version: &str) -> Result<Self> {
        let target = crate::root().join("target");
        fs::create_dir_all(&target).map_err(io(target.display()))?;
        // Stay inside the workspace on restricted developer machines.
        let temp = tempfile::Builder::new()
            .prefix("installer-test-")
            .tempdir_in(&target)
            .map_err(io("temporary folder"))?;
        let root = temp.path().to_path_buf();
        let destination = root.join("bin with spaces");
        let (archive, digest) = package(binary, &format!("v{version}"), &root.join("release"))?;
        let executable = destination.join(if WINDOWS {
            "modelprepper.exe"
        } else {
            "modelprepper"
        });
        Ok(Self {
            binary: binary.to_path_buf(),
            version: version.to_owned(),
            _temp: temp,
            root,
            destination,
            archive,
            digest,
            executable,
        })
    }

    fn install_with(&self, archive: &Path, digest: &str, version: &str) -> Result<Output> {
        self.install_with_optional_sha512(archive, digest, None, version)
    }

    fn install_with_sha512(
        &self,
        archive: &Path,
        digest: &str,
        digest512: &str,
        version: &str,
    ) -> Result<Output> {
        self.install_with_optional_sha512(archive, digest, Some(digest512), version)
    }

    fn install_with_optional_sha512(
        &self,
        archive: &Path,
        digest: &str,
        digest512: Option<&str>,
        version: &str,
    ) -> Result<Output> {
        let mut command = self.install_command(archive, digest, digest512, version);
        crate::run::capture(&mut command, Duration::from_secs(30))
    }

    fn install_command(
        &self,
        archive: &Path,
        digest: &str,
        digest512: Option<&str>,
        version: &str,
    ) -> Command {
        let script = crate::root().join(if WINDOWS { "install.ps1" } else { "install.sh" });
        let mut command = if WINDOWS {
            let mut command = Command::new("powershell");
            command
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-File",
                ])
                .arg(&script)
                .arg("-NoPath")
                .arg("-InstallDir")
                .arg(&self.destination)
                .args(["-Version", version, "-ArchivePath"])
                .arg(archive)
                .args(["-Sha256", digest]);
            if let Some(d512) = digest512 {
                command.args(["-Sha512", d512]);
            }
            command
        } else {
            let mut command = Command::new("sh");
            command
                .arg(&script)
                .arg("--install-dir")
                .arg(&self.destination)
                .args(["--version", version, "--archive"])
                .arg(archive)
                .args(["--sha256", digest]);
            if let Some(d512) = digest512 {
                command.args(["--sha512", d512]);
            }
            command
        };
        for name in ["TMPDIR", "TMP", "TEMP"] {
            command.env(name, &self.root);
        }
        command
    }

    fn install(&self) -> Result<Output> {
        self.install_with(&self.archive, &self.digest, &format!("v{}", self.version))
    }

    fn install_archive(&self, bytes: &[u8], name: &str) -> Result<Output> {
        let path = self.root.join(name);
        fs::write(&path, bytes).map_err(io(path.display()))?;
        self.install_with(&path, &sha256(bytes), &format!("v{}", self.version))
    }

    fn installed(&self) -> Result<()> {
        let result = self.install()?;
        ensure!(result.ok(), "install failed: {}", result.stderr);
        Ok(())
    }

    fn raw(&self, args: &[&str]) -> Result<Output> {
        crate::run::capture(
            Command::new(&self.executable)
                .arg("--json")
                .args(args)
                .current_dir(&self.root),
            Duration::from_secs(30),
        )
    }

    fn cli(&self, args: &[&str]) -> Result<Value> {
        let output = self.raw(args)?;
        ensure!(output.ok(), "{args:?}: {}", output.stderr);
        serde_json::from_str(&output.stdout).map_err(|e| format!("{args:?}: {e}"))
    }

    fn leftovers(&self) -> Result<Vec<String>> {
        Ok(fs::read_dir(&self.destination)
            .map_err(io(self.destination.display()))?
            .filter_map(|entry| {
                entry
                    .ok()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
            })
            .filter(|name| name.starts_with(".modelprepper"))
            .collect())
    }

    fn rename(&self, from: &str, to: &str) -> Result<()> {
        fs::rename(self.root.join(from), self.root.join(to)).map_err(io(from))
    }
}

fn read(path: &Path) -> Result<Vec<u8>> {
    fs::read(path).map_err(io(path.display()))
}

fn installs_and_upgrades_without_touching_configuration(case: &Case) -> Result<()> {
    case.installed()?;
    ensure!(read(&case.executable)? == read(&case.binary)?);
    ensure!(
        read(&case.destination.join("modelprepper.LICENSE"))?
            == read(&crate::root().join("LICENSE"))?
    );
    let config = case.destination.join("config.toml");
    fs::write(&config, "retain me").map_err(io("config"))?;
    case.installed()?;
    ensure!(read(&config)? == b"retain me");
    ensure!(case.leftovers()?.is_empty(), "{:?}", case.leftovers());
    Ok(())
}

fn installed_cli_runs_a_first_offline_vault_plan(case: &Case) -> Result<()> {
    case.installed()?;
    let config = "first-vault.toml";
    case.cli(&[
        "config",
        "init",
        "--output",
        config,
        "--catalog",
        "catalog",
        "--volume",
        "models",
    ])?;
    case.cli(&["config", "check", "--config", config])?;
    let initialized = case.cli(&["init", "--config", config])?;
    let status = case.cli(&["status", "--config", config])?;
    ensure!(status["vault_id"] == initialized["vault_id"], "{status}");
    ensure!(status["volumes"][0]["state"] == "mounted", "{status}");
    let inventory = crate::root().join("tests/fixtures/inventory.json");
    let plan = case.cli(&[
        "plan",
        "--config",
        config,
        "--inventory",
        &inventory.to_string_lossy(),
        "--available-bytes",
        "500000000000",
    ])?;
    ensure!(plan["payload_bytes"] == 5504, "{plan}");
    ensure!(plan["transfer_authorized"] == false, "{plan}");
    ensure!(plan["workspace_bytes"].is_null(), "{plan}");
    let blockers = plan["blockers"].as_array().cloned().unwrap_or_default();
    ensure!(
        blockers.iter().any(|b| b == "local_inventory_untrusted"),
        "{plan}"
    );
    let preserved = case.cli(&["status", "--config", config])?;
    ensure!(
        preserved["preserved"].as_array().is_some_and(Vec::is_empty),
        "{preserved}"
    );
    Ok(())
}

fn installed_starter_handoffs_keep_the_selected_vault(case: &Case) -> Result<()> {
    case.installed()?;
    let selected = case.root.join("vault \u{03b1} settings.toml");
    let selected = selected.to_str().ok_or("non-UTF-8 test directory")?;
    for (config, folder, budget) in [
        ("default.toml", "default vault", "10MB"),
        (selected, "chosen vault", "20MB"),
    ] {
        case.cli(&[
            "setup",
            "--config",
            config,
            "--root",
            folder,
            "--budget",
            budget,
            "--reserve",
            "1MB",
            "--yes",
        ])?;
    }
    let run = |args: &[&str]| -> Result<Value> {
        let output = crate::run::capture(
            Command::new(&case.executable)
                .arg("--json")
                .args(args)
                .current_dir(&case.root)
                .env("MODELPREPPER_CONFIG", case.root.join("default.toml")),
            Duration::from_secs(30),
        )?;
        ensure!(output.ok(), "{args:?}: {}", output.stderr);
        let result: Value = serde_json::from_str(&output.stdout).map_err(|e| e.to_string())?;
        ensure!(
            result["network_contact"] == false && result["transfer_authorized"] == false,
            "{result}"
        );
        Ok(result)
    };
    let preview = |args: &Value, repo: &Value| -> Result<()> {
        let mut argv = args
            .as_array()
            .ok_or("missing review_args")?
            .iter()
            .map(|arg| arg.as_str().ok_or("non-string review argument"))
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let repo = repo.as_str().ok_or("missing repository")?;
        ensure!(
            argv == ["add", repo, "--review", "--config", selected],
            "{args}"
        );
        // Exercise the actual handoff without contacting a publisher.
        argv[2] = "--inspect-only";
        let result = run(&argv)?;
        ensure!(
            result["repo_id"] == repo && result["storage_limit_bytes"] == 20_000_000,
            "{result}"
        );
        Ok(())
    };
    for (option, field) in [("--starter", "entries"), ("--packs", "packs")] {
        let default = run(&["add", option])?;
        if field == "entries" {
            ensure!(default["storage_limit_bytes"] == 10_000_000, "{default}");
        }
        for row in default[field].as_array().ok_or("missing default rows")? {
            ensure!(row.get("review_args").is_none(), "{row}");
        }
        let report = run(&["add", option, "--config", selected])?;
        let rows = report[field].as_array().ok_or("missing scoped rows")?;
        ensure!(!rows.is_empty(), "{report}");
        for row in rows {
            if field == "entries" {
                preview(&row["review_args"], &row["repo_id"])?;
            } else {
                let models = row["models"].as_array().ok_or("missing pack models")?;
                let commands = row["review_args"]
                    .as_array()
                    .ok_or("missing pack arguments")?;
                ensure!(
                    !models.is_empty() && models.len() == commands.len(),
                    "{row}"
                );
                for (args, repo) in commands.iter().zip(models) {
                    preview(args, repo)?;
                }
            }
        }
    }
    Ok(())
}

fn installed_cli_adds_a_disk_to_an_initialized_vault(case: &Case) -> Result<()> {
    case.installed()?;
    let config = "vault.toml";
    case.cli(&[
        "setup",
        "--config",
        config,
        "--root",
        "vault",
        "--budget",
        "10MB",
        "--reserve",
        "1MB",
        "--yes",
    ])?;
    let alerts = case.cli(&["alerts", "--config", config, "--fail-on-open"])?;
    ensure!(
        alerts["open_count"] == 0 && alerts["alerts"] == serde_json::json!([]),
        "{alerts}"
    );
    case.cli(&[
        "settings",
        "--config",
        config,
        "set",
        "download-window",
        "22:00-06:00",
    ])?;
    let status = case.cli(&["status", "--config", config])?;
    ensure!(
        status["summary"]["download_window_utc"] == "22:00-06:00",
        "{status}"
    );
    let folder = case.root.join("backup disk");
    fs::create_dir(&folder).map_err(io("backup disk"))?;
    let path = folder.to_str().ok_or("backup path")?;
    let args = [
        "add-volume",
        "--config",
        config,
        "--label",
        "spare",
        "--path",
        path,
    ];
    let before = read(&case.root.join(config))?;
    let preview = case.cli(&args)?;
    ensure!(
        preview["status"] == "volume_preview" && preview["transfer_authorized"] == false,
        "{preview}"
    );
    ensure!(read(&case.root.join(config))? == before);
    ensure!(
        fs::read_dir(&folder)
            .map_err(io("backup disk"))?
            .next()
            .is_none()
    );
    let mut confirm = args.to_vec();
    confirm.extend([
        "--confirm",
        preview["confirmation"].as_str().ok_or("no confirmation")?,
    ]);
    let registered = case.cli(&confirm)?;
    ensure!(registered["status"] == "volume_registered", "{registered}");
    ensure!(!case.raw(&confirm)?.ok());
    let status = case.cli(&["status", "--config", config])?;
    ensure!(
        status["vault_id"] == preview["vault_id"]
            && status["volumes"][1]["label"] == "spare"
            && status["volumes"][1]["state"] == "mounted",
        "{status}"
    );
    ensure!(status["replicas"] == serde_json::json!([]), "{status}");
    ensure!(
        status["summary"]["originals_without_backup"] == 0
            && status["summary"]["timer_installed"] == serde_json::Value::Null
            && status["summary"]["automatic_expiration"] == false,
        "{status}"
    );
    let kit = case.root.join("offline kit");
    fs::create_dir(&kit).map_err(io("offline kit"))?;
    let archive = kit.join("runtime.tar");
    fs::write(&archive, b"tiny archive fixture").map_err(io("local archive"))?;
    let mut args = vec![
        "keep-tools",
        "--config",
        config,
        "--path",
        "offline kit",
        "--name",
        "runtime",
    ];
    let review = case.cli(&args)?;
    ensure!(
        review["saved"] == false && review["transfer_authorized"] == false,
        "{review}"
    );
    args.extend([
        "--confirm",
        review["preview"].as_str().ok_or("tool preview")?,
    ]);
    fs::write(&archive, b"different content").map_err(io("changed local archive"))?;
    ensure!(!case.raw(&args)?.ok());
    fs::write(&archive, b"tiny archive fixture").map_err(io("local archive"))?;
    let saved = case.cli(&args)?;
    ensure!(
        saved["saved"] == true && saved["provenance"] == "local-baseline",
        "{saved}"
    );
    ensure!(read(&archive)? == b"tiny archive fixture");
    let plan = saved["plan_id"].as_str().ok_or("tool id")?;
    let checked = case.cli(&["verify-sealed", "--config", config, "--plan", plan])?;
    ensure!(checked["matched"] == true, "{checked}");
    Ok(())
}

fn installed_cli_recovers_from_the_backup_volume_alone(case: &Case) -> Result<()> {
    case.installed()?;
    let config = "vault.toml";
    case.cli(&[
        "config",
        "init",
        "--output",
        config,
        "--catalog",
        "catalog",
        "--volume",
        "primary",
    ])?;
    let config_path = case.root.join(config);
    let text =
        crate::container::small_reserve(&fs::read_to_string(&config_path).map_err(io(config))?);
    fs::write(
        &config_path,
        text + "\n[[volumes]]\nlabel = \"backup\"\npath = \"backup\"\n",
    )
    .map_err(io(config))?;
    case.cli(&["init", "--config", config])?;
    let incoming = case.root.join("incoming");
    fs::create_dir(&incoming).map_err(io("incoming"))?;
    fs::write(incoming.join("weights.txt"), b"native recovery fixture").map_err(io("weights"))?;
    // A byte-for-byte recovery can still contain an unsupported GGUF.
    fs::write(incoming.join("sample.gguf"), b"GGUF\x63\0\0\0").map_err(io("sample"))?;
    let revision = "a".repeat(40);
    let custody = case.cli(&[
        "import",
        "--config",
        config,
        "--path",
        "incoming",
        "--repo",
        "local/fixture",
        "--revision",
        &revision,
        "--volume",
        "primary",
    ])?;
    let plan = custody["plan_id"].as_str().ok_or("no plan_id")?.to_owned();
    case.cli(&[
        "replica", "--config", config, "--plan", &plan, "--volume", "backup",
    ])?;
    for path in ["primary", "incoming"] {
        case.rename(path, &format!("unavailable-{path}"))?;
    }
    let verified = case.cli(&[
        "verify-sealed",
        "--config",
        config,
        "--plan",
        &plan,
        "--volume",
        "backup",
    ])?;
    ensure!(verified["matched"] == true, "{verified}");
    ensure!(verified["copy_kind"] == "replica", "{verified}");
    let receipt = case.cli(&[
        "catalog-backup",
        "--config",
        config,
        "--output",
        "snapshot.sqlite3",
    ])?;
    let snapshot = read(&case.root.join("snapshot.sqlite3"))?;
    ensure!(receipt["sha256"] == sha256(&snapshot).as_str(), "{receipt}");
    ensure!(receipt["size_bytes"] == snapshot.len() as u64, "{receipt}");
    case.rename("catalog", "unavailable-catalog")?;

    let recovery = "recovery.toml";
    case.cli(&[
        "config",
        "init",
        "--output",
        recovery,
        "--catalog",
        "fresh-catalog",
        "--volume",
        "backup",
    ])?;
    let path = case.root.join(recovery);
    let text = fs::read_to_string(&path).map_err(io(recovery))?;
    fs::write(&path, text.replace("\"primary\"", "\"backup\"")).map_err(io(recovery))?;
    case.rename("backup", "detached-backup")?;
    let unavailable = case.raw(&["rebuild", "--config", recovery])?;
    ensure!(!unavailable.ok());
    let error: Value = serde_json::from_str(&unavailable.stderr).map_err(|e| e.to_string())?;
    ensure!(
        error["error"]["code"] == "volume_identity_missing",
        "{error}"
    );
    ensure!(!case.root.join("fresh-catalog/catalog.sqlite3").exists());
    ensure!(!case.root.join("backup").exists());
    case.rename("detached-backup", "backup")?;
    let rebuilt = case.cli(&["rebuild", "--config", recovery])?;
    ensure!(
        rebuilt["custody_count"] == 1 && rebuilt["replica_count"] == 0,
        "{rebuilt}"
    );
    ensure!(
        rebuilt["damaged"].as_array().is_some_and(Vec::is_empty),
        "{rebuilt}"
    );
    ensure!(
        rebuilt["conflicts"].as_array().is_some_and(Vec::is_empty),
        "{rebuilt}"
    );
    ensure!(rebuilt["approvals_transferred"] == false, "{rebuilt}");
    let status = case.cli(&["status", "--config", recovery])?;
    let missing_history = serde_json::json!(["local/fixture"]);
    ensure!(
        rebuilt["unknown_upstream_history"] == missing_history,
        "{rebuilt}"
    );
    ensure!(
        status["unknown_upstream_history"] == missing_history,
        "{status}"
    );
    ensure!(status["upstream"] == serde_json::json!([]), "{status}");
    let recovered = &status["preserved"][0];
    ensure!(recovered["plan_id"] == plan.as_str(), "{status}");
    ensure!(recovered["provenance"] == "local-baseline", "{status}");
    let report = case.cli(&["verify-sealed", "--config", recovery, "--plan", &plan])?;
    ensure!(report["matched"] == true, "{report}");
    ensure!(
        report["copy_kind"] == "custody" && report["volume_label"] == "backup",
        "{report}"
    );
    let payload = case
        .root
        .join("backup/preserved/local/fixture")
        .join(&revision)
        .join("weights.txt");
    let bundle = payload
        .parent()
        .and_then(Path::to_str)
        .ok_or("bundle path")?;
    let checked = case.raw(&["inspect-gguf", "--bundle", bundle])?;
    ensure!(!checked.ok());
    let inspection: Value = serde_json::from_str(&checked.stdout).map_err(|e| e.to_string())?;
    ensure!(
        inspection["status"] == "unsupported"
            && inspection["selected"] == 1
            && inspection["runtime_authorized"] == false
            && inspection["bundle_id"] == plan.as_str(),
        "{inspection}"
    );
    fs::write(&payload, b"damaged").map_err(io("payload"))?;
    let damaged = case.raw(&["verify-sealed", "--config", recovery, "--plan", &plan])?;
    ensure!(!damaged.ok());
    let damaged: Value = serde_json::from_str(&damaged.stdout).map_err(|e| e.to_string())?;
    ensure!(damaged["matched"] == false, "{damaged}");
    let partial = case.raw(&["rebuild", "--config", recovery])?;
    ensure!(!partial.ok());
    let report: Value = serde_json::from_str(&partial.stdout).map_err(|e| e.to_string())?;
    ensure!(
        report["status"] == "partial" && report["ok"] == false,
        "{report}"
    );
    ensure!(
        report["damaged"].as_array().is_some_and(|d| !d.is_empty()),
        "{report}"
    );
    ensure!(
        report["unconfirmed_copies"] == serde_json::json!([format!("backup:{plan}")]),
        "{report}"
    );
    ensure!(report["custody_count"] == 1, "{report}");
    for name in ["catalog", "primary", "incoming"] {
        ensure!(!case.root.join(name).exists(), "{name} reappeared");
    }
    Ok(())
}

fn checksum_mismatch_retains_previous_binary(case: &Case) -> Result<()> {
    case.installed()?;
    let before = read(&case.executable)?;
    let result = case.install_with(
        &case.archive,
        &"0".repeat(64),
        &format!("v{}", case.version),
    )?;
    ensure!(!result.ok());
    ensure!(
        result.stderr.to_lowercase().contains("checksum mismatch"),
        "{}",
        result.stderr
    );
    ensure!(read(&case.executable)? == before);
    Ok(())
}

fn wrong_version_and_bad_arguments_do_not_install(case: &Case) -> Result<()> {
    #[cfg(unix)]
    {
        let script = format!("#!/bin/sh\necho 'modelprepper {}'\nexit 1\n", case.version);
        let archive = tar_gz(vec![
            TarEntry::file("modelprepper", script.as_bytes(), 0o755),
            TarEntry::file("LICENSE", b"test", 0o644),
        ])
        .map_err(io("tar"))?;
        fs::create_dir(&case.destination).map_err(io("destination"))?;
        fs::write(&case.executable, b"previous").map_err(io("existing executable"))?;
        let result = case.install_archive(&archive, "failed-check.tar.gz")?;
        ensure!(
            !result.ok() && result.stderr.contains("version check failed"),
            "{}",
            result.stderr
        );
        ensure!(read(&case.executable)? == b"previous");
        fs::remove_file(&case.executable).map_err(io("fixture"))?;
    }
    for version in ["v999.0.0", "bad/version"] {
        ensure!(
            !case
                .install_with(&case.archive, &case.digest, version)?
                .ok(),
            "{version}"
        );
        ensure!(!case.executable.exists());
    }
    ensure!(
        !case
            .install_with(&case.archive, "bad", &format!("v{}", case.version))?
            .ok()
    );
    Ok(())
}

fn assert_retained(case: &Case, license: bool) -> Result<()> {
    ensure!(read(&case.executable)? == b"previous executable");
    ensure!(read(&case.destination.join("config.toml"))? == b"retain me");
    let path = case.destination.join("modelprepper.LICENSE");
    if license {
        ensure!(read(&path)? == b"previous license");
    } else {
        ensure!(!path.try_exists().map_err(io("license"))?);
    }
    ensure!(case.leftovers()?.is_empty(), "{:?}", case.leftovers());
    for entry in fs::read_dir(&case.root).map_err(io("installer work area"))? {
        let entry = entry.map_err(io("installer work entry"))?;
        let name = entry.file_name();
        ensure!(
            !name.to_string_lossy().starts_with("modelprepper-install"),
            "installer workspace leaked: {name:?}"
        );
    }
    Ok(())
}

fn staged_version_failure_preserves_installation(case: &Case) -> Result<()> {
    fs::create_dir(&case.destination).map_err(io("destination"))?;
    fs::write(&case.executable, b"previous executable").map_err(io("executable"))?;
    fs::write(case.destination.join("config.toml"), b"retain me").map_err(io("config"))?;
    fs::write(
        case.destination.join("modelprepper.LICENSE"),
        b"previous license",
    )
    .map_err(io("license"))?;
    let result = case.install_with_sha512(
        &case.archive,
        &case.digest,
        &sha512(&read(&case.archive)?),
        "v999.0.0",
    )?;
    ensure!(!result.ok());
    ensure!(
        result
            .stderr
            .to_lowercase()
            .contains("binary version does not match"),
        "{}",
        result.stderr
    );
    assert_retained(case, true)
}

fn failed_replacement_restores_previous_license_state(case: &Case) -> Result<()> {
    fs::create_dir(&case.destination).map_err(io("destination"))?;
    fs::write(&case.executable, b"previous executable").map_err(io("executable"))?;
    fs::write(case.destination.join("config.toml"), b"retain me").map_err(io("config"))?;
    let version = format!("v{}", case.version);
    let digest512 = sha512(&read(&case.archive)?);
    // Windows cannot replace an executable when a reader denies delete sharing.
    #[cfg(windows)]
    let lock = {
        use std::os::windows::fs::OpenOptionsExt;
        fs::OpenOptions::new()
            .read(true)
            .share_mode(1) // FILE_SHARE_READ
            .open(&case.executable)
            .map_err(io("lock installed executable"))?
    };
    // Unix can rename over a running program. Fail that one rename in the
    // fixture while delegating all other renames, including rollback, to mv.
    #[cfg(unix)]
    let path = {
        use std::os::unix::fs::PermissionsExt;
        let mv = case.root.join("mv");
        fs::write(
            &mv,
            r#"#!/bin/sh
for dest do :; done
if [ "$dest" = "$MP_LOCKED" ]; then
    # Interrupt the installer between publication and rollback.
    if [ "$MP_INTERRUPT" = yes ]; then kill -TERM "$PPID" || exit 2; fi
    exit 1
fi
PATH=$MP_PATH exec mv "$@"
"#,
        )
        .map_err(io("rename fixture"))?;
        fs::set_permissions(&mv, fs::Permissions::from_mode(0o755)).map_err(io("mode"))?;
        let original = std::env::var_os("PATH").ok_or("missing PATH")?;
        let injected = std::env::join_paths(
            std::iter::once(case.root.clone()).chain(std::env::split_paths(&original)),
        )
        .map_err(|e| e.to_string())?;
        (original, injected)
    };
    for license in [false, true] {
        if license {
            fs::write(
                case.destination.join("modelprepper.LICENSE"),
                b"previous license",
            )
            .map_err(io("license"))?;
        }
        let mut command =
            case.install_command(&case.archive, &case.digest, Some(&digest512), &version);
        #[cfg(unix)]
        command
            .env("PATH", &path.1)
            .env("MP_PATH", &path.0)
            .env("MP_INTERRUPT", if license { "yes" } else { "no" })
            .env("MP_LOCKED", &case.executable);
        let result = crate::run::capture(&mut command, Duration::from_secs(30))?;
        ensure!(!result.ok());
        ensure!(
            result
                .stderr
                .to_lowercase()
                .contains("executable replacement failed"),
            "{}",
            result.stderr
        );
        assert_retained(case, license)?;
    }
    #[cfg(windows)]
    drop(lock);
    case.installed()?;
    ensure!(read(&case.executable)? == read(&case.binary)?);
    ensure!(
        read(&case.destination.join("modelprepper.LICENSE"))?
            == read(&crate::root().join("LICENSE"))?
    );
    ensure!(case.leftovers()?.is_empty());
    Ok(())
}

fn archive_paths_and_extra_entries_are_rejected(case: &Case) -> Result<()> {
    let wrong = if WINDOWS {
        "other.exe"
    } else {
        "modelprepper.exe"
    };
    for entry in ["../escape", wrong] {
        let (bytes, name) = if WINDOWS {
            let file = ZipEntry {
                name: entry,
                data: b"not an executable",
                mode: 0o100644,
                deflate: false,
            };
            (zip(&[file]), "bad.zip")
        } else {
            (
                tar_gz(vec![TarEntry::file(entry, b"bad", 0o644)]).map_err(io("tar"))?,
                "bad.tar.gz",
            )
        };
        ensure!(!case.install_archive(&bytes, name)?.ok(), "{entry}");
        ensure!(!case.executable.exists());
        ensure!(!case.root.join("escape").exists());
    }
    Ok(())
}

fn packaging_refuses_to_replace_existing_release_asset(case: &Case) -> Result<()> {
    let before = read(&case.archive)?;
    let manifest =
        fs::read_to_string(case.root.join("release/SHA512SUMS")).map_err(io("SHA512SUMS"))?;
    ensure!(
        manifest == format!("{}  {}\n", sha512(&before), crate::file_name(&case.archive)),
        "{manifest}"
    );
    let again = package(
        &case.binary,
        &format!("v{}", case.version),
        &case.root.join("release"),
    );
    ensure!(
        again
            .as_ref()
            .is_err_and(|e| e.ends_with(crate::package::ALREADY_EXISTS)),
        "{again:?}"
    );
    ensure!(read(&case.archive)? == before);
    Ok(())
}

fn linked_archive_entries_are_rejected_before_extraction(case: &Case) -> Result<()> {
    let (bytes, name) = if WINDOWS {
        let entries = [
            ZipEntry {
                name: "modelprepper.exe",
                data: b"../escape",
                mode: 0o120777,
                deflate: false,
            },
            ZipEntry {
                name: "LICENSE",
                data: b"fixture",
                mode: 0o100644,
                deflate: false,
            },
        ];
        (zip(&entries), "linked.zip")
    } else {
        let entries = vec![
            TarEntry {
                name: "modelprepper",
                mode: 0o777,
                kind: TarKind::Symlink {
                    target: "../escape",
                },
            },
            TarEntry::file("LICENSE", b"fixture", 0o644),
        ];
        (tar_gz(entries).map_err(io("tar"))?, "linked.tar.gz")
    };
    ensure!(!case.install_archive(&bytes, name)?.ok());
    ensure!(!case.executable.exists());
    Ok(())
}

fn extra_archive_entries_are_rejected(case: &Case) -> Result<()> {
    let (bytes, name) = if WINDOWS {
        let binary = read(&case.binary)?;
        let entries = [
            ZipEntry {
                name: "modelprepper.exe",
                data: &binary,
                mode: 0o100755,
                deflate: false,
            },
            ZipEntry {
                name: "LICENSE",
                data: b"fixture",
                mode: 0o100644,
                deflate: false,
            },
            ZipEntry {
                name: "extra",
                data: b"unexpected",
                mode: 0o100644,
                deflate: false,
            },
        ];
        (zip(&entries), "extra.zip")
    } else {
        let entries = ["modelprepper", "LICENSE", "extra"]
            .into_iter()
            .map(|entry| TarEntry::file(entry, b"bad", 0o644))
            .collect();
        (tar_gz(entries).map_err(io("tar"))?, "extra.tar.gz")
    };
    ensure!(!case.install_archive(&bytes, name)?.ok());
    ensure!(!case.executable.exists());
    Ok(())
}

fn truncated_archive_retains_previous_installation(case: &Case) -> Result<()> {
    case.installed()?;
    let before = read(&case.executable)?;
    let truncated = read(&case.archive)?[..100].to_vec();
    let result = case.install_archive(&truncated, &crate::file_name(&case.archive))?;
    ensure!(!result.ok());
    ensure!(read(&case.executable)? == before);
    ensure!(case.leftovers()?.is_empty(), "{:?}", case.leftovers());
    Ok(())
}

fn oversized_entries_are_rejected_before_installation(case: &Case) -> Result<()> {
    let binary = read(&case.binary)?;
    let limit = usize::try_from(ENTRY_LIMIT).expect("fits");
    let bytes = if WINDOWS {
        let mut license = vec![0u8; limit];
        license.push(b'x');
        zip(&[
            ZipEntry {
                name: "modelprepper.exe",
                data: &binary,
                mode: 0o100755,
                deflate: true,
            },
            ZipEntry {
                name: "LICENSE",
                data: &license,
                mode: 0o100644,
                deflate: true,
            },
        ])
    } else {
        let zeros = std::io::Read::take(std::io::repeat(0), ENTRY_LIMIT + 1);
        tar_gz(vec![
            TarEntry::file("modelprepper", &binary, 0o755),
            TarEntry {
                name: "LICENSE",
                mode: 0o644,
                kind: TarKind::File {
                    size: ENTRY_LIMIT + 1,
                    data: Box::new(zeros),
                },
            },
        ])
        .map_err(io("tar"))?
    };
    let result = case.install_archive(&bytes, &crate::file_name(&case.archive))?;
    ensure!(!result.ok());
    ensure!(result.stderr.contains("128 MiB"), "{}", result.stderr);
    ensure!(!case.executable.exists());
    Ok(())
}

fn destination_file_collision_does_not_replace_user_data(case: &Case) -> Result<()> {
    fs::write(&case.destination, b"unrelated user data").map_err(io("destination"))?;
    ensure!(!case.install()?.ok());
    ensure!(read(&case.destination)? == b"unrelated user data");
    Ok(())
}

fn sha512_verification_and_mismatch_rejection(case: &Case) -> Result<()> {
    let bytes = read(&case.archive)?;
    let good512 = sha512(&bytes);
    let version = format!("v{}", case.version);
    let ok = case.install_with_sha512(&case.archive, &case.digest, &good512, &version)?;
    ensure!(ok.ok(), "valid SHA-512 install failed: {}", ok.stderr);
    let installed = read(&case.executable)?;

    let bad512 = "0".repeat(128);
    let bad = case.install_with_sha512(&case.archive, &case.digest, &bad512, &version)?;
    ensure!(!bad.ok(), "wrong SHA-512 unexpectedly succeeded");
    ensure!(
        bad.stderr.contains("SHA-512 checksum mismatch"),
        "{}",
        bad.stderr
    );
    ensure!(read(&case.executable)? == installed);
    ensure!(case.leftovers()?.is_empty());
    Ok(())
}

fn release_provenance_before_install(case: &Case) -> Result<()> {
    let verifier = case.root.join(if WINDOWS { "gh.cmd" } else { "gh" });
    let script = if WINDOWS {
        "@echo off\r\necho %* > \"%MP_RECORD%\"\r\nexit /b %MP_STATUS%\r\n"
    } else {
        "#!/bin/sh\nprintf '%s\\n' \"$*\" > \"$MP_RECORD\"\nexit \"$MP_STATUS\"\n"
    };
    fs::write(&verifier, script).map_err(io("verifier"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&verifier, fs::Permissions::from_mode(0o755)).map_err(io("mode"))?;
    }
    let original = std::env::var_os("PATH").ok_or("missing PATH")?;
    let path = std::env::join_paths(
        std::iter::once(case.root.clone()).chain(std::env::split_paths(&original)),
    )
    .map_err(|e| e.to_string())?;
    let record = case.root.join("verification");
    let version = format!("v{}", case.version);
    let commit = "a".repeat(40);
    let run = |source: &str, status: &str| {
        let mut command = case.install_command(&case.archive, &case.digest, None, &version);
        command
            .env("PATH", &path)
            .env("MP_RECORD", &record)
            .env("MP_STATUS", status)
            .arg(if WINDOWS {
                "-VerifyOnlineSource"
            } else {
                "--verify-online-source"
            })
            .arg(source);
        crate::run::capture(&mut command, Duration::from_secs(30))
    };
    fs::create_dir(&case.destination).map_err(io("destination"))?;
    fs::write(&case.executable, b"previous").map_err(io("existing executable"))?;
    ensure!(!run("short", "0")?.ok());
    ensure!(!record.exists());
    let denied = run(&commit, "1")?;
    ensure!(
        !denied.ok() && denied.stderr.contains("provenance verification failed"),
        "{}",
        denied.stderr
    );
    ensure!(read(&case.executable)? == b"previous");
    let args = fs::read_to_string(&record).map_err(io("record"))?;
    ensure!(args.starts_with("attestation verify "), "{args}");
    ensure!(args.contains(&format!("modelprepper-{version}-")), "{args}");
    ensure!(args.trim().ends_with(&format!("--hostname github.com --repo blisspixel/ModelPrepper --deny-self-hosted-runners --signer-workflow blisspixel/ModelPrepper/.github/workflows/release.yml --source-ref refs/tags/{version} --source-digest {commit}")), "{args}");
    let accepted = run(&commit, "0")?;
    ensure!(accepted.ok(), "{}", accepted.stderr);
    ensure!(read(&case.executable)? == read(&case.binary)?);
    Ok(())
}

type Test = fn(&Case) -> Result<()>;

const TESTS: [(&str, Test); 18] = [
    (
        "installed_starter_handoffs_keep_the_selected_vault",
        installed_starter_handoffs_keep_the_selected_vault,
    ),
    (
        "failed_replacement_restores_previous_license_state",
        failed_replacement_restores_previous_license_state,
    ),
    (
        "staged_version_failure_preserves_installation",
        staged_version_failure_preserves_installation,
    ),
    (
        "release_provenance_before_install",
        release_provenance_before_install,
    ),
    (
        "installed_cli_adds_a_disk_to_an_initialized_vault",
        installed_cli_adds_a_disk_to_an_initialized_vault,
    ),
    (
        "installs_and_upgrades_without_touching_configuration",
        installs_and_upgrades_without_touching_configuration,
    ),
    (
        "installed_cli_runs_a_first_offline_vault_plan",
        installed_cli_runs_a_first_offline_vault_plan,
    ),
    (
        "installed_cli_recovers_from_the_backup_volume_alone",
        installed_cli_recovers_from_the_backup_volume_alone,
    ),
    (
        "checksum_mismatch_retains_previous_binary",
        checksum_mismatch_retains_previous_binary,
    ),
    (
        "wrong_version_and_bad_arguments_do_not_install",
        wrong_version_and_bad_arguments_do_not_install,
    ),
    (
        "archive_paths_and_extra_entries_are_rejected",
        archive_paths_and_extra_entries_are_rejected,
    ),
    (
        "packaging_refuses_to_replace_existing_release_asset",
        packaging_refuses_to_replace_existing_release_asset,
    ),
    (
        "linked_archive_entries_are_rejected_before_extraction",
        linked_archive_entries_are_rejected_before_extraction,
    ),
    (
        "extra_archive_entries_are_rejected",
        extra_archive_entries_are_rejected,
    ),
    (
        "truncated_archive_retains_previous_installation",
        truncated_archive_retains_previous_installation,
    ),
    (
        "oversized_entries_are_rejected_before_installation",
        oversized_entries_are_rejected_before_installation,
    ),
    (
        "destination_file_collision_does_not_replace_user_data",
        destination_file_collision_does_not_replace_user_data,
    ),
    (
        "sha512_verification_and_mismatch_rejection",
        sha512_verification_and_mismatch_rejection,
    ),
];

pub fn main(binary: &Path) -> Result<()> {
    let binary = fs::canonicalize(binary).map_err(io(binary.display()))?;
    let output = Command::new(&binary)
        .arg("--version")
        .output()
        .map_err(io(binary.display()))?;
    let text = String::from_utf8_lossy(&output.stdout);
    let version = text
        .split_whitespace()
        .nth(1)
        .ok_or("binary printed no version")?
        .to_owned();
    let mut failures = Vec::new();
    for (name, test) in TESTS {
        let outcome = Case::new(&binary, &version).and_then(|case| test(&case));
        match outcome {
            Ok(()) => println!("{name} ... ok"),
            Err(error) => {
                println!("{name} ... FAILED");
                failures.push(format!("{name}: {error}"));
            }
        }
    }
    if failures.is_empty() {
        println!("{} installer checks passed.", TESTS.len());
        Ok(())
    } else {
        Err(failures.join("\n"))
    }
}

#[cfg(all(test, unix))]
#[test]
fn mac_installer_distinguishes_intel_rosetta_and_download_failure() {
    // Supply the checksum list locally and simulate a timeout on the archive.
    let fixture = r#"
        uname() { case "$1" in -s) echo Darwin ;; -m) echo "$CPU" ;; esac; }
        sysctl() { [ "$*" = "-n sysctl.proc_translated" ] && echo "$TRANSLATED"; }
        curl() {
            while [ "$1" != --output ]; do shift; done
            case "$3" in
                */SHA256SUMS) printf '%064d  modelprepper-v1.2.3-aarch64-apple-darwin.tar.gz\n' 0 > "$2" ;;
                *) echo "requested $3" >&2; return 28 ;;
            esac
        }
        set -- --version v1.2.3 --install-dir "$HOME/bin"
        . "$0"
    "#;
    for (cpu, translated, supported) in [
        ("x86_64", "0", false),
        ("x86_64", "", false),
        ("x86_64", "1", true),
        ("arm64", "0", true),
    ] {
        let home = tempfile::tempdir().unwrap();
        fs::create_dir(home.path().join("bin")).unwrap();
        let installed = home.path().join("bin/modelprepper");
        fs::write(&installed, b"previous").unwrap();
        let result = Command::new("sh")
            .args(["-c", fixture])
            .arg(crate::root().join("install.sh"))
            .env("CPU", cpu)
            .env("TRANSLATED", translated)
            .env("HOME", home.path())
            .output()
            .unwrap();
        let error = String::from_utf8(result.stderr).unwrap();
        assert!(!result.status.success());
        assert_eq!(fs::read(installed).unwrap(), b"previous");
        if supported {
            assert!(
                error
                    .contains("Could not download modelprepper-v1.2.3-aarch64-apple-darwin.tar.gz"),
                "{error}"
            );
            assert!(error.contains("--archive and --sha256"), "{error}");
        } else {
            assert!(error.contains("Intel Macs are unsupported"), "{error}");
            assert!(!error.contains("requested "), "{error}");
        }
    }
}
