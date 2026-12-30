use super::*;
use crate::fixture::{Server, response};
use serde_json::json;
use sha1::{Digest, Sha1};

const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

fn sibling(path: &str, bytes: &[u8]) -> Value {
    let mut git = Sha1::new();
    git.update(format!("blob {}\0", bytes.len()));
    git.update(bytes);
    json!({"rfilename": path, "size": bytes.len(), "blobId": crate::integrity::hex(&git.finalize())})
}

fn document() -> (Value, Vec<u8>) {
    let config = br#"{"model_type":"fixture"}"#.to_vec();
    let mut weight = sibling("model.safetensors", b"weights");
    weight["lfs"] = json!({"sha256": digest(b"weights"), "size": 7});
    let meta = json!({"id": "owner/model", "sha": COMMIT, "private": false, "gated": false, "cardData": {"license": "mit"}, "siblings": [sibling("LICENSE", licenses::MIT.as_bytes()), sibling("config.json", &config), sibling("tokenizer.json", b"{}"), weight]});
    (meta, config)
}

fn inspect(meta: &Value, bodies: Vec<Vec<u8>>) -> Result<Resolution> {
    inspect_pair(meta, meta, bodies)
}

fn inspect_pair(moving: &Value, pinned: &Value, bodies: Vec<Vec<u8>>) -> Result<Resolution> {
    let mut replies = vec![
        response(200, "", &serde_json::to_vec(moving).unwrap()),
        response(200, "", &serde_json::to_vec(pinned).unwrap()),
    ];
    replies.extend(bodies.into_iter().map(|body| response(200, "", &body)));
    let server = Server::new(replies);
    let result = resolve_with(
        &Http::fixture(&server.origin),
        &server.origin,
        "owner/model",
        "main",
    );
    let requests = server.finish();
    assert!(requests[0].starts_with("GET /api/models/owner/model/revision/main?blobs=true "));
    assert!(requests[1].contains(&format!("/revision/{COMMIT}?blobs=true")));
    for request in &requests[2..] {
        assert!(request.contains(&format!("/resolve/{COMMIT}/")));
    }
    result
}

#[test]
fn publisher_task_is_checked_on_both_metadata_reads_before_any_file() {
    let (mut meta, config) = document();
    let tag = "text-generation";
    meta["pipeline_tag"] = json!(tag);
    let reply = |row: &Value| response(200, "", &serde_json::to_vec(row).unwrap());
    let inspect_task = |replies: Vec<Vec<u8>>| {
        let server = Server::new(replies);
        let resolved = resolve_with_task(
            &Http::fixture(&server.origin),
            &server.origin,
            "owner/model",
            COMMIT,
            Some(tag),
        );
        let requests = server.finish();
        if resolved.is_err() {
            assert!(requests.iter().all(|r| r.contains(&format!(
                "/api/models/owner/model/revision/{COMMIT}?blobs=true"
            ))));
        }
        resolved
    };
    let resolution = inspect_task(vec![
        reply(&meta),
        reply(&meta),
        response(200, "", licenses::MIT.as_bytes()),
        response(200, "", &config),
    ])
    .unwrap();
    assert_eq!(resolution.inventory.source.resolved_revision, COMMIT);
    assert_eq!(resolution.inventory.license.status, EvidenceStatus::Matched);
    assert!(!resolution.transfer_authorized);

    let mut missing = meta.clone();
    missing.as_object_mut().unwrap().remove("pipeline_tag");
    missing["cardData"]["pipeline_tag"] = json!(tag);
    assert_eq!(
        inspect_task(vec![reply(&missing)]).unwrap_err().code,
        "source_identity_changed"
    );
    for (field, value, code) in [
        (
            "pipeline_tag",
            json!("Text-Generation"),
            "source_identity_changed",
        ),
        ("pipeline_tag", json!(null), "source_identity_changed"),
        ("pipeline_tag", json!([tag]), "source_identity_changed"),
        ("sha", json!("a".repeat(40)), "source_identity_changed"),
        ("private", json!(true), "access_restricted"),
        ("gated", json!("auto"), "access_restricted"),
    ] {
        let mut changed = meta.clone();
        changed[field] = value;
        for replies in [vec![reply(&changed)], vec![reply(&meta), reply(&changed)]] {
            assert_eq!(inspect_task(replies).unwrap_err().code, code);
        }
    }
    assert_eq!(
        resolve_for_task("owner/model", "main", None, tag)
            .unwrap_err()
            .code,
        "invalid_hash"
    );

    // Explicit requests are not scoped by publisher task filters.
    meta["pipeline_tag"] = json!({"unexpected": true});
    let unscoped = inspect(&meta, vec![licenses::MIT.as_bytes().to_vec(), config]).unwrap();
    assert_eq!(unscoped.inventory.source.resolved_revision, COMMIT);
}

#[test]
fn public_resolution_pins_and_checks_evidence_without_downloading_weights() {
    let (mut meta, config) = document();
    meta["siblings"].as_array_mut().unwrap().extend([
        sibling("README.md", b"readme"),
        sibling("modeling.py", b"code"),
        sibling("onnx/model.onnx", b"alternative"),
    ]);
    let resolved = inspect(&meta, vec![licenses::MIT.as_bytes().to_vec(), config]).unwrap();
    assert_eq!(resolved.inventory.source.resolved_revision, COMMIT);
    assert_eq!(resolved.inventory.layout, "transformers-safetensors-v1");
    assert_eq!(resolved.inventory.license.status, EvidenceStatus::Matched);
    assert_eq!(
        resolved.evidence[0].sha256,
        digest(licenses::MIT.as_bytes())
    );
    assert!(!resolved.transfer_authorized);
    let config = crate::Config::default_for("catalog".into(), "models".into());
    let preview = crate::build_plan(&config, &resolved.inventory, u64::MAX).unwrap();
    assert_eq!(
        preview.blockers,
        vec![crate::plan::Blocker::LocalInventoryUntrusted]
    );
    assert!(preview.excluded_files.contains(&"onnx/model.onnx".into()));
}

#[test]
fn rejects_changed_pin_missing_identities_and_contradictory_lfs_sizes() {
    let (meta, _) = document();
    let mut changed = meta.clone();
    changed["sha"] = json!("a".repeat(40));
    assert_eq!(
        inspect_pair(&meta, &changed, vec![]).unwrap_err().code,
        "source_identity_changed"
    );
    for (field, value, code) in [
        ("blobId", json!("bad"), "invalid_hash"),
        ("rfilename", json!("../escape"), "unsafe_path"),
    ] {
        let mut changed = meta.clone();
        changed["siblings"][0][field] = value;
        assert_eq!(inspect(&changed, vec![]).unwrap_err().code, code);
    }
    let mut changed = meta.clone();
    changed["siblings"][3]["lfs"]["size"] = json!(8);
    assert_eq!(
        inspect(&changed, vec![]).unwrap_err().code,
        "invalid_source_metadata"
    );
    changed["siblings"][3]["lfs"]["size"] = json!(7);
    changed["siblings"][3]["lfs"]["sha256"] = json!("bad");
    assert_eq!(inspect(&changed, vec![]).unwrap_err().code, "invalid_hash");
    let mut changed = meta.clone();
    changed["siblings"][1]["rfilename"] = json!("license");
    assert_eq!(
        inspect(&changed, vec![]).unwrap_err().code,
        "path_collision"
    );
}

#[test]
fn restricted_or_incomplete_api_responses_fail_before_file_fetches() {
    let (meta, _) = document();
    for (field, value, code) in [
        ("private", json!(true), "access_restricted"),
        ("gated", json!("auto"), "access_restricted"),
        ("gated", Value::Null, "access_restricted"),
        ("id", json!("other/model"), "source_identity_changed"),
        ("sha", json!("bad"), "invalid_hash"),
        (
            "siblings",
            json!([{"rfilename":"a"}]),
            "invalid_source_metadata",
        ),
    ] {
        let mut changed = meta.clone();
        changed[field] = value;
        let server = Server::new(vec![response(
            200,
            "",
            &serde_json::to_vec(&changed).unwrap(),
        )]);
        assert_eq!(
            resolve_with(
                &Http::fixture(&server.origin),
                &server.origin,
                "owner/model",
                "main"
            )
            .unwrap_err()
            .code,
            code
        );
        server.finish();
    }
    assert!(resolve("bad", "main").is_err());
    assert!(resolve("owner/model", "../bad").is_err());
    assert_eq!(endpoint("bad", &[]).unwrap_err().code, "invalid_source");
    assert_eq!(
        endpoint("mailto:a", &[]).unwrap_err().code,
        "invalid_source"
    );
}

#[test]
fn missing_changed_or_conflicting_licenses_never_match() {
    let (meta, config) = document();
    let mut missing = meta.clone();
    missing["siblings"].as_array_mut().unwrap().remove(0);
    let result = inspect(&missing, vec![config.clone()]).unwrap();
    assert_eq!(result.inventory.license.status, EvidenceStatus::Unreviewed);
    assert!(result.evidence.is_empty());
    let mut unknown = meta.clone();
    unknown["cardData"] = Value::Null;
    assert_eq!(
        inspect(
            &unknown,
            vec![licenses::MIT.as_bytes().to_vec(), config.clone()]
        )
        .unwrap()
        .inventory
        .license
        .status,
        EvidenceStatus::Conflicting
    );
    let restricted = format!("{}\nNo commercial use.", licenses::MIT).into_bytes();
    let mut changed = meta.clone();
    changed["siblings"][0] = sibling("LICENSE", &restricted);
    assert_eq!(
        inspect(&changed, vec![restricted, config.clone()])
            .unwrap()
            .inventory
            .license
            .status,
        EvidenceStatus::Conflicting
    );
    let mut notice = meta.clone();
    notice["siblings"]
        .as_array_mut()
        .unwrap()
        .push(sibling("NOTICE", b"notice"));
    let captured = inspect(
        &notice,
        vec![
            licenses::MIT.as_bytes().to_vec(),
            b"notice".to_vec(),
            config.clone(),
        ],
    )
    .unwrap();
    assert_eq!(
        captured.inventory.license.status,
        EvidenceStatus::NoticePresent
    );
    assert!(captured.evidence.iter().any(|item| {
        item.path == "NOTICE" && item.text == "notice" && item.sha256 == digest(b"notice")
    }));
    let restrictive = b"Copyright 2020 Example\nAdditional terms: no commercial use.\n";
    let mut restricted_notice = meta.clone();
    restricted_notice["siblings"]
        .as_array_mut()
        .unwrap()
        .push(sibling("NOTICE.txt", restrictive));
    let restricted_notice = inspect(
        &restricted_notice,
        vec![
            licenses::MIT.as_bytes().to_vec(),
            restrictive.to_vec(),
            config.clone(),
        ],
    )
    .unwrap();
    assert_eq!(
        restricted_notice.inventory.license.status,
        EvidenceStatus::NoticePresent
    );
    assert_ne!(
        restricted_notice.inventory.license.status,
        EvidenceStatus::Matched
    );
    assert!(
        restricted_notice
            .evidence
            .iter()
            .any(|item| item.path == "NOTICE.txt" && item.text.contains("no commercial use"))
    );
    let mut mismatched = meta.clone();
    let altered = format!("{}\nNo commercial use.", licenses::MIT).into_bytes();
    mismatched["siblings"][0] = sibling("LICENSE", &altered);
    mismatched["siblings"]
        .as_array_mut()
        .unwrap()
        .push(sibling("NOTICE.txt", b"attribution"));
    assert_eq!(
        inspect(
            &mismatched,
            vec![altered, b"attribution".to_vec(), config.clone()],
        )
        .unwrap()
        .inventory
        .license
        .status,
        EvidenceStatus::Conflicting
    );
    let mut apache = meta.clone();
    apache["cardData"]["license"] = json!("apache-2.0");
    apache["siblings"][0] = sibling("LICENSE", licenses::APACHE.as_bytes());
    apache["siblings"]
        .as_array_mut()
        .unwrap()
        .push(sibling("NOTICE.txt", b"Copyright 2024 Example"));
    let apache = inspect(
        &apache,
        vec![
            licenses::APACHE.as_bytes().to_vec(),
            b"Copyright 2024 Example".to_vec(),
            config.clone(),
        ],
    )
    .unwrap();
    assert_eq!(
        apache.inventory.license.status,
        EvidenceStatus::NoticePresent
    );
    let shown = crate::present::render_resolution(&apache, false, 80);
    assert!(shown.starts_with("notice_present"), "{shown}");
    assert!(shown.contains("apache-2.0  notice_present"), "{shown}");
    let json = serde_json::to_value(&apache).unwrap();
    assert_eq!(json["inventory"]["license"]["status"], "notice_present");
    assert_eq!(
        inspect(&meta, vec![vec![b'a'; licenses::MIT.len()]])
            .unwrap_err()
            .code,
        "hash_mismatch"
    );
    let mut invalid = meta.clone();
    invalid["siblings"][0] = sibling("LICENSE", &[255]);
    assert_eq!(
        inspect(&invalid, vec![vec![255]]).unwrap_err().code,
        "invalid_license_encoding"
    );
    let mut huge = meta.clone();
    huge["siblings"][0]["size"] = json!(METADATA_LIMIT + 1);
    assert_eq!(
        inspect(&huge, vec![]).unwrap_err().code,
        "metadata_too_large"
    );
}

#[test]
fn unsupported_config_tokenizer_and_weight_choices_stay_unsupported() {
    for config in [
        b"null".to_vec(),
        br#"{"auto_map":{},"model_type":"fixture"}"#.to_vec(),
        b"{}".to_vec(),
    ] {
        let (mut meta, _) = document();
        meta["siblings"][1] = sibling("config.json", &config);
        assert_eq!(
            inspect(&meta, vec![licenses::MIT.as_bytes().to_vec(), config])
                .unwrap()
                .inventory
                .layout,
            "unsupported"
        );
    }
    let (meta, config) = document();
    for remove in [1, 2, 3] {
        let mut changed = meta.clone();
        changed["siblings"].as_array_mut().unwrap().remove(remove);
        let mut bodies = vec![licenses::MIT.as_bytes().to_vec()];
        if remove != 1 {
            bodies.push(config.clone());
        }
        assert_eq!(
            inspect(&changed, bodies).unwrap().inventory.layout,
            "unsupported"
        );
    }
    let mut invalid = meta.clone();
    invalid["siblings"][1] = sibling("config.json", b"not json");
    assert_eq!(
        inspect(
            &invalid,
            vec![licenses::MIT.as_bytes().to_vec(), b"not json".to_vec()]
        )
        .unwrap_err()
        .code,
        "invalid_layout"
    );
    let mut huge = meta.clone();
    huge["siblings"][1]["size"] = json!(METADATA_LIMIT + 1);
    assert_eq!(
        inspect(&huge, vec![licenses::MIT.as_bytes().to_vec()])
            .unwrap_err()
            .code,
        "metadata_too_large"
    );
}

#[test]
fn a_large_weight_index_has_its_own_bounded_ceiling() {
    // Large mixture-of-experts releases publish indices well above 2 MiB.
    let shards = [
        "model-00001-of-00002.safetensors",
        "model-00002-of-00002.safetensors",
    ];
    // About 70 bytes per entry, so 40,000 entries is roughly 2.7 MiB.
    let weight_map = (0..40_000)
        .map(|n| {
            (
                format!("model.layers.{n}.mlp.experts.weight"),
                json!(shards[n % 2]),
            )
        })
        .collect::<serde_json::Map<_, _>>();
    let bytes = serde_json::to_vec(&json!({ "weight_map": weight_map })).unwrap();
    assert!(bytes.len() as u64 > METADATA_LIMIT);
    let (mut meta, config) = document();
    let siblings = meta["siblings"].as_array_mut().unwrap();
    siblings.remove(3);
    siblings.extend([
        sibling("model-00001-of-00002.safetensors", b"a"),
        sibling("model-00002-of-00002.safetensors", b"b"),
        sibling("model.safetensors.index.json", &bytes),
    ]);
    let resolved = inspect(
        &meta,
        vec![licenses::MIT.as_bytes().to_vec(), config.clone(), bytes],
    )
    .unwrap();
    assert_eq!(resolved.inventory.layout, "transformers-safetensors-v1");

    let last = meta["siblings"].as_array().unwrap().len() - 1;
    meta["siblings"][last]["size"] = json!(WEIGHT_INDEX_LIMIT + 1);
    let error = inspect(&meta, vec![licenses::MIT.as_bytes().to_vec(), config]).unwrap_err();
    assert_eq!(error.code, "metadata_too_large");
    assert!(error.message.contains("weight index"));
}

#[test]
fn shard_indices_must_close_exactly_over_the_selected_weight_set() {
    for (index, supported, error) in [
        (
            json!({"weight_map":{"a":"model-00001-of-00002.safetensors","b":"model-00002-of-00002.safetensors"}}),
            true,
            false,
        ),
        (
            json!({"weight_map":{"a":"model-00001-of-00002.safetensors"}}),
            false,
            false,
        ),
        (
            json!({"weight_map":{"a":"../missing.safetensors"}}),
            false,
            false,
        ),
        (json!({"weight_map":{"a":3}}), false, false),
        (json!({"weight_map":{}}), false, false),
        (json!({}), false, false),
        (json!("not json"), false, true),
    ] {
        let (mut meta, config) = document();
        let bytes = if error {
            b"not json".to_vec()
        } else {
            serde_json::to_vec(&index).unwrap()
        };
        let siblings = meta["siblings"].as_array_mut().unwrap();
        siblings.remove(3);
        siblings.extend([
            sibling("model-00001-of-00002.safetensors", b"a"),
            sibling("model-00002-of-00002.safetensors", b"b"),
            sibling("model.safetensors.index.json", &bytes),
        ]);
        let result = inspect(
            &meta,
            vec![licenses::MIT.as_bytes().to_vec(), config, bytes],
        );
        if error {
            assert_eq!(result.unwrap_err().code, "invalid_layout");
        } else {
            assert_eq!(
                result.unwrap().inventory.layout == "transformers-safetensors-v1",
                supported
            );
        }
    }
}

#[test]
fn tokenizer_configuration_cannot_silently_require_repository_code() {
    for (bytes, supported, invalid) in [
        (b"{}".as_slice(), true, false),
        (b"null", false, false),
        (
            br#"{"auto_map":{"AutoTokenizer":"tokenizer.Custom"}}"#,
            false,
            false,
        ),
        (br#"{"trust_remote_code":true}"#, false, false),
        (b"bad json", false, true),
    ] {
        let (mut meta, config) = document();
        meta["siblings"]
            .as_array_mut()
            .unwrap()
            .push(sibling("tokenizer_config.json", bytes));
        let result = inspect(
            &meta,
            vec![licenses::MIT.as_bytes().to_vec(), config, bytes.to_vec()],
        );
        if invalid {
            assert_eq!(result.unwrap_err().code, "invalid_layout");
        } else {
            assert_eq!(
                result.unwrap().inventory.layout == "transformers-safetensors-v1",
                supported
            );
        }
    }
    let (mut meta, _) = document();
    let config = br#"{"model_type":"fixture","trust_remote_code":true}"#.to_vec();
    meta["siblings"][1] = sibling("config.json", &config);
    assert_eq!(
        inspect(&meta, vec![licenses::MIT.as_bytes().to_vec(), config])
            .unwrap()
            .inventory
            .layout,
        "unsupported"
    );
}

#[test]
fn missing_repository_and_revision_are_not_generic_http_errors() {
    let missing = Server::new(vec![response(401, "", b"{}")]);
    let error = resolve_with(
        &Http::fixture(&missing.origin),
        &missing.origin,
        "owner/model",
        "main",
    )
    .unwrap_err();
    assert_eq!(error.code, "repository_not_found_or_private");
    assert!(error.message.contains("private"), "{}", error.message);
    missing.finish();

    let revision = Server::new(vec![response(404, "", b"{}")]);
    let error = resolve_with(
        &Http::fixture(&revision.origin),
        &revision.origin,
        "owner/model",
        "missing-ref",
    )
    .unwrap_err();
    assert_eq!(error.code, "revision_not_found");
    assert!(error.message.contains("revision"), "{}", error.message);
    revision.finish();
}

#[test]
fn gguf_only_repositories_report_layout_and_roles() {
    let weight = b"GGUF-fixture";
    let mut gguf = sibling("model-q4_k_m.gguf", weight);
    gguf["lfs"] = json!({"sha256": digest(weight), "size": weight.len()});
    let meta = json!({
        "id": "owner/model",
        "sha": COMMIT,
        "private": false,
        "gated": false,
        "cardData": {"license": "mit"},
        "siblings": [sibling("LICENSE", licenses::MIT.as_bytes()), sibling("README.md", b"readme"), gguf]
    });
    let resolved = inspect(&meta, vec![licenses::MIT.as_bytes().to_vec()]).unwrap();
    assert_eq!(resolved.inventory.layout, "gguf-v1");
    let file = resolved
        .inventory
        .files
        .iter()
        .find(|file| file.path.ends_with(".gguf"))
        .unwrap();
    assert_eq!(file.role, Role::Weight);
    assert!(file.required);
    assert_eq!(
        resolved
            .inventory
            .files
            .iter()
            .find(|file| file.path == "README.md")
            .unwrap()
            .role,
        Role::Documentation
    );
    assert_eq!(
        resolved
            .inventory
            .files
            .iter()
            .find(|file| file.path == "LICENSE")
            .unwrap()
            .role,
        Role::License
    );
}

#[test]
fn a_projector_is_not_a_weight_and_the_declared_base_is_not_resolved() {
    let quant_bytes = b"quant";
    let projector_bytes = b"proj";
    let mut quant = sibling("model-UD-Q4_K_M.gguf", quant_bytes);
    quant["lfs"] = json!({"sha256": digest(quant_bytes), "size": quant_bytes.len()});
    let mut projector = sibling("mmproj-BF16.gguf", projector_bytes);
    projector["lfs"] = json!({"sha256": digest(projector_bytes), "size": projector_bytes.len()});
    let meta = json!({
        "id": "owner/model",
        "sha": COMMIT,
        "private": false,
        "gated": false,
        "cardData": {"license": "mit", "base_model": ["Qwen/Qwen3.8-27B", "ignored/second"]},
        "siblings": [sibling("LICENSE", licenses::MIT.as_bytes()), quant, projector, sibling("nested/mmproj-F16.gguf", b"no")]
    });
    let resolved = inspect(&meta, vec![licenses::MIT.as_bytes().to_vec()]).unwrap();
    let projector = resolved
        .inventory
        .files
        .iter()
        .find(|file| file.path == "mmproj-BF16.gguf")
        .unwrap();
    assert_eq!(projector.role, Role::Projector);
    assert!(!projector.required);
    let quant = resolved
        .inventory
        .files
        .iter()
        .find(|file| file.path == "model-UD-Q4_K_M.gguf")
        .unwrap();
    assert_eq!(quant.role, Role::Weight);
    assert!(quant.required);
    let nested = resolved
        .inventory
        .files
        .iter()
        .find(|file| file.path == "nested/mmproj-F16.gguf")
        .unwrap();
    assert_eq!(nested.role, Role::Projector);
    assert!(!nested.required);
    let base = resolved.inventory.base.as_ref().unwrap();
    assert_eq!(base.repo_id, "Qwen/Qwen3.8-27B");
    assert!(base.revision.is_none());
    assert!(base.license_id.is_empty());

    let mut ignored = meta.clone();
    ignored["cardData"]["base_model"] = json!("not a repository");
    let without = inspect(&ignored, vec![licenses::MIT.as_bytes().to_vec()]).unwrap();
    assert!(without.inventory.base.is_none());
    let mut named = meta.clone();
    named["cardData"]["base_model"] = json!("https://huggingface.co/Qwen/Qwen3.8-27B");
    let declared = inspect(&named, vec![licenses::MIT.as_bytes().to_vec()]).unwrap();
    assert_eq!(declared.inventory.base.unwrap().repo_id, "Qwen/Qwen3.8-27B");
}

#[test]
fn role_selection_is_narrow_and_all_license_paths_are_evidence() {
    for (path, role) in [
        ("LICENSE.md", Role::License),
        ("vendor/COPYING.txt", Role::License),
        ("NOTICE.md", Role::Notice),
        ("generation_config.json", Role::Config),
        ("vocab.txt", Role::Tokenizer),
        ("tokenizer.model", Role::Tokenizer),
        ("chat_template.jinja", Role::Template),
        ("chat_template.json", Role::Template),
        ("README.md", Role::Documentation),
        ("adapter_model.safetensors", Role::Other),
        ("onnx/model.safetensors", Role::Other),
        ("pytorch_model.bin", Role::Other),
        ("mmproj-BF16.gguf", Role::Projector),
        ("model-Q4_K_M.gguf", Role::Weight),
        ("nested/mmproj-BF16.gguf", Role::Projector),
        ("Q8_0/model-Q8_0-00001-of-00002.gguf", Role::Weight),
    ] {
        assert_eq!(classify(path), role);
    }
    let (mut meta, config) = document();
    meta["cardData"]["license"] = json!("apache-2.0");
    meta["siblings"][0] = sibling("LICENSE", licenses::APACHE.as_bytes());
    assert_eq!(
        inspect(&meta, vec![licenses::APACHE.as_bytes().to_vec(), config])
            .unwrap()
            .inventory
            .license
            .status,
        EvidenceStatus::Matched
    );
}

#[test]
fn evidence_requests_and_combined_bytes_are_bounded() {
    let (mut meta, _) = document();
    for index in 0..16 {
        meta["siblings"]
            .as_array_mut()
            .unwrap()
            .push(sibling(&format!("vendor{index}/LICENSE"), b""));
    }
    assert_eq!(
        inspect(&meta, vec![]).unwrap_err().code,
        "too_many_evidence_files"
    );
    let (mut meta, _) = document();
    let large = vec![b'x'; METADATA_LIMIT as usize];
    meta["siblings"][0] = sibling("LICENSE", &large);
    meta["siblings"]
        .as_array_mut()
        .unwrap()
        .push(sibling("vendor/LICENSE", b"a"));
    assert_eq!(
        inspect(&meta, vec![large]).unwrap_err().code,
        "metadata_too_large"
    );
}

/// A release without terms files or a separate tokenizer directory keeps the
/// inventory, evidence, and preview bytes it had before those features existed.
#[test]
fn a_plain_release_keeps_its_inventory_evidence_and_plan_identity() {
    let (meta, config) = document();
    let resolved = inspect(&meta, vec![licenses::MIT.as_bytes().to_vec(), config]).unwrap();
    let policy = crate::Config::default_for("catalog".into(), "models".into());
    let preview = crate::build_plan(&policy, &resolved.inventory, u64::MAX).unwrap();
    assert_eq!(
        digest(&serde_json::to_vec(&resolved.inventory).unwrap()),
        "a6edc177eabe902f5a6f1e4f6d99cb121152c146fd4c8097b0c481ec661a6969"
    );
    assert_eq!(
        digest(&serde_json::to_vec(&resolved.evidence).unwrap()),
        "96c59e4c1317da60f51d751bc3d2668c8b2e2b11d352dc0e6be7d08c373f3792"
    );
    assert_eq!(
        preview.plan_id,
        "b4a536c2942bd5f4ca8b3ee74c55193d0c478dd504d4e0fec67d3ceb0b9a18ab"
    );
    assert_eq!(
        digest(&serde_json::to_vec(&preview).unwrap()),
        "2a736b4681f8b9bfd23afedd83ed830d7d849527e920947fe1d258d24dc2cb80"
    );
}

#[test]
fn legal_text_is_preserved_without_granting_a_license() {
    for path in [
        "LEGAL.md",
        "TERMS",
        "terms_of_use.txt",
        "Terms-of-Use.md",
        "terms_of_service",
        "Terms-of-Service.txt",
        "acceptable_use.md",
        "ACCEPTABLE-USE",
    ] {
        assert_eq!(classify(path), Role::Policy, "{path}");
    }
    for path in [
        "docs/LEGAL.md",
        "LEGALLY.md",
        "myterms.txt",
        "terms.md.py",
        "TERMS.pdf",
        "privacy.md",
    ] {
        assert_eq!(classify(path), Role::Other, "{path}");
    }
    let (mut meta, config) = document();
    let files = meta["siblings"].as_array_mut().unwrap();
    files.retain(|f| f["rfilename"] != "LICENSE");
    // Even a byte-for-byte license template is only terms evidence here.
    files.push(sibling("LEGAL.md", licenses::MIT.as_bytes()));
    let resolved = inspect(&meta, vec![licenses::MIT.as_bytes().to_vec(), config]).unwrap();
    assert_ne!(resolved.inventory.license.status, EvidenceStatus::Matched);
    assert!(resolved.inventory.license.paths.is_empty());
    let captured = resolved
        .evidence
        .iter()
        .find(|e| e.path == "LEGAL.md")
        .unwrap();
    assert_eq!(captured.sha256, digest(licenses::MIT.as_bytes()));
    let policy = crate::Config::default_for("catalog".into(), "models".into());
    let preview = crate::build_plan(&policy, &resolved.inventory, u64::MAX).unwrap();
    assert!(
        preview
            .selected_files
            .iter()
            .any(|f| f.path == "LEGAL.md" && f.role == Role::Policy && f.required)
    );
}

#[test]
fn publisher_terms_are_selected_and_captured_without_changing_the_verdict() {
    for (path, role) in [
        ("USAGE_POLICY", Role::Policy),
        ("usage_policy.md", Role::Policy),
        ("USE_POLICY.md", Role::Policy),
        ("Acceptable-Use-Policy.txt", Role::Policy),
        ("ACCEPTABLE_USE_POLICY", Role::Policy),
        ("POLICY.md", Role::Other),
        ("USAGE_POLICY.pdf", Role::Other),
        ("PRIVACY_POLICY.md", Role::Other),
        ("docs/USAGE_POLICY", Role::Other),
    ] {
        assert_eq!(classify(path), role, "{path}");
    }
    let terms = b"Do not use this model to harm people.\n";
    let (mut meta, config) = document();
    meta["siblings"]
        .as_array_mut()
        .unwrap()
        .push(sibling("USAGE_POLICY", terms));
    let resolved = inspect(
        &meta,
        vec![licenses::MIT.as_bytes().to_vec(), terms.to_vec(), config],
    )
    .unwrap();
    assert_eq!(resolved.inventory.license.status, EvidenceStatus::Matched);
    assert_eq!(resolved.inventory.license.paths, vec!["LICENSE"]);
    let file = resolved
        .inventory
        .files
        .iter()
        .find(|file| file.path == "USAGE_POLICY")
        .unwrap();
    assert_eq!(file.role, Role::Policy);
    assert!(file.required);
    let captured = resolved
        .evidence
        .iter()
        .find(|item| item.path == "USAGE_POLICY")
        .unwrap();
    assert_eq!(captured.sha256, digest(terms));
    assert_eq!(captured.text.as_bytes(), terms);
    let policy = crate::Config::default_for("catalog".into(), "models".into());
    let preview = crate::build_plan(&policy, &resolved.inventory, u64::MAX).unwrap();
    assert_eq!(
        preview.blockers,
        vec![crate::plan::Blocker::LocalInventoryUntrusted]
    );
    assert!(
        preview
            .selected_files
            .iter()
            .any(|file| file.path == "USAGE_POLICY")
    );
    let shown = crate::present::render_resolution(&resolved, false, 120);
    assert!(shown.contains("pinned"), "{shown}");
    assert!(shown.contains("terms  USAGE_POLICY"), "{shown}");
    // A terms file beside a license that does not match does not rescue it.
    let restricted = format!("{}\nNo commercial use.", licenses::MIT).into_bytes();
    meta["siblings"][0] = sibling("LICENSE", &restricted);
    let (_, config) = document();
    let conflicting = inspect(&meta, vec![restricted, terms.to_vec(), config]).unwrap();
    assert_eq!(
        conflicting.inventory.license.status,
        EvidenceStatus::Conflicting
    );
}

/// A terms file that cannot be captured stays selected, is recorded with a
/// reason, and never fails resolution or changes the verdict.
#[test]
fn an_uncapturable_terms_file_is_recorded_and_never_fails_resolution() {
    let reasons = |resolved: &Resolution| {
        resolved
            .terms_not_captured
            .iter()
            .map(|item| (item.path.clone(), item.reason.clone()))
            .collect::<Vec<_>>()
    };
    let not_captured = |resolved: &Resolution| {
        assert!(
            resolved
                .evidence
                .iter()
                .all(|item| item.path != "USAGE_POLICY")
        );
        let policy = crate::Config::default_for("catalog".into(), "models".into());
        let preview = crate::build_plan(&policy, &resolved.inventory, u64::MAX).unwrap();
        assert!(
            preview
                .selected_files
                .iter()
                .any(|file| file.path == "USAGE_POLICY")
        );
    };
    // Not UTF-8.
    let binary = b"\xff\xfe terms".to_vec();
    let (mut meta, config) = document();
    meta["siblings"]
        .as_array_mut()
        .unwrap()
        .push(sibling("USAGE_POLICY", &binary));
    let resolved = inspect(
        &meta,
        vec![licenses::MIT.as_bytes().to_vec(), binary, config.clone()],
    )
    .unwrap();
    assert_eq!(resolved.inventory.license.status, EvidenceStatus::Matched);
    assert_eq!(
        reasons(&resolved),
        [("USAGE_POLICY".to_owned(), "not_utf8".to_owned())]
    );
    not_captured(&resolved);
    let shown = crate::present::render_resolution(&resolved, false, 160);
    assert!(shown.contains("text not captured: not_utf8"), "{shown}");
    // Larger than one metadata file: not fetched.
    let (mut meta, _) = document();
    let mut large = sibling("USAGE_POLICY", b"terms");
    large["size"] = json!(METADATA_LIMIT + 1);
    meta["siblings"].as_array_mut().unwrap().push(large);
    let resolved = inspect(
        &meta,
        vec![licenses::MIT.as_bytes().to_vec(), config.clone()],
    )
    .unwrap();
    assert_eq!(resolved.inventory.license.status, EvidenceStatus::Matched);
    assert_eq!(
        reasons(&resolved),
        [("USAGE_POLICY".to_owned(), "file_too_large".to_owned())]
    );
    // License evidence already fills the combined byte limit: not fetched.
    let (mut meta, _) = document();
    let full = vec![b'x'; METADATA_LIMIT as usize];
    meta["siblings"][0] = sibling("LICENSE", &full);
    meta["siblings"]
        .as_array_mut()
        .unwrap()
        .push(sibling("USAGE_POLICY", b"terms"));
    let resolved = inspect(&meta, vec![full, config.clone()]).unwrap();
    assert_eq!(
        reasons(&resolved),
        [("USAGE_POLICY".to_owned(), "evidence_byte_limit".to_owned())]
    );
    // Sixteen license files already fill the file limit: not fetched.
    let (mut meta, _) = document();
    let mut bodies = vec![licenses::MIT.as_bytes().to_vec()];
    for index in 0..15 {
        meta["siblings"]
            .as_array_mut()
            .unwrap()
            .push(sibling(&format!("vendor{index}/LICENSE"), b"vendor"));
        bodies.push(b"vendor".to_vec());
    }
    meta["siblings"]
        .as_array_mut()
        .unwrap()
        .push(sibling("USAGE_POLICY", b"terms"));
    bodies.push(config);
    let resolved = inspect(&meta, bodies).unwrap();
    assert_eq!(
        reasons(&resolved),
        [("USAGE_POLICY".to_owned(), "evidence_file_limit".to_owned())]
    );
}

#[test]
fn a_gguf_selection_carries_root_terms_only() {
    let license = licenses::MIT.as_bytes();
    let meta = json!({"id": "owner/model", "sha": COMMIT, "private": false, "gated": false, "cardData": {"license": "mit"}, "siblings": [
        sibling("LICENSE", license),
        sibling("USAGE_POLICY", b"terms"),
        sibling("docs/USAGE_POLICY", b"nested"),
        sibling("model-Q4_K_M.gguf", b"quant"),
    ]});
    let resolved = inspect(&meta, vec![license.to_vec(), b"terms".to_vec()]).unwrap();
    assert_eq!(resolved.inventory.layout, "gguf-v1");
    let mut policy = crate::Config::default_for("catalog".into(), "models".into());
    policy.files.profile = "selected-gguf-v1".into();
    let preview = crate::plan::build_plan_selecting(
        &policy,
        &resolved.inventory,
        u64::MAX,
        &["model-Q4_K_M.gguf".into()],
    )
    .unwrap();
    let selected = preview
        .selected_files
        .iter()
        .map(|file| file.path.as_str())
        .collect::<Vec<_>>();
    assert_eq!(selected, ["LICENSE", "USAGE_POLICY", "model-Q4_K_M.gguf"]);
    // A local inventory cannot smuggle a nested file in by claiming the role.
    let mut inventory = resolved.inventory.clone();
    for file in &mut inventory.files {
        if file.path == "docs/USAGE_POLICY" {
            file.role = Role::Policy;
            assert!(!crate::plan::admitted(file));
        }
    }
    let preview = crate::plan::build_plan_selecting(
        &policy,
        &inventory,
        u64::MAX,
        &["model-Q4_K_M.gguf".into()],
    )
    .unwrap();
    assert!(
        preview
            .selected_files
            .iter()
            .all(|file| file.path != "docs/USAGE_POLICY")
    );
}

const CODE_TOKENIZER: &[u8] =
    br#"{"auto_map":{"AutoTokenizer":["tokenization_fixture.Tokenizer",null]}}"#;
const COMPAT_TOKENIZER: &[u8] = br#"{"tokenizer_class":"PreTrainedTokenizerFast"}"#;
const COMPAT_JSON: &[u8] = br#"{"version":"1.0","model":{"type":"BPE"}}"#;

/// A release whose root tokenizer imports repository code, beside a code-free
/// tokenizer directory. `compat` lists that directory's files and bytes.
fn code_tokenizer_release(compat: &[(&str, &[u8])]) -> Value {
    let (mut meta, _) = document();
    let siblings = meta["siblings"].as_array_mut().unwrap();
    siblings.remove(2); // The root has no code-free tokenizer.json.
    siblings.extend([
        sibling("tokenizer_config.json", CODE_TOKENIZER),
        sibling("tiktoken.model", b"tiktoken ranks"),
        sibling("tokenization_fixture.py", b"import os\n"),
        sibling("scripts/CONVERT.PY", b"import os\n"),
    ]);
    for (path, bytes) in compat {
        siblings.push(sibling(&format!("tokenizer-compat/{path}"), bytes));
    }
    meta
}

fn complete_compat() -> Vec<(&'static str, &'static [u8])> {
    vec![
        ("tokenizer.json", COMPAT_JSON),
        ("tokenizer_config.json", COMPAT_TOKENIZER),
        ("vocab.json", b"{}"),
        ("merges.txt", b"#version: 0.2\n"),
        ("chat_template.jinja", b"{{ messages }}"),
    ]
}

/// The four fetches of a code tokenizer release with a complete directory.
fn complete_bodies() -> Vec<Vec<u8>> {
    let (_, config) = document();
    vec![
        licenses::MIT.as_bytes().to_vec(),
        config,
        CODE_TOKENIZER.to_vec(),
        COMPAT_TOKENIZER.to_vec(),
        COMPAT_JSON.to_vec(),
    ]
}

#[test]
fn a_complete_code_free_tokenizer_directory_admits_a_code_tokenizer_release() {
    let meta = code_tokenizer_release(&complete_compat());
    let resolved = inspect(&meta, complete_bodies()).unwrap();
    let inventory = &resolved.inventory;
    assert_eq!(inventory.layout, "transformers-safetensors-v1");
    assert_eq!(inventory.license.status, EvidenceStatus::Matched);
    assert_eq!(
        inventory.tokenizer_directory.as_deref(),
        Some("tokenizer-compat")
    );
    let role = |path: &str| {
        let file = inventory.files.iter().find(|f| f.path == path).unwrap();
        (file.role, file.required)
    };
    assert_eq!(
        role("tokenizer-compat/tokenizer.json"),
        (Role::Tokenizer, true)
    );
    assert_eq!(
        role("tokenizer-compat/chat_template.jinja"),
        (Role::Template, true)
    );
    assert_eq!(
        role("tokenization_fixture.py"),
        (Role::RepositoryCode, false)
    );
    assert_eq!(role("scripts/CONVERT.PY"), (Role::RepositoryCode, false));
    let policy = crate::Config::default_for("catalog".into(), "models".into());
    let preview = crate::build_plan(&policy, inventory, u64::MAX).unwrap();
    assert_eq!(
        preview.blockers,
        vec![crate::plan::Blocker::LocalInventoryUntrusted]
    );
    assert_eq!(
        preview.tokenizer_directory.as_deref(),
        Some("tokenizer-compat")
    );
    assert!(
        preview
            .selected_files
            .iter()
            .all(|file| !file.path.to_ascii_lowercase().ends_with(".py"))
    );
    for path in ["tokenization_fixture.py", "scripts/CONVERT.PY"] {
        assert!(preview.excluded_files.contains(&path.to_owned()));
    }
    for (path, _) in complete_compat() {
        let path = format!("tokenizer-compat/{path}");
        assert!(preview.selected_files.iter().any(|file| file.path == path));
    }
    let shown = crate::present::render_plan(&preview, false, 160);
    assert!(shown.contains("tokenizer  tokenizer-compat/"), "{shown}");
    // A local copy never opens, copies, or seals repository code.
    let dir = tempfile::tempdir().unwrap();
    let local = [
        ("LICENSE", licenses::MIT.as_bytes()),
        ("config.json", br#"{"model_type":"fixture"}"#.as_slice()),
        ("model.safetensors", b"weights"),
        ("tokenizer_config.json", CODE_TOKENIZER),
        ("tiktoken.model", b"tiktoken ranks"),
        ("tokenization_fixture.py", b"import os\n"),
    ];
    std::fs::create_dir(dir.path().join("tokenizer-compat")).unwrap();
    for (path, bytes) in local {
        std::fs::write(dir.path().join(path), bytes).unwrap();
    }
    for (path, bytes) in complete_compat() {
        std::fs::write(dir.path().join("tokenizer-compat").join(path), bytes).unwrap();
    }
    let report = crate::verify::verify_selection(
        inventory,
        dir.path(),
        &crate::plan::admitted,
        &mut |_, _, _| {},
    )
    .unwrap();
    assert!(report.ok, "{report:?}");
    assert!(
        report
            .files
            .iter()
            .any(|file| file.path == "tokenization_fixture.py"
                && file.status == "untrusted_code_excluded")
    );
    let chosen = crate::verify::selected_sources(inventory, &report).unwrap();
    assert!(chosen.iter().all(|file| !file.path.ends_with(".py")));
    assert!(
        report
            .excluded
            .contains(&"tokenization_fixture.py".to_owned())
    );
    let shown = crate::present::render_resolution(&resolved, false, 120);
    assert!(shown.contains("tokenizer  tokenizer-compat/"), "{shown}");
    assert!(
        shown.contains("2 repository code files excluded"),
        "{shown}"
    );
}

/// A root whose only tokenizer is a tiktoken file, with no remote-code mapping,
/// is accepted only through a complete code-free directory.
#[test]
fn a_tiktoken_only_root_uses_the_code_free_directory() {
    let (mut meta, config) = document();
    let siblings = meta["siblings"].as_array_mut().unwrap();
    siblings.remove(2);
    siblings.push(sibling("tiktoken.model", b"tiktoken ranks"));
    let bare = meta.clone();
    for (path, bytes) in complete_compat() {
        meta["siblings"]
            .as_array_mut()
            .unwrap()
            .push(sibling(&format!("tokenizer-compat/{path}"), bytes));
    }
    let resolved = inspect(
        &meta,
        vec![
            licenses::MIT.as_bytes().to_vec(),
            config.clone(),
            COMPAT_TOKENIZER.to_vec(),
            COMPAT_JSON.to_vec(),
        ],
    )
    .unwrap();
    assert_eq!(resolved.inventory.layout, "transformers-safetensors-v1");
    assert_eq!(
        resolved.inventory.tokenizer_directory.as_deref(),
        Some("tokenizer-compat")
    );
    let resolved = inspect(&bare, vec![licenses::MIT.as_bytes().to_vec(), config]).unwrap();
    assert_eq!(resolved.inventory.layout, "unsupported");
}

#[test]
fn a_code_tokenizer_without_a_complete_code_free_directory_stays_unsupported() {
    let (_, config) = document();
    let unsupported = |meta: &Value, bodies: Vec<Vec<u8>>| {
        let resolved = inspect(meta, bodies).unwrap();
        assert_eq!(resolved.inventory.layout, "unsupported");
        assert!(resolved.inventory.tokenizer_directory.is_none());
        assert!(
            resolved
                .inventory
                .files
                .iter()
                .all(|file| file.role != Role::RepositoryCode)
        );
    };
    let root_bodies = || {
        vec![
            licenses::MIT.as_bytes().to_vec(),
            config.clone(),
            CODE_TOKENIZER.to_vec(),
        ]
    };
    let without = |name: &str| {
        let mut compat = complete_compat();
        compat.retain(|(path, _)| *path != name);
        compat
    };
    let with = |path: &'static str, bytes: &'static [u8]| {
        let mut compat = complete_compat();
        compat.push((path, bytes));
        compat
    };
    // Structurally incomplete directories are refused before any fetch.
    for compat in [
        Vec::new(),
        without("tokenizer.json"),
        without("tokenizer_config.json"),
        with("tokenization_fixture.py", b"import os\n"),
        with("README.md", b"notes"),
        with("extra/tokenizer.json", COMPAT_JSON),
    ] {
        unsupported(&code_tokenizer_release(&compat), root_bodies());
    }
    // Two spellings of one directory are refused, not merged.
    let mut meta = code_tokenizer_release(&complete_compat());
    meta["siblings"]
        .as_array_mut()
        .unwrap()
        .push(sibling("Tokenizer-Compat/special_tokens_map.json", b"{}"));
    unsupported(&meta, root_bodies());
    // Two distinct candidate directories are ambiguous.
    let mut meta = code_tokenizer_release(&complete_compat());
    for (path, bytes) in complete_compat() {
        meta["siblings"]
            .as_array_mut()
            .unwrap()
            .push(sibling(&format!("tokenizer-alt/{path}"), bytes));
    }
    unsupported(&meta, root_bodies());
    // A directory configuration over 2 MiB is not fetched.
    let mut meta = code_tokenizer_release(&complete_compat());
    for item in meta["siblings"].as_array_mut().unwrap() {
        if item["rfilename"] == "tokenizer-compat/tokenizer_config.json" {
            item["size"] = json!(METADATA_LIMIT + 1);
        }
    }
    unsupported(&meta, root_bodies());
    // A directory configuration that needs code, is not an object, or names a
    // tokenizer class outside the allowlist is refused.
    for compat_config in [
        CODE_TOKENIZER,
        br#"{"trust_remote_code":true}"#,
        br#"{"tokenizer_class":"Qwen4Tokenizer"}"#,
        br#"{"tokenizer_class":7}"#,
        b"[]",
        b"no",
    ] {
        let mut compat = complete_compat();
        compat[1] = ("tokenizer_config.json", compat_config);
        let mut bodies = root_bodies();
        bodies.push(compat_config.to_vec());
        unsupported(&code_tokenizer_release(&compat), bodies);
    }
    // An empty or oversized tokenizer.json is refused without being fetched.
    for size in [0, TOKENIZER_JSON_LIMIT + 1] {
        let mut meta = code_tokenizer_release(&complete_compat());
        for item in meta["siblings"].as_array_mut().unwrap() {
            if item["rfilename"] == "tokenizer-compat/tokenizer.json" {
                item["size"] = json!(size);
            }
        }
        let mut bodies = root_bodies();
        bodies.push(COMPAT_TOKENIZER.to_vec());
        unsupported(&meta, bodies);
    }
    // A tokenizer.json that is not an object with a `model` object is refused.
    for tokenizer in [b"not json".as_slice(), b"[]", b"{}", br#"{"model":1}"#] {
        let mut compat = complete_compat();
        compat[0] = ("tokenizer.json", tokenizer);
        let mut bodies = root_bodies();
        bodies.extend([COMPAT_TOKENIZER.to_vec(), tokenizer.to_vec()]);
        unsupported(&code_tokenizer_release(&compat), bodies);
    }
    // Model code is never covered by a tokenizer directory.
    let model_code = br#"{"model_type":"fixture","auto_map":{}}"#.to_vec();
    let mut meta = code_tokenizer_release(&complete_compat());
    meta["siblings"][1] = sibling("config.json", &model_code);
    unsupported(&meta, vec![licenses::MIT.as_bytes().to_vec(), model_code]);
}

#[test]
fn a_tokenizer_directory_is_ignored_when_the_root_tokenizer_is_code_free() {
    let (mut meta, config) = document();
    for (path, bytes) in complete_compat() {
        meta["siblings"]
            .as_array_mut()
            .unwrap()
            .push(sibling(&format!("tokenizer-compat/{path}"), bytes));
    }
    meta["siblings"]
        .as_array_mut()
        .unwrap()
        .push(sibling("modeling.py", b"code"));
    let resolved = inspect(&meta, vec![licenses::MIT.as_bytes().to_vec(), config]).unwrap();
    assert_eq!(resolved.inventory.layout, "transformers-safetensors-v1");
    assert!(resolved.inventory.tokenizer_directory.is_none());
    let role = |path: &str| {
        resolved
            .inventory
            .files
            .iter()
            .find(|file| file.path == path)
            .unwrap()
            .role
    };
    assert_eq!(role("tokenizer-compat/tokenizer.json"), Role::Other);
    assert_eq!(role("modeling.py"), Role::Other);
}

/// The shape of the published Qwen4 `tokenizer-compat/tokenizer_config.json`:
/// transformers 5 names its generic `tokenizer.json` backend class.
#[test]
fn a_qwen4_style_tokenizers_backend_directory_is_admitted() {
    const QWEN4_COMPAT: &[u8] = br#"{"add_prefix_space":false,"bos_token":null,"eos_token":"<|im_end|>","model_max_length":262144,"pad_token":"<|endoftext|>","tokenizer_class":"TokenizersBackend","unk_token":null}"#;
    let mut compat = complete_compat();
    compat[1] = ("tokenizer_config.json", QWEN4_COMPAT);
    let meta = code_tokenizer_release(&compat);
    let mut bodies = complete_bodies();
    bodies[3] = QWEN4_COMPAT.to_vec();
    let resolved = inspect(&meta, bodies).unwrap();
    assert_eq!(resolved.inventory.layout, "transformers-safetensors-v1");
    assert_eq!(
        resolved.inventory.tokenizer_directory.as_deref(),
        Some("tokenizer-compat")
    );
}

#[test]
fn fallback_tokenizer_body_waits_for_a_complete_shard_set() {
    let index = br#"{"weight_map":{"a":"model-00001-of-00002.safetensors","b":"model-00002-of-00002.safetensors"}}"#;
    for complete in [false, true] {
        let mut meta = code_tokenizer_release(&complete_compat());
        let files = meta["siblings"].as_array_mut().unwrap();
        files.retain(|file| file["rfilename"] != "model.safetensors");
        files.push(sibling("model-00001-of-00002.safetensors", b"a"));
        files.push(sibling("model.safetensors.index.json", index));
        let mut bodies = complete_bodies();
        let tokenizer = bodies.pop().unwrap();
        bodies.push(index.to_vec());
        if complete {
            files.push(sibling("model-00002-of-00002.safetensors", b"b"));
            bodies.push(tokenizer);
        }
        let resolved = inspect(&meta, bodies).unwrap();
        assert_eq!(resolved.inventory.tokenizer_directory.is_some(), complete);
        assert_eq!(
            resolved.inventory.layout == "transformers-safetensors-v1",
            complete
        );
    }
}

#[test]
fn weight_index_and_tokenizer_streaming_checks_cover_valid_and_malformed_shapes() {
    let valid = br#"{"metadata":{"total_size":42},"weight_map":{"a":"m1.safetensors","b":"m2.safetensors"}}"#;
    let shards = super::parse_weight_index_shards(valid).unwrap().unwrap();
    assert_eq!(
        shards.into_iter().collect::<Vec<_>>(),
        vec!["m1.safetensors".to_owned(), "m2.safetensors".to_owned()]
    );

    for non_map in [
        br#"{}"#.as_slice(),
        br#"[]"#,
        br#"{"weight_map":null}"#,
        br#"{"weight_map":[]}"#,
        br#"{"weight_map":{"a":123}}"#,
    ] {
        assert_eq!(super::parse_weight_index_shards(non_map).unwrap(), None);
    }

    for malformed in [br#"{"weight_map":{"a":3"#.as_slice(), br#"{not json"#] {
        assert_eq!(
            super::parse_weight_index_shards(malformed)
                .unwrap_err()
                .code,
            "invalid_layout"
        );
    }

    assert!(super::tokenizer_json_has_model_object(
        br#"{"added_tokens":[1,2],"model":{"type":"BPE"}}"#
    ));
    for bad in [
        br#"{}"#.as_slice(),
        br#"[]"#,
        br#"{"model":[]}"#,
        br#"{"model":"BPE"}"#,
        br#"{"model":{"x":1},"model":{"x":2}}"#,
        br#"{bad"#,
    ] {
        assert!(!super::tokenizer_json_has_model_object(bad));
    }
}

#[test]
fn metadata_captures_hub_identity_and_refuses_sha256_object_format() {
    let server = Server::new(vec![response(
        429,
        "RateLimit: \"api\";r=0;t=5\r\n",
        b"rate limited",
    )]);
    let err = resolve_with(
        &Http::fixture(&server.origin),
        &server.origin,
        "owner/model",
        "main",
    )
    .unwrap_err();
    assert_eq!(err.code, "source_rate_limited");
    assert_eq!(err.retry_after_seconds, Some(5));
    assert_eq!(err.retry_class(), "transient");

    let (mut meta, config) = document();
    meta["hashAlgorithm"] = json!("sha256");
    let sha256_server = Server::new(vec![response(
        200,
        "",
        serde_json::to_string(&meta).unwrap().as_bytes(),
    )]);
    let err = resolve_with(
        &Http::fixture(&sha256_server.origin),
        &sha256_server.origin,
        "owner/model",
        "main",
    )
    .unwrap_err();
    assert_eq!(err.code, "unsupported_object_format");
    let _ = sha256_server.finish();

    let (mut meta, _config) = document();
    meta["_id"] = json!("65f0a1b2c3d4e5f60718293a");
    meta["createdAt"] = json!("2024-03-12T10:20:30.000Z");
    meta["hashAlgorithm"] = json!("sha1");
    let resolved = inspect(&meta, vec![licenses::MIT.as_bytes().to_vec(), config]).unwrap();
    assert_eq!(
        resolved.hub_repo_id.as_deref(),
        Some("65f0a1b2c3d4e5f60718293a")
    );
    assert_eq!(
        resolved.hub_created_at.as_deref(),
        Some("2024-03-12T10:20:30.000Z")
    );
}

#[test]
fn nested_safetensors_are_visible_without_automatic_selection() {
    let (mut meta, config) = document();
    meta["siblings"]
        .as_array_mut()
        .unwrap()
        .push(sibling("experts/model.safetensors", b"extra"));
    let resolved = inspect(&meta, vec![licenses::MIT.as_bytes().to_vec(), config]).unwrap();
    assert!(
        crate::present::render_resolution(&resolved, false, 120)
            .contains("1 unclassified Safetensors")
    );
    let policy = crate::Config::default_for("catalog".into(), "models".into());
    let preview = crate::build_plan(&policy, &resolved.inventory, u64::MAX).unwrap();
    assert!(
        !preview
            .selected_files
            .iter()
            .any(|f| f.path == "experts/model.safetensors")
    );
}
