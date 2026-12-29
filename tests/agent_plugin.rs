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
