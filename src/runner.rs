//! Read-only runner hand-off command generator (#151).
//!
//! Resolves one sealed or adopted custody copy from the local catalog without
//! modifying the vault, following symlinks, contacting a network, or executing
//! any runner. Warns explicitly when a target runner copies or moves files.

use crate::{Config, Error, Result, validation::validate_hex, verify};
use serde::Serialize;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum RunnerTarget {
    LlamaCpp,
    Ollama,
    LmStudio,
    Jan,
    Vllm,
}

impl RunnerTarget {
    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "llama-cpp" | "llama.cpp" | "llamacpp" => Ok(Self::LlamaCpp),
            "ollama" => Ok(Self::Ollama),
            "lm-studio" | "lmstudio" => Ok(Self::LmStudio),
            "jan" => Ok(Self::Jan),
            "vllm" => Ok(Self::Vllm),
            other => Err(Error::new(
                "invalid_usage",
                format!(
                    "unsupported runner target {other:?}; expected llama-cpp, ollama, lm-studio, jan, or vllm"
                ),
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::LlamaCpp => "llama-cpp",
            Self::Ollama => "ollama",
            Self::LmStudio => "lm-studio",
            Self::Jan => "jan",
            Self::Vllm => "vllm",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::LlamaCpp => "llama.cpp",
            Self::Ollama => "Ollama",
            Self::LmStudio => "LM Studio",
            Self::Jan => "Jan",
            Self::Vllm => "vLLM",
        }
    }
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct RunnerHandoff {
    pub schema_version: u32,
    pub status: &'static str,
    pub target: &'static str,
    pub plan_id: String,
    pub repo_id: String,
    pub resolved_revision: String,
    pub provenance: String,
    pub bundle_dir: String,
    pub weight_paths: Vec<String>,
    pub commands: Vec<String>,
    pub warnings: Vec<String>,
    pub view_export_command: String,
    pub readiness_hint: String,
    pub offline_task: &'static str,
    pub executed: bool,
    pub network_contact: bool,
    pub vault_mutated: bool,
    pub transfer_authorized: bool,
}

fn reject_control_chars(path: &str) -> Result<()> {
    if path.chars().any(char::is_control) {
        return Err(Error::new(
            "unsafe_path",
            "path contains control characters",
        ));
    }
    Ok(())
}

pub(crate) fn posix_quote(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('\'');
    for ch in value.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

fn pick_weights(bundle_dir: &Path, files: &[String]) -> (Vec<String>, bool, bool) {
    let mut gguf = Vec::new();
    let mut has_safetensors = false;
    for rel in files {
        let lower = rel.to_ascii_lowercase();
        let file_name = rel.rsplit('/').next().unwrap_or(rel).to_ascii_lowercase();
        if lower.ends_with(".gguf") && !file_name.contains("mmproj") {
            gguf.push(verify::local_path(bundle_dir, rel).display().to_string());
        } else if lower.ends_with(".safetensors") {
            has_safetensors = true;
        }
    }
    gguf.sort();
    let has_gguf = !gguf.is_empty();
    (gguf, has_gguf, has_safetensors)
}

/// Build a read-only runner hand-off plan for one preserved custody copy.
pub fn handoff(config: &Config, plan_id: &str, target: RunnerTarget) -> Result<RunnerHandoff> {
    validate_hex(plan_id, 64)?;
    let entry = crate::vault::custody_locator(config, plan_id)?;
    let bundle_dir = entry.bundle_dir;
    let file_paths = entry.file_paths;

    let (gguf_paths, has_gguf, has_safetensors) = pick_weights(&bundle_dir, &file_paths);
    let bundle_str = bundle_dir.display().to_string();
    reject_control_chars(&bundle_str)?;
    for p in &gguf_paths {
        reject_control_chars(p)?;
    }
    let quoted_dir = posix_quote(&bundle_str);
    let first_gguf = gguf_paths
        .first()
        .map(|s| s.as_str())
        .unwrap_or(&bundle_str);
    let quoted_gguf = posix_quote(first_gguf);

    let mut commands = Vec::new();
    let mut warnings = vec![
        "Prepared for runner only; this command did not verify payload bytes, execute a runtime, or prove offline usability.".into(),
    ];
    let weight_paths = if has_gguf {
        gguf_paths.clone()
    } else {
        vec![bundle_str.clone()]
    };

    match target {
        RunnerTarget::LlamaCpp => {
            if !has_gguf {
                warnings.push("No .gguf weight file was found in this bundle; llama.cpp requires a GGUF file (convert outside the vault or select a GGUF copy).".into());
            }
            commands.push(format!("llama-server -m {quoted_gguf} --offline"));
            commands.push(format!("llama-cli -m {quoted_gguf} -ngl 0 -p 'Hello'"));
            warnings.push("llama.cpp reads the model file in place without moving it; prefer exporting a read-only view if you want isolation from custody.".into());
        }
        RunnerTarget::Ollama => {
            let from_target = if has_gguf {
                if gguf_paths.len() > 1 {
                    warnings.push("Multiple GGUF weight shards were found; verify Ollama handles this split-GGUF layout or export a read-only view before importing.".into());
                }
                quoted_gguf.as_str()
            } else {
                quoted_dir.as_str()
            };
            commands.push(format!(
                "MOD=$(mktemp) && printf 'FROM %s\\n' {from_target} > \"$MOD\" && ollama create local-model -f \"$MOD\" && rm -f \"$MOD\""
            ));
            warnings.push("Ollama copies bytes into its own blob store, duplicating disk usage; keep the sealed vault copy intact.".into());
        }
        RunnerTarget::LmStudio => {
            if !has_gguf {
                warnings.push(
                    "No .gguf weight file was found in this bundle; LM Studio imports GGUF models."
                        .into(),
                );
            }
            commands.push(format!("lms import --copy {quoted_gguf}"));
            commands.push(format!("lms import --symbolic-link {quoted_gguf}"));
            warnings.push("LM Studio `lms import` MOVES files by default. Always pass `--copy` or `--symbolic-link`, or point it at a `view-export` folder outside the vault.".into());
        }
        RunnerTarget::Jan => {
            if !has_gguf {
                warnings.push(
                    "No .gguf weight file was found in this bundle; Jan links GGUF files.".into(),
                );
            }
            commands.push(format!(
                "In Jan: Settings > Llama.cpp > Import Model, select {quoted_gguf} (links in place)."
            ));
            warnings.push("Prefer pointing Jan at a `view-export` directory so sealed custody stays separate from runtime tools.".into());
        }
        RunnerTarget::Vllm => {
            if !has_safetensors {
                warnings.push("No .safetensors weight file was found in this bundle; vLLM serves safetensors directories (use a publisher-safetensors-v1 copy).".into());
            }
            commands.push(format!("HF_HUB_OFFLINE=1 vllm serve {quoted_dir}"));
            warnings.push("vLLM reads the model directory in place; prefer `view-export` so runtime caches or edits cannot touch sealed custody.".into());
        }
    }

    Ok(RunnerHandoff {
        schema_version: 1,
        status: "prepared_for_runner",
        target: target.as_str(),
        plan_id: plan_id.to_owned(),
        repo_id: entry.repo_id.clone(),
        resolved_revision: entry.resolved_revision.clone(),
        provenance: entry.provenance.clone(),
        bundle_dir: bundle_str,
        weight_paths,
        commands,
        warnings,
        view_export_command: format!(
            "modelprepper view-export --plan {plan_id} --output <new-dir-outside-vault>"
        ),
        readiness_hint:
            "modelprepper readiness --recipe <recipe.json> --path <restored-dir> --full-hash".into(),
        offline_task: "untested",
        executed: false,
        network_contact: false,
        vault_mutated: false,
        transfer_authorized: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn target_parser_accepts_known_names_and_rejects_unknown() {
        for (raw, expected) in [
            ("llama-cpp", RunnerTarget::LlamaCpp),
            ("llama.cpp", RunnerTarget::LlamaCpp),
            ("ollama", RunnerTarget::Ollama),
            ("lm-studio", RunnerTarget::LmStudio),
            ("jan", RunnerTarget::Jan),
            ("vllm", RunnerTarget::Vllm),
        ] {
            let parsed = RunnerTarget::parse(raw).unwrap();
            assert_eq!(parsed, expected);
            assert!(!parsed.display_name().is_empty());
        }
        assert_eq!(
            RunnerTarget::parse("bogus").unwrap_err().code,
            "invalid_usage"
        );
    }

    #[test]
    fn handoff_generates_readonly_commands_and_warns_for_all_targets() {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let mut config = Config::default_for(root.join("catalog"), root.join("primary"));
        config.storage.min_free_bytes = 1024;
        crate::vault::initialize(&config).unwrap();

        let src_gguf = root.join("src-gguf");
        fs::create_dir_all(&src_gguf).unwrap();
        fs::write(src_gguf.join("model.gguf"), b"gguf-data").unwrap();
        let gguf = crate::vault::import_baseline(
            &config,
            &src_gguf,
            "example/tiny-gguf",
            "0123456789abcdef0123456789abcdef01234567",
            "primary",
        )
        .unwrap();

        let llama = handoff(&config, &gguf.plan_id, RunnerTarget::LlamaCpp).unwrap();
        assert_eq!(llama.status, "prepared_for_runner");
        assert_eq!(llama.offline_task, "untested");
        assert!(
            !llama.executed
                && !llama.network_contact
                && !llama.vault_mutated
                && !llama.transfer_authorized
        );
        assert!(llama.commands.iter().any(|c| c.contains("llama-server")));

        let lm = handoff(&config, &gguf.plan_id, RunnerTarget::LmStudio).unwrap();
        assert!(lm.commands.iter().any(|c| c.contains("--copy")));
        assert!(lm.warnings.iter().any(|w| w.contains("MOVES")));

        let ollama = handoff(&config, &gguf.plan_id, RunnerTarget::Ollama).unwrap();
        assert!(ollama.commands[0].contains("MOD=$(mktemp)"));
        assert!(!ollama.commands[0].contains("/tmp/Modelfile"));
        assert!(ollama.warnings.iter().any(|w| w.contains("blob store")));

        let jan = handoff(&config, &gguf.plan_id, RunnerTarget::Jan).unwrap();
        assert!(jan.commands[0].contains("Jan"));

        let vllm_mismatch = handoff(&config, &gguf.plan_id, RunnerTarget::Vllm).unwrap();
        assert!(
            vllm_mismatch
                .warnings
                .iter()
                .any(|w| w.contains("No .safetensors"))
        );

        let src_st = root.join("src-st");
        fs::create_dir_all(&src_st).unwrap();
        fs::write(src_st.join("model.safetensors"), b"st-data").unwrap();
        let st = crate::vault::import_baseline(
            &config,
            &src_st,
            "example/tiny-st",
            "1123456789abcdef0123456789abcdef01234567",
            "primary",
        )
        .unwrap();
        let vllm = handoff(&config, &st.plan_id, RunnerTarget::Vllm).unwrap();
        assert!(vllm.commands[0].contains("HF_HUB_OFFLINE=1 vllm serve"));
        assert!(
            handoff(&config, &st.plan_id, RunnerTarget::LlamaCpp)
                .unwrap()
                .warnings
                .iter()
                .any(|w| w.contains("No .gguf"))
        );
        assert!(
            handoff(&config, &st.plan_id, RunnerTarget::Ollama)
                .unwrap()
                .commands[0]
                .contains("MOD=$(mktemp) && printf 'FROM %s\\n' '")
        );
        assert!(
            handoff(&config, &st.plan_id, RunnerTarget::LmStudio)
                .unwrap()
                .warnings
                .iter()
                .any(|w| w.contains("No .gguf"))
        );
        assert!(
            handoff(&config, &st.plan_id, RunnerTarget::Jan)
                .unwrap()
                .warnings
                .iter()
                .any(|w| w.contains("No .gguf"))
        );

        let src_multi = root.join("src-multi");
        fs::create_dir_all(src_multi.join("Q4_K_M")).unwrap();
        fs::write(src_multi.join("Q4_K_M/part-00001-of-00002.gguf"), b"g1").unwrap();
        fs::write(src_multi.join("Q4_K_M/part-00002-of-00002.gguf"), b"g2").unwrap();
        fs::write(src_multi.join("mmproj-f16.gguf"), b"mm").unwrap();
        let multi = crate::vault::import_baseline(
            &config,
            &src_multi,
            "example/multi-gguf",
            "2123456789abcdef0123456789abcdef01234567",
            "primary",
        )
        .unwrap();
        let ollama_multi = handoff(&config, &multi.plan_id, RunnerTarget::Ollama).unwrap();
        assert!(ollama_multi.commands[0].contains("MOD=$(mktemp)"));
        let expected_shard = Path::new("Q4_K_M")
            .join("part-00001-of-00002.gguf")
            .display()
            .to_string();
        assert!(ollama_multi.commands[0].contains(&expected_shard));
        assert!(!ollama_multi.commands[0].contains("/*.gguf"));
        assert!(!ollama_multi.commands[0].contains("/tmp/Modelfile"));
        assert!(
            ollama_multi
                .warnings
                .iter()
                .any(|w| w.contains("split-GGUF"))
        );
        assert_eq!(ollama_multi.weight_paths.len(), 2);

        assert_eq!(posix_quote("it's/ok"), "'it'\\''s/ok'");
        assert_eq!(
            reject_control_chars("/tmp/bad\npath").unwrap_err().code,
            "unsafe_path"
        );
        reject_control_chars("/tmp/good-path").unwrap();

        assert_eq!(
            handoff(&config, &"0".repeat(64), RunnerTarget::LlamaCpp)
                .unwrap_err()
                .code,
            "plan_not_found"
        );
    }
}
