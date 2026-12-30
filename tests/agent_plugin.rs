//! Exercise the local reports advertised by the shipped instructions.
use modelprepper::{Config, vault};
use serde_json::Value;
use std::{fs, path::Path, process::Command};

#[test]
fn plugin_manifests_and_skill_names_match_the_checkout() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("plugins/modelprepper");
    let read = |path: &str| -> Value {
        serde_json::from_slice(&fs::read(root.join(path)).unwrap()).unwrap()
    };
    assert!(root.join("README.md").is_file());
    assert_eq!(
        fs::read(root.join("LICENSE")).unwrap(),
        include_bytes!("../LICENSE")
    );
    let mut portable = read("plugin.json");
    assert_eq!(
        portable.as_object_mut().unwrap().remove("$schema").unwrap(),
        "https://agent-plugins.org/schemas/1.0.0/plugin.schema.json"
    );
    assert_eq!(portable, read(".claude-plugin/plugin.json"));
    assert_eq!(portable["name"], env!("CARGO_PKG_NAME"));
    assert_eq!(portable["version"], env!("CARGO_PKG_VERSION"));
    assert!(!portable["description"].as_str().unwrap().trim().is_empty());
    for name in ["modelprepper", "modelprepper-news"] {
        let text = fs::read_to_string(root.join("skills").join(name).join("SKILL.md")).unwrap();
        let mut lines = text.lines();
        assert_eq!(lines.next(), Some("---"));
        let mut fields = vec![];
        loop {
            let line = lines.next().expect("unterminated skill metadata");
            if line == "---" {
                break;
            }
            fields.push(line.split_once(": ").expect("skill metadata field"));
        }
        assert!(fields.contains(&("name", name)));
        assert!(
            fields
                .iter()
                .any(|(key, value)| *key == "description" && !value.trim().is_empty())
        );
        assert!(lines.any(|line| line.starts_with("# ")));
    }
}

#[test]
fn documented_agent_reports_work_without_catalog_changes() {
    let skill = include_str!("../plugins/modelprepper/skills/modelprepper/SKILL.md");
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let config = Config::default_for(root.join("catalog"), root.join("models"));
    let path = root.join("vault config.toml");
    fs::write(&path, toml::to_string(&config).unwrap()).unwrap();
    vault::initialize(&config).unwrap();
    let db = config.catalog_path.join("catalog.sqlite3");
    let before = fs::read(&db).unwrap();
    for name in [
        "brief",
        "status",
        "alerts",
        "settings",
        "add publisher/model",
    ] {
        let example = format!("modelprepper {name} --inspect-only --json");
        assert!(
            skill.split('`').any(|snippet| snippet == example),
            "{example}"
        );
        let out = Command::new(env!("CARGO_BIN_EXE_modelprepper"))
            .current_dir(&root)
            .args(example.split_whitespace().skip(1))
            .arg("--config")
            .arg(&path)
            .output()
            .unwrap();
        assert!(out.status.success(), "{name}: {out:?}");
        assert!(
            serde_json::from_slice::<Value>(&out.stdout)
                .unwrap()
                .is_object()
        );
        assert_eq!(fs::read(&db).unwrap(), before, "{name}");
    }
}

#[test]
fn stdio_inspection_agrees_with_scoped_cli_and_refuses_changes() {
    use modelprepper::config::Volume;
    use serde_json::json;
    use std::{io::Write, process::Stdio};

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let setup = |name: &str| {
        let mut config = Config::default_for(root.join(name), root.join(format!("{name}-primary")));
        config.volumes.push(Volume {
            label: "second".into(),
            path: root.join(format!("{name}-second")),
        });
        config.storage.min_free_bytes = 1_000_000;
        let path = root.join(format!("{name}.toml"));
        fs::write(&path, toml::to_string(&config).unwrap()).unwrap();
        vault::initialize(&config).unwrap();
        (config, path)
    };
    let (other, default_path) = setup("default");
    let (config, path) = setup("chosen vault");
    for name in ["single", "copied"] {
        let source = root.join(name);
        fs::create_dir(&source).unwrap();
        fs::write(source.join("weights.bin"), name).unwrap();
        let record = vault::import_baseline(
            &config,
            &source,
            &format!("example/{name}"),
            &"a".repeat(40),
            "primary",
        )
        .unwrap();
        if name == "copied" {
            vault::replica(&config, &record.plan_id, "second").unwrap();
        }
    }
    assert_eq!(
        vault::scrub(&config, None, true).unwrap().verified_copies,
        3
    );
    let default_db = other.catalog_path.join("catalog.sqlite3");
    let db = config.catalog_path.join("catalog.sqlite3");
    let untouched = fs::read(&default_db).unwrap();
    let run = |action: &str| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_modelprepper"));
        command
            .current_dir(&root)
            .env("MODELPREPPER_CONFIG", &default_path)
            .args([action, "--config"])
            .arg(&path);
        command
    };
    let session = || {
        let mut server = run("mcp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        {
            let mut input = server.stdin.take().unwrap();
            for (id, (name, arguments)) in [
                ("vault_brief", json!({})),
                ("vault_replica_budget", json!({})),
                ("vault_brief", json!({"config":default_path})),
                ("keep", json!({"apply":true})),
                ("decide", json!({"decision":"approve"})),
            ]
            .into_iter()
            .enumerate()
            {
                let request = json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{
                    "_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}},
                    "name":name,"arguments":arguments
                }});
                writeln!(input, "{request}").unwrap();
            }
        }
        let output = server.wait_with_output().unwrap();
        assert!(
            output.status.success() && output.stderr.is_empty(),
            "{output:?}"
        );
        let replies: Vec<Value> = String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(replies.len(), 5);
        for reply in &replies[2..] {
            assert_eq!(reply["error"]["code"], -32602, "{reply}");
        }
        replies
    };
    let before = fs::read(&db).unwrap();
    let out = run("brief")
        .args(["--inspect-only", "--json"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let cli: Value = serde_json::from_slice(&out.stdout).unwrap();
    let replies = session();
    let brief = &replies[0]["result"]["structuredContent"];
    let budget = &replies[1]["result"]["structuredContent"];
    for report in [&cli, brief, budget] {
        assert_eq!(report["recorded_originals"], 2, "{report}");
        assert_eq!(report["originals_without_backup"], 1);
        assert_eq!(report["network_contact"], false);
    }
    assert_eq!(budget["originals_without_verified_replica"], 1);
    assert_eq!(budget["required_payload_bytes"], 6);
    assert_eq!(budget["physical_independence_checked"], false);
    assert_eq!(budget["transfer_authorized"], false);
    assert_eq!(fs::read(&db).unwrap(), before);
    assert_eq!(fs::read(&default_db).unwrap(), untouched);

    // Simulate an older header on the disposable catalog. Neither report may
    // retry with a writable open or fall back to the unrelated default.
    rusqlite::Connection::open(&db)
        .unwrap()
        .pragma_update(None, "user_version", 11)
        .unwrap();
    let old = fs::read(&db).unwrap();
    for reply in &session()[..2] {
        let result = &reply["result"];
        assert_eq!(result["isError"], true, "{reply}");
        assert_eq!(
            result["structuredContent"]["error"]["code"],
            "catalog_upgrade_required"
        );
    }
    assert_eq!(fs::read(&db).unwrap(), old);
    assert_eq!(fs::read(&default_db).unwrap(), untouched);
}
