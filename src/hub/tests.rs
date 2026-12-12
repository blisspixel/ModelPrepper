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
