//! Catalog references are research evidence, never automatic download locations.
use serde_json::Value;
use std::{collections::BTreeSet, fs, process::Command};
use tempfile::TempDir;
use url::Url;

const SOURCES: &str = include_str!("../resources/model-sources.json");
const GUIDE: &str = include_str!("../docs/model-sources.md");

#[test]
fn source_ids_are_unique_and_references_are_documented_public_links() {
    let catalog: Value = serde_json::from_str(SOURCES).unwrap();
    let mut ids = BTreeSet::new();
    for source in catalog["sources"].as_array().unwrap() {
        let id = source["id"].as_str().unwrap();
        assert!(!id.is_empty() && ids.insert(id), "{id}");
        let references = source["references"].as_array().unwrap();
        assert!(!references.is_empty(), "{id}");
        for reference in references {
            let link = reference.as_str().unwrap();
            let url = Url::parse(link).unwrap();
            assert_eq!(url.scheme(), "https", "{id}");
            assert!(
                url.username().is_empty() && url.password().is_none(),
                "{id}"
            );
            assert!(GUIDE.contains(&format!("]({link})")), "{id}: {link}");
        }
    }
}

#[test]
fn publisher_constraints_page_through_research_leads_offline() {
    let catalog: Value = serde_json::from_str(SOURCES).unwrap();
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("publishers.toml"),
        "schema_version = 1\nrole = 'publisher'\nstatus = 'research_candidate'\n",
    )
    .unwrap();
    let mut ids = BTreeSet::new();
    let mut after = None::<String>;
    loop {
        let mut command = Command::new(env!("CARGO_BIN_EXE_modelprepper"));
        command.current_dir(dir.path()).args([
            "discover",
            "--file",
            "publishers.toml",
            "--limit",
            "3",
            "--json",
        ]);
        if let Some(cursor) = &after {
            command.arg("--after").arg(cursor);
        }
        let output = command.output().unwrap();
        assert!(output.status.success(), "{output:?}");
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        for key in [
            "ranked",
            "network_contact",
            "downloads_started",
            "transfer_authorized",
            "vault_mutated",
        ] {
            assert_eq!(report[key], false, "{key}");
        }
        let page = report["matches"].as_array().unwrap();
        assert!((1..=3).contains(&page.len()));
        for item in page {
            assert_eq!(report["reviewed_at"], catalog["reviewed_at"]);
            let source = catalog["sources"]
                .as_array()
                .unwrap()
                .iter()
                .find(|entry| entry["id"] == item["id"])
                .unwrap();
            assert_eq!(item["references"], source["references"]);
            assert_eq!(item["status"], "research_candidate");
            assert!(
                item["roles"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|role| role == "publisher")
            );
            assert!(ids.insert(item["id"].as_str().unwrap().to_owned()));
        }
        let Some(cursor) = report["next_after"].as_str() else {
            break;
        };
        assert_eq!(page.last().unwrap()["id"], cursor);
        after = Some(cursor.to_owned());
    }
    for id in [
        "publisher-direct",
        "ai2",
        "ibm-granite",
        "microsoft-bitnet",
        "mistral",
        "openeurollm",
        "qwen",
        "vosk",
    ] {
        assert!(ids.contains(id), "missing publisher {id}");
    }
}
