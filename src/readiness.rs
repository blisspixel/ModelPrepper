//! Read-only offline readiness for one declared model profile.
//!
//! The recipe is data. This module does not contact a publisher, execute a
//! runtime, install packages, or write the vault. A recorded drill is evidence
//! already stored in the recipe. Reading it is not a new drill.

use crate::{
    Error, Result,
    integrity::hash_exact,
    inventory::Role,
    plan::digest,
    validation::{normalize_repo, unique_paths, validate_file_path, validate_hex},
    verify,
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    path::Path,
};

/// Retained files at or below this size are hashed. Larger files are counted
/// and left unverified. This is not a runtime load.
const HASH_LIMIT: u64 = 2 * 1024 * 1024;

pub(crate) fn is_gguf(path: &str) -> bool {
    path.rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("gguf"))
}

const PROFILE: &str = "publisher-safetensors-text-v1";
const GGUF_PROFILE: &str = "selected-gguf-v1";
const DOMAIN: &str = "modelprepper-readiness-recipe-v1";

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    pub schema_version: u32,
    pub profile: String,
    pub model: RecipeModel,
    pub capabilities: Vec<String>,
    pub runtime: RuntimeDeclaration,
    pub rights: RightsDeclaration,
    #[serde(default)]
    pub recorded_drill: Option<DrillRecord>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RecipeModel {
    pub endpoint: String,
    pub repo_id: String,
    pub resolved_revision: String,
    pub files: Vec<RecipeFile>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RecipeFile {
    pub path: String,
    pub role: Role,
    pub capability: String,
    pub need: Need,
    pub retention: Retention,
    #[serde(default)]
    pub size_bytes: Option<u64>,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub base: Option<BasePin>,
    #[serde(default)]
    pub locator: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct BasePin {
    pub repo_id: String,
    #[serde(default)]
    pub resolved_revision: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RuntimeDeclaration {
    pub name: String,
    pub version: String,
    pub os: String,
    pub arch: String,
    pub artifact: ArtifactDeclaration,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ArtifactDeclaration {
    pub retention: Retention,
    pub locator: String,
    #[serde(default)]
    pub size_bytes: Option<u64>,
    #[serde(default)]
    pub sha256: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RightsDeclaration {
    pub status: RightsStatus,
    pub license_id: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DrillRecord {
    pub schema_version: u32,
    pub recipe_digest: String,
    pub result: DrillResult,
    pub capability: String,
    pub os: String,
    pub arch: String,
    pub runtime_version: String,
    pub network: String,
    pub cache: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observation: Option<DrillObservation>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PriorDrillSignature {
    pub algorithm: String,
    pub key_id: String,
    pub public_key_hex: String,
    pub signature_hex: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secondary_public_key_hex: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secondary_signature_hex: Option<String>,
}

/// Operator evidence from a previous run. The optional log path comes from the operator.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DrillObservation {
    pub observed_at_unix: u64,
    pub runtime_source: String,
    pub runtime_license: String,
    pub task: String,
    pub isolation: Isolation,
    pub outbound_attempts: OutboundAttempts,
    pub evidence_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature_algorithm: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signer_key_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signer_public_key_hex: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature_hex: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secondary_public_key_hex: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secondary_signature_hex: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prior_signatures: Option<Vec<PriorDrillSignature>>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Isolation {
    AirplaneMode,
    FirewallBlock,
    NoInterface,
    Unverified,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OutboundAttempts {
    NoneObserved,
    NotMeasured,
    Observed(Vec<String>),
}

impl DrillObservation {
    fn validate(&self) -> Result<()> {
        let bounded = |text: &str| {
            !text.trim().is_empty() && text.len() <= 256 && !text.chars().any(char::is_control)
        };
        if self.observed_at_unix == 0
            || [&self.runtime_source, &self.runtime_license, &self.task]
                .iter()
                .any(|s| !bounded(s))
        {
            return Err(Error::new(
                "invalid_recipe",
                "a drill observation requires a date, runtime source and license, and task",
            ));
        }
        if let OutboundAttempts::Observed(attempts) = &self.outbound_attempts
            && (attempts.is_empty()
                || attempts.len() > 16
                || attempts.iter().any(|item| !bounded(item)))
        {
            return Err(Error::new(
                "invalid_recipe",
                "record one to sixteen bounded outbound observations",
            ));
        }
        validate_hex(&self.evidence_sha256, 64)?;
        if let Some(h) = &self.runtime_sha256 {
            validate_hex(h, 64)?;
        }
        if let Some(h) = &self.template_sha256 {
            validate_hex(h, 64)?;
        }
        let validate_sig_tuple = |alg_opt: Option<&str>,
                                  key_id_opt: Option<&str>,
                                  pk_hex: &str,
                                  sig_hex: &str,
                                  sec_pk: Option<&str>,
                                  sec_sig: Option<&str>|
         -> Result<()> {
            let alg = match alg_opt {
                Some(raw) => crate::vault::SignatureAlgorithm::parse(raw).map_err(|_| {
                    Error::new("invalid_recipe", "unsupported drill signature algorithm")
                })?,
                None => crate::vault::SignatureAlgorithm::Ed25519,
            };
            if let Some(kid) = key_id_opt {
                validate_hex(kid, 64)?;
            }
            match alg {
                crate::vault::SignatureAlgorithm::Ed25519 => {
                    if sec_pk.is_some() || sec_sig.is_some() {
                        return Err(Error::new(
                            "invalid_recipe",
                            "unexpected secondary signature field for ed25519 drill receipt",
                        ));
                    }
                    validate_hex(pk_hex, 64)?;
                    validate_hex(sig_hex, 128)?;
                }
                crate::vault::SignatureAlgorithm::MlDsa65 => {
                    if sec_pk.is_some() || sec_sig.is_some() {
                        return Err(Error::new(
                            "invalid_recipe",
                            "unexpected secondary signature field for ml-dsa-65 drill receipt",
                        ));
                    }
                    validate_hex(pk_hex, 1952 * 2)?;
                    validate_hex(sig_hex, 3309 * 2)?;
                }
                crate::vault::SignatureAlgorithm::HybridEd25519MlDsa65 => {
                    let (Some(pq_pk), Some(pq_sig)) = (sec_pk, sec_sig) else {
                        return Err(Error::new(
                            "invalid_recipe",
                            "hybrid drill signature requires secondary_public_key_hex and secondary_signature_hex",
                        ));
                    };
                    validate_hex(pk_hex, 64)?;
                    validate_hex(sig_hex, 128)?;
                    validate_hex(pq_pk, 1952 * 2)?;
                    validate_hex(pq_sig, 3309 * 2)?;
                }
            }
            Ok(())
        };
        match (&self.signer_public_key_hex, &self.signature_hex) {
            (Some(pk), Some(sig)) => {
                validate_sig_tuple(
                    self.signature_algorithm.as_deref(),
                    self.signer_key_id.as_deref(),
                    pk,
                    sig,
                    self.secondary_public_key_hex.as_deref(),
                    self.secondary_signature_hex.as_deref(),
                )?;
            }
            (None, None) => {
                if self.signature_algorithm.is_some()
                    || self.signer_key_id.is_some()
                    || self.secondary_public_key_hex.is_some()
                    || self.secondary_signature_hex.is_some()
                {
                    return Err(Error::new(
                        "invalid_recipe",
                        "drill signature metadata requires signer_public_key_hex and signature_hex",
                    ));
                }
            }
            _ => {
                return Err(Error::new(
                    "invalid_recipe",
                    "drill signature requires both signer_public_key_hex and signature_hex",
                ));
            }
        }
        if let Some(priors) = &self.prior_signatures {
            if priors.len() > 16 {
                return Err(Error::new(
                    "invalid_recipe",
                    "prior_signatures exceeds maximum of 16 entries",
                ));
            }
            for prior in priors {
                validate_sig_tuple(
                    Some(&prior.algorithm),
                    Some(&prior.key_id),
                    &prior.public_key_hex,
                    &prior.signature_hex,
                    prior.secondary_public_key_hex.as_deref(),
                    prior.secondary_signature_hex.as_deref(),
                )?;
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Need {
    Required,
    Optional,
    Unknown,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Retention {
    Retained,
    Named,
    Remote,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RightsStatus {
    Matched,
    Unreviewed,
    Unresolved,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DrillResult {
    LoadPassed,
    TaskPassed,
    Failed,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Report {
    pub schema_version: u32,
    pub mode: &'static str,
    pub recipe_digest: String,
    pub profile: String,
    pub repo_id: String,
    pub resolved_revision: String,
    pub transfer_authorized: bool,
    pub network_contact: bool,
    pub executed: bool,
    pub vault_mutated: bool,
    pub integrity: &'static str,
    pub provenance: &'static str,
    pub rights: &'static str,
    pub availability: &'static str,
    pub environment: &'static str,
    pub runtime_name: String,
    pub runtime_version: String,
    pub retained_runtime_path: Option<String>,
    pub runtime_retention: &'static str,
    pub hashed_files: u32,
    pub unverified_files: u32,
    pub verified_bytes: u64,
    pub unverified_bytes: u64,
    pub recorded_drill: Option<DrillRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drill_signature: Option<&'static str>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drill_signature_algorithm: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drill_post_quantum_verified: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drill_historical_signatures: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub evidence_log: Option<EvidenceLog>,
    pub offline_readiness: &'static str,
    pub capabilities: Vec<CapabilityReport>,
    pub diagnostics: Vec<FileDiagnostic>,
    pub next: String,
}

/// Only retained relative paths belong here. A named package or remote
/// locator is never a path that this preflight tried to open.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct FileDiagnostic {
    pub scope: &'static str,
    pub path: String,
    pub capability: Option<String>,
    pub need: Need,
    pub reason: &'static str,
    pub action: &'static str,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct EvidenceLog {
    pub status: &'static str,
    pub sha256: Option<String>,
}

impl EvidenceLog {
    pub fn matched(&self) -> bool {
        self.status == "matched"
    }
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct CapabilityReport {
    pub integrity: &'static str,
    pub id: String,
    pub closure: &'static str,
    pub verified_bytes: u64,
    pub unverified_bytes: u64,
    pub blocked_by: Vec<String>,
    pub excluded: Vec<String>,
}

impl Recipe {
    pub fn parse(input: &str) -> Result<Self> {
        let recipe: Self = serde_json::from_str(input)
            .map_err(|error| Error::new("invalid_recipe", error.to_string()))?;
        recipe.validate()?;
        Ok(recipe)
    }

    fn validate(&self) -> Result<()> {
        if self.schema_version != 1 {
            return Err(Error::new(
                "unsupported_schema",
                "readiness recipe schema_version must be 1",
            ));
        }
        self.check_profile()?;
        if self.model.endpoint != "https://huggingface.co" {
            return Err(Error::new(
                "unsupported_source",
                "only official Hugging Face model recipes are supported",
            ));
        }
        normalize_repo(&self.model.repo_id)?;
        validate_hex(&self.model.resolved_revision, 40)?;
        // Each selected capability incurs a pass over the file inventory.
        let mut seen = std::collections::BTreeSet::new();
        if self.capabilities.is_empty()
            || self.capabilities.len() > 128
            || self.capabilities.iter().any(|id| {
                id.trim().is_empty()
                    || id.len() > 128
                    || id.chars().any(char::is_control)
                    || !seen.insert(id)
            })
        {
            return Err(Error::new(
                "invalid_recipe",
                "use 1 to 128 unique nonblank capabilities of at most 128 bytes without controls",
            ));
        }
        if self.model.files.is_empty() {
            return Err(Error::new("invalid_recipe", "a recipe names its files"));
        }
        unique_paths(self.model.files.iter().map(|file| file.path.as_str()))?;
        for file in &self.model.files {
            validate_file_path(&file.path)?;

            if !self.capabilities.iter().any(|id| id == &file.capability) {
                return Err(Error::new(
                    "invalid_recipe",
                    "every file capability must be selected",
                ));
            }
            check_retention(file.retention, file.size_bytes, file.sha256.as_deref())?;
            if let Some(locator) = &file.locator {
                check_locator(file.retention, locator)?;
            }
            if let Some(base) = &file.base {
                normalize_repo(&base.repo_id)?;
                if let Some(revision) = &base.resolved_revision {
                    validate_hex(revision, 40)?;
                }
            }
        }
        for capability in &self.capabilities {
            if !self
                .model
                .files
                .iter()
                .any(|file| &file.capability == capability && file.need == Need::Required)
            {
                return Err(Error::new(
                    "invalid_recipe",
                    format!("{capability} needs at least one required file"),
                ));
            }
        }
        if self.capabilities.iter().any(|id| id == "text-generation") {
            for role in [Role::Config, Role::Tokenizer, Role::Weight, Role::Template] {
                let declared = self.model.files.iter().any(|file| {
                    file.capability == "text-generation"
                        && file.role == role
                        && file.need == Need::Required
                });
                if !declared {
                    return Err(Error::new(
                        "invalid_recipe",
                        "text-generation requires config, tokenizer, weight, and template files",
                    ));
                }
            }
        }
        validate_platform(&self.runtime.os, &self.runtime.arch)?;
        if self.runtime.name.is_empty() || self.runtime.version.is_empty() {
            return Err(Error::new(
                "invalid_recipe",
                "runtime name and version are required",
            ));
        }
        check_retention(
            self.runtime.artifact.retention,
            self.runtime.artifact.size_bytes,
            self.runtime.artifact.sha256.as_deref(),
        )?;
        check_locator(
            self.runtime.artifact.retention,
            &self.runtime.artifact.locator,
        )?;
        if self.runtime.artifact.retention == Retention::Retained
            && self.model.files.iter().any(|file| {
                file.path
                    .eq_ignore_ascii_case(&self.runtime.artifact.locator)
            })
        {
            return Err(Error::new(
                "invalid_recipe",
                "the runtime artifact path is not a model file",
            ));
        }
        if self.rights.license_id.is_empty() {
            return Err(Error::new("invalid_recipe", "rights need a license id"));
        }
        if let Some(drill) = &self.recorded_drill {
            match (drill.schema_version, &drill.observation) {
                (1, None) => {}
                (2, Some(observation)) => observation.validate()?,
                (1 | 2, _) => {
                    return Err(Error::new(
                        "invalid_recipe",
                        "only a version 2 drill requires observation evidence",
                    ));
                }
                _ => {
                    return Err(Error::new(
                        "unsupported_schema",
                        "recorded drill schema_version must be 1 or 2",
                    ));
                }
            }
            validate_hex(&drill.recipe_digest, 64)?;
            validate_platform(&drill.os, &drill.arch)?;
            if drill.capability.is_empty() {
                return Err(Error::new(
                    "invalid_recipe",
                    "a recorded drill needs its original capability",
                ));
            }
            if drill.runtime_version.is_empty() {
                return Err(Error::new(
                    "invalid_recipe",
                    "a recorded drill needs its original runtime version",
                ));
            }
            if drill.network != "disabled" || drill.cache != "empty" {
                return Err(Error::new(
                    "invalid_recipe",
                    "a recorded drill must say network disabled and cache empty",
                ));
            }
        }
        Ok(())
    }

    fn check_profile(&self) -> Result<()> {
        if self.profile == GGUF_PROFILE {
            let has_gguf =
                self.model.files.iter().any(|f| {
                    f.role == Role::Weight && is_gguf(&f.path) && f.need == Need::Required
                });
            if !has_gguf {
                return Err(Error::new(
                    "invalid_recipe",
                    "selected-gguf-v1 requires at least one required .gguf weight file",
                ));
            }
            return Ok(());
        }
        if self.profile != PROFILE || self.model.files.iter().any(|f| is_gguf(&f.path)) {
            return Err(Error::new(
                "unsupported_profile",
                "readiness supports publisher-safetensors-text-v1 and selected-gguf-v1",
            ));
        }
        Ok(())
    }

    pub fn digest(&self) -> String {
        #[derive(Serialize)]
        struct Body<'a> {
            domain: &'static str,
            schema_version: u32,
            profile: &'a str,
            model: RecipeModel,
            capabilities: Vec<String>,
            runtime: &'a RuntimeDeclaration,
            rights: &'a RightsDeclaration,
        }
        let mut model = self.model.clone();
        model
            .files
            .sort_by(|left, right| left.path.cmp(&right.path));
        let mut capabilities = self.capabilities.clone();
        capabilities.sort();
        let body = Body {
            domain: DOMAIN,
            schema_version: self.schema_version,
            profile: &self.profile,
            model,
            capabilities,
            runtime: &self.runtime,
            rights: &self.rights,
        };
        digest(&serde_json::to_vec(&body).expect("recipe digest body"))
    }
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct DrillSignReport {
    pub schema_version: u32,
    pub status: &'static str,
    pub algorithm: &'static str,
    pub key_id: String,
    pub prior_signature_count: usize,
    pub recipe_digest: String,
    pub output_path: std::path::PathBuf,
    pub public_key_hex: String,
    pub network_contact: bool,
    pub transfer_authorized: bool,
}

impl DrillRecord {
    /// Canonical bytes covered by a legacy v1 Ed25519 drill receipt signature.
    pub fn signature_message(&self) -> Result<Vec<u8>> {
        let mut unsigned = self.clone();
        if let Some(obs) = unsigned.observation.as_mut() {
            obs.signer_public_key_hex = None;
            obs.signature_hex = None;
            obs.signature_algorithm = None;
            obs.signer_key_id = None;
            obs.secondary_public_key_hex = None;
            obs.secondary_signature_hex = None;
        }
        let body = serde_json::to_vec(&unsigned)
            .map_err(|e| Error::new("output_failed", e.to_string()))?;
        let mut msg = Vec::with_capacity(28 + body.len());
        msg.extend_from_slice(b"modelprepper-drill-sig-v1\0");
        msg.extend_from_slice(&body);
        Ok(msg)
    }

    /// Canonical bytes covered by a versioned v2 drill receipt signature.
    /// Keeps `prior_signatures` inside the signed body so stripping history invalidates it.
    pub fn signature_message_v2(
        &self,
        alg: crate::vault::SignatureAlgorithm,
        key_id: &str,
    ) -> Result<Vec<u8>> {
        let mut unsigned = self.clone();
        if let Some(obs) = unsigned.observation.as_mut() {
            obs.signer_public_key_hex = None;
            obs.signature_hex = None;
            obs.signature_algorithm = None;
            obs.signer_key_id = None;
            obs.secondary_public_key_hex = None;
            obs.secondary_signature_hex = None;
        }
        let body = serde_json::to_vec(&unsigned)
            .map_err(|e| Error::new("output_failed", e.to_string()))?;
        let mut msg = Vec::with_capacity(32 + alg.as_str().len() + key_id.len() + body.len());
        msg.extend_from_slice(b"modelprepper-drill-sig-v2\0");
        msg.extend_from_slice(alg.as_str().as_bytes());
        msg.push(0);
        msg.extend_from_slice(key_id.as_bytes());
        msg.push(0);
        msg.extend_from_slice(&body);
        Ok(msg)
    }
}

/// Sign a readiness recipe's version-2 `recorded_drill` with an owner key
/// (`ed25519`, `ml-dsa-65`, or `hybrid-ed25519-ml-dsa-65`). When the observation
/// already carries a valid signature, preserves it in `prior_signatures`.
pub fn sign_drill_recipe(
    recipe_path: &Path,
    key_path: &Path,
    output_path: &Path,
) -> Result<DrillSignReport> {
    if !output_path.is_absolute() {
        return Err(Error::new(
            "unsafe_path",
            "use an absolute path for --output",
        ));
    }
    crate::vault::check_path(recipe_path)?;
    crate::vault::check_path(output_path)?;
    if output_path.exists() {
        return Err(Error::new(
            "output_exists",
            "refusing to overwrite an existing signed recipe file",
        ));
    }
    let raw = crate::cli::read_text(recipe_path)?;
    let mut recipe = Recipe::parse(&raw)?;
    let expected_digest = recipe.digest();
    let owner_key = crate::vault::load_owner_keypair(key_path)?;
    let alg = owner_key.algorithm();
    let key_id = owner_key.key_id().to_owned();
    let public_key_hex = owner_key.primary_public_key_hex().to_owned();
    let secondary_public_key_hex = owner_key.secondary_public_key_hex().map(str::to_owned);
    let Some(drill) = recipe.recorded_drill.as_mut() else {
        return Err(Error::new(
            "missing_drill_record",
            "recipe has no recorded_drill to sign",
        ));
    };
    if drill.recipe_digest != expected_digest {
        return Err(Error::new(
            "invalid_recipe",
            "recorded drill recipe_digest does not match this recipe",
        ));
    }
    let Some(existing_obs) = drill.observation.clone() else {
        return Err(Error::new(
            "missing_evidence_digest",
            "signing requires a version 2 drill observation",
        ));
    };
    let mut priors = existing_obs.prior_signatures.clone().unwrap_or_default();
    if existing_obs.signer_public_key_hex.is_some() != existing_obs.signature_hex.is_some() {
        return Err(Error::new(
            "signature_invalid",
            "existing drill observation is half-signed",
        ));
    }
    if let (Some(prev_pk), Some(prev_sig)) = (
        existing_obs.signer_public_key_hex.as_deref(),
        existing_obs.signature_hex.as_deref(),
    ) {
        let prev_alg = match existing_obs.signature_algorithm.as_deref() {
            Some(raw_alg) => crate::vault::SignatureAlgorithm::parse(raw_alg)?,
            None => crate::vault::SignatureAlgorithm::Ed25519,
        };
        let prev_pk_bytes = crate::vault::decode_hex(prev_pk, prev_alg.primary_pk_bytes())?;
        let prev_sec_pk_bytes = match (prev_alg, existing_obs.secondary_public_key_hex.as_deref()) {
            (crate::vault::SignatureAlgorithm::HybridEd25519MlDsa65, Some(raw_sec)) => {
                if existing_obs.secondary_signature_hex.is_none() {
                    return Err(Error::new(
                        "signature_invalid",
                        "hybrid drill observation is missing secondary_signature_hex",
                    ));
                }
                Some(crate::vault::decode_hex(raw_sec, 1952)?)
            }
            (crate::vault::SignatureAlgorithm::HybridEd25519MlDsa65, None) => {
                return Err(Error::new(
                    "signature_invalid",
                    "hybrid drill observation is missing secondary_public_key_hex",
                ));
            }
            (_, Some(_)) => {
                return Err(Error::new(
                    "signature_invalid",
                    "unexpected secondary_public_key_hex on non-hybrid drill observation",
                ));
            }
            (_, None) => {
                if existing_obs.secondary_signature_hex.is_some() {
                    return Err(Error::new(
                        "signature_invalid",
                        "unexpected secondary_signature_hex on non-hybrid drill observation",
                    ));
                }
                None
            }
        };
        let expected_key_id =
            crate::vault::compute_key_id(prev_alg, &prev_pk_bytes, prev_sec_pk_bytes.as_deref());
        if let Some(recorded_id) = existing_obs.signer_key_id.as_deref()
            && !recorded_id.eq_ignore_ascii_case(&expected_key_id)
        {
            return Err(Error::new(
                "signature_invalid",
                "existing drill observation signer_key_id mismatch",
            ));
        }
        let prev_key_id = expected_key_id;
        let prev_msg =
            if existing_obs.signature_algorithm.is_none() && existing_obs.signer_key_id.is_none() {
                drill.signature_message()?
            } else {
                drill.signature_message_v2(prev_alg, &prev_key_id)?
            };
        crate::vault::verify_owner_signature(
            prev_alg,
            prev_pk,
            existing_obs.secondary_public_key_hex.as_deref(),
            &prev_msg,
            prev_sig,
            existing_obs.secondary_signature_hex.as_deref(),
        )?;
        if priors.len() >= 16 {
            return Err(Error::new(
                "signature_invalid",
                "prior_signatures reached maximum of 16 entries",
            ));
        }
        priors.push(PriorDrillSignature {
            algorithm: prev_alg.as_str().to_owned(),
            key_id: prev_key_id,
            public_key_hex: prev_pk.to_ascii_lowercase(),
            signature_hex: prev_sig.to_ascii_lowercase(),
            secondary_public_key_hex: existing_obs
                .secondary_public_key_hex
                .as_deref()
                .map(str::to_ascii_lowercase),
            secondary_signature_hex: existing_obs
                .secondary_signature_hex
                .as_deref()
                .map(str::to_ascii_lowercase),
        });
    }
    let prior_signature_count = priors.len();
    if let Some(obs) = drill.observation.as_mut() {
        obs.signer_public_key_hex = None;
        obs.signature_hex = None;
        obs.signature_algorithm = None;
        obs.signer_key_id = None;
        obs.secondary_public_key_hex = None;
        obs.secondary_signature_hex = None;
        obs.prior_signatures = (!priors.is_empty()).then_some(priors);
    }
    let use_legacy_v1 =
        alg == crate::vault::SignatureAlgorithm::Ed25519 && prior_signature_count == 0;
    let msg = if use_legacy_v1 {
        drill.signature_message()?
    } else {
        drill.signature_message_v2(alg, &key_id)?
    };
    let (sig_hex, secondary_signature_hex) = owner_key.sign_message(&msg)?;
    if let Some(obs) = drill.observation.as_mut() {
        if !use_legacy_v1 {
            obs.signature_algorithm = Some(alg.as_str().to_owned());
            obs.signer_key_id = Some(key_id.clone());
        }
        obs.signer_public_key_hex = Some(public_key_hex.clone());
        obs.signature_hex = Some(sig_hex);
        obs.secondary_public_key_hex = secondary_public_key_hex;
        obs.secondary_signature_hex = secondary_signature_hex;
    }
    let mut json = serde_json::to_vec_pretty(&recipe)
        .map_err(|e| Error::new("output_failed", e.to_string()))?;
    json.push(b'\n');
    let mut out = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(output_path)
        .map_err(|e| Error::new("output_failed", e.to_string()))?;
    std::io::Write::write_all(&mut out, &json)
        .and_then(|()| out.sync_all())
        .map_err(|e| Error::new("output_failed", e.to_string()))?;
    Ok(DrillSignReport {
        schema_version: 1,
        status: "signed",
        algorithm: alg.as_str(),
        key_id,
        prior_signature_count,
        recipe_digest: recipe.digest(),
        output_path: output_path.to_path_buf(),
        public_key_hex,
        network_contact: false,
        transfer_authorized: false,
    })
}

/// Inspect an explicitly located retained runtime independently of the model volume.
#[cfg(test)]
pub fn preflight(
    recipe: &Recipe,
    path: &Path,
    runtime_root: Option<&Path>,
    full_hash: bool,
    evidence_path: Option<&Path>,
) -> Result<Report> {
    preflight_pinned(recipe, path, runtime_root, full_hash, evidence_path, None)
}

/// Inspect offline readiness, optionally requiring the recorded drill signature
/// to match a pinned 64-hex Ed25519 owner public key or key_id.
#[cfg(test)]
pub fn preflight_pinned(
    recipe: &Recipe,
    path: &Path,
    runtime_root: Option<&Path>,
    full_hash: bool,
    evidence_path: Option<&Path>,
    expected_public_key: Option<&str>,
) -> Result<Report> {
    preflight_with_policy(
        recipe,
        path,
        runtime_root,
        full_hash,
        evidence_path,
        expected_public_key,
        crate::vault::SignaturePolicy::AllowLegacy,
        None,
    )
}

/// Inspect offline readiness under an explicit signature policy and optional trust anchor set.
#[allow(clippy::too_many_arguments)]
pub fn preflight_with_policy(
    recipe: &Recipe,
    path: &Path,
    runtime_root: Option<&Path>,
    full_hash: bool,
    evidence_path: Option<&Path>,
    expected_public_key: Option<&str>,
    signature_policy: crate::vault::SignaturePolicy,
    trust_anchor_path: Option<&Path>,
) -> Result<Report> {
    if let Some(pk) = expected_public_key {
        crate::vault::validate_expected_key_or_id_hex(pk)?;
    }
    let trust_anchor = trust_anchor_path
        .map(crate::vault::load_trust_anchor)
        .transpose()?;
    recipe.check_profile()?;
    if runtime_root.is_some() && recipe.runtime.artifact.retention != Retention::Retained {
        return Err(Error::new(
            "invalid_recipe",
            "--runtime-root requires a retained runtime artifact",
        ));
    }
    let evidence_log = evidence_path
        .map(|path| check_evidence_log(recipe, path))
        .transpose()?;
    let recipe_digest = recipe.digest();
    let available = directory_available(path)?;
    let mut hashed_files = 0_u32;
    let mut unverified_files = 0_u32;
    let mut verified_bytes = 0_u64;
    let mut unverified_bytes = 0_u64;
    let mut findings = Vec::new();
    let mut template_diagnostics = Vec::new();
    let mut observed_template_sha256: Option<String> = None;
    if available {
        for file in &recipe.model.files {
            let mut finding = inspect_retained(
                path,
                file,
                full_hash,
                &mut hashed_files,
                &mut unverified_files,
            )?;
            if finding.satisfied && recipe.profile == GGUF_PROFILE && is_gguf(&file.path) {
                let gguf_path = verify::local_path(path, &file.path);
                match crate::vault::inspect_gguf_file(&gguf_path, file.size_bytes.unwrap_or(0)) {
                    Err(_) => {
                        finding.satisfied = false;
                        finding.damaged = true;
                        finding.reason = "invalid_gguf_layout";
                    }
                    Ok(Some((tpl_sha, tpl_text))) => {
                        if observed_template_sha256.is_none() {
                            observed_template_sha256 = Some(tpl_sha);
                        }
                        if crate::vault::lint_template_text(&file.path, &tpl_text)
                            .iter()
                            .any(|f| f.severity == "high")
                        {
                            template_diagnostics.push(FileDiagnostic {
                                scope: "template",
                                path: file.path.clone(),
                                capability: Some(file.capability.clone()),
                                need: file.need,
                                reason: "template_findings",
                                action: "Review the embedded chat template for unsafe Jinja patterns before running.",
                            });
                        }
                    }
                    Ok(None) => {}
                }
            } else if finding.satisfied
                && recipe.profile != GGUF_PROFILE
                && file.role == Role::Template
                && observed_template_sha256.is_none()
            {
                observed_template_sha256 = file.sha256.as_deref().map(str::to_ascii_lowercase);
            }
            verified_bytes = verified_bytes.saturating_add(finding.verified_bytes);
            unverified_bytes = unverified_bytes.saturating_add(finding.unverified_bytes);
            findings.push(finding);
        }
    }
    let runtime_finding = if recipe.runtime.artifact.retention == Retention::Retained {
        if let Some(root) = runtime_root {
            // Reject linked or non-directory roots. A missing root is reported
            // through the same retained-file lookup as any other missing asset.
            directory_available(root)?;
        }
        let runtime_file = RecipeFile {
            path: recipe.runtime.artifact.locator.clone(),
            role: Role::Other,
            capability: String::new(),
            need: Need::Required,
            retention: Retention::Retained,
            size_bytes: recipe.runtime.artifact.size_bytes,
            sha256: recipe.runtime.artifact.sha256.clone(),
            base: None,
            locator: None,
        };
        let finding = if runtime_root.is_some() || available {
            inspect_retained(
                runtime_root.unwrap_or(path),
                &runtime_file,
                full_hash,
                &mut hashed_files,
                &mut unverified_files,
            )?
        } else {
            Finding {
                satisfied: false,
                missing: true,
                damaged: false,
                unverified: false,
                optional_absent: false,
                verified_bytes: 0,
                unverified_bytes: 0,
                reason: "missing",
            }
        };
        verified_bytes = verified_bytes.saturating_add(finding.verified_bytes);
        unverified_bytes = unverified_bytes.saturating_add(finding.unverified_bytes);
        Some(finding)
    } else {
        None
    };
    let capabilities = recipe
        .capabilities
        .iter()
        .map(|id| capability_report(id, &recipe.model.files, &findings))
        .collect::<Vec<_>>();
    let integrity = file_integrity(available, findings.iter().chain(&runtime_finding));
    let environment = if recipe.runtime.os != "any" && recipe.runtime.os != host_os()
        || recipe.runtime.arch != "any" && recipe.runtime.arch != host_arch()
    {
        "incompatible"
    } else {
        "compatible"
    };
    let runtime_retention = match recipe.runtime.artifact.retention {
        Retention::Retained => match &runtime_finding {
            Some(finding) if finding.satisfied => "retained",
            Some(finding) if finding.unverified => "unverified",
            Some(finding) if finding.damaged => "damaged",
            _ => "missing",
        },
        Retention::Named => "named",
        Retention::Remote => "remote",
    };
    let rights = match recipe.rights.status {
        RightsStatus::Matched => "declared_matched",
        RightsStatus::Unreviewed => "unreviewed",
        RightsStatus::Unresolved => "unresolved",
    };
    let mut offline_readiness = readiness_state(
        recipe,
        &recipe_digest,
        environment,
        runtime_retention,
        rights,
        &capabilities,
    );
    let drill_binding_drift = recipe
        .recorded_drill
        .as_ref()
        .and_then(|d| d.observation.as_ref())
        .is_some_and(|obs| {
            let runtime_drift = obs
                .runtime_sha256
                .as_deref()
                .is_some_and(|exp| recipe.runtime.artifact.sha256.as_deref() != Some(exp));
            let template_drift = obs
                .template_sha256
                .as_deref()
                .is_some_and(|exp| observed_template_sha256.as_deref() != Some(exp));
            runtime_drift || template_drift
        });
    let mut drill_signature_algorithm: Option<String> = None;
    let mut drill_post_quantum_verified: Option<bool> = None;
    let mut drill_historical_signatures: Option<usize> = None;
    let require_sig = expected_public_key.is_some()
        || trust_anchor.is_some()
        || signature_policy != crate::vault::SignaturePolicy::AllowLegacy;
    let drill_signature = recipe.recorded_drill.as_ref().and_then(|d| {
        let obs = d.observation.as_ref();
        let (pk, sig) = match obs.and_then(|o| {
            Some((
                o.signer_public_key_hex.as_deref()?,
                o.signature_hex.as_deref()?,
            ))
        }) {
            Some(pair) => pair,
            None => {
                return require_sig.then_some("missing");
            }
        };
        let obs = obs.expect("observation present when signature present");
        let alg = match obs.signature_algorithm.as_deref() {
            Some(raw) => match crate::vault::SignatureAlgorithm::parse(raw) {
                Ok(a) => a,
                Err(_) => return Some("invalid"),
            },
            None => crate::vault::SignatureAlgorithm::Ed25519,
        };
        drill_signature_algorithm = Some(alg.as_str().to_owned());
        drill_historical_signatures = obs.prior_signatures.as_ref().map(Vec::len);
        let Ok(pk_bytes) = crate::vault::decode_hex(pk, alg.primary_pk_bytes()) else {
            return Some("invalid");
        };
        let sec_pk_bytes = match (alg, obs.secondary_public_key_hex.as_deref()) {
            (crate::vault::SignatureAlgorithm::HybridEd25519MlDsa65, Some(raw_sec)) => {
                match crate::vault::decode_hex(raw_sec, 1952) {
                    Ok(b) => Some(b),
                    Err(_) => return Some("invalid"),
                }
            }
            (crate::vault::SignatureAlgorithm::HybridEd25519MlDsa65, None) => {
                return Some("invalid");
            }
            _ => None,
        };
        let computed_key_id = crate::vault::compute_key_id(alg, &pk_bytes, sec_pk_bytes.as_deref());
        if let Some(recorded_id) = obs.signer_key_id.as_deref()
            && !recorded_id.eq_ignore_ascii_case(&computed_key_id)
        {
            return Some("invalid");
        }
        if let Some(expected) = expected_public_key
            && !pk.eq_ignore_ascii_case(expected)
            && !obs
                .secondary_public_key_hex
                .as_deref()
                .is_some_and(|sec| sec.eq_ignore_ascii_case(expected))
            && !computed_key_id.eq_ignore_ascii_case(expected)
        {
            return Some("key_mismatch");
        }
        let now_unix = crate::vault::watch_unix_now().unwrap_or(obs.observed_at_unix);
        if let Err(err) = crate::vault::evaluate_policy_and_anchor(
            alg,
            &computed_key_id,
            pk,
            obs.secondary_public_key_hex.as_deref(),
            obs.observed_at_unix,
            now_unix,
            signature_policy,
            trust_anchor.as_ref(),
        ) {
            return Some(match err.code {
                "signature_key_revoked" => "key_revoked",
                "signature_key_mismatch" => "key_mismatch",
                _ => "policy_rejected",
            });
        }
        let msg = if obs.signature_algorithm.is_none() && obs.signer_key_id.is_none() {
            d.signature_message()
        } else {
            d.signature_message_v2(alg, &computed_key_id)
        };
        let ok = msg.ok().is_some_and(|m| {
            crate::vault::verify_owner_signature(
                alg,
                pk,
                obs.secondary_public_key_hex.as_deref(),
                &m,
                sig,
                obs.secondary_signature_hex.as_deref(),
            )
            .is_ok()
        });
        if ok {
            drill_post_quantum_verified = Some(alg.is_post_quantum());
            Some("verified")
        } else {
            drill_post_quantum_verified = Some(false);
            Some("invalid")
        }
    });
    let next = if evidence_log.as_ref().is_some_and(|log| !log.matched()) {
        offline_readiness = "stale";
        "locate the original log matching the recorded drill SHA-256".into()
    } else if drill_signature == Some("missing") {
        offline_readiness = "stale";
        "recorded drill is missing an owner signature required by policy or --public-key".into()
    } else if drill_signature == Some("key_mismatch") {
        offline_readiness = "stale";
        "recorded drill signer public key or key_id does not match policy or --public-key".into()
    } else if drill_signature == Some("key_revoked") {
        offline_readiness = "stale";
        "recorded drill signer key is revoked in the trust anchor set".into()
    } else if drill_signature == Some("policy_rejected") {
        offline_readiness = "stale";
        "recorded drill signature algorithm or expiry does not satisfy signature policy".into()
    } else if drill_signature == Some("invalid") {
        offline_readiness = "stale";
        "recorded drill signature did not verify".into()
    } else if drill_binding_drift {
        offline_readiness = "stale";
        "recorded drill runtime or template digest no longer matches the retained files".into()
    } else {
        next_action(
            available,
            environment,
            rights,
            integrity,
            runtime_retention,
            offline_readiness,
            &capabilities,
        )
    };
    let mut diagnostics = file_diagnostics(recipe, &findings, runtime_finding.as_ref());
    diagnostics.extend(template_diagnostics);
    Ok(Report {
        schema_version: 1,
        mode: "offline-preflight",
        recipe_digest,
        profile: recipe.profile.clone(),
        repo_id: recipe.model.repo_id.clone(),
        resolved_revision: recipe.model.resolved_revision.clone(),
        transfer_authorized: false,
        network_contact: false,
        executed: false,
        vault_mutated: false,
        integrity,
        provenance: "declared_only",
        rights,
        availability: if available { "present" } else { "unavailable" },
        environment,
        runtime_retention,
        runtime_name: recipe.runtime.name.clone(),
        runtime_version: recipe.runtime.version.clone(),
        retained_runtime_path: (recipe.runtime.artifact.retention == Retention::Retained)
            .then(|| recipe.runtime.artifact.locator.clone()),
        hashed_files,
        unverified_files,
        verified_bytes,
        unverified_bytes,
        recorded_drill: recipe.recorded_drill.clone(),
        drill_signature,
        drill_signature_algorithm,
        drill_post_quantum_verified,
        drill_historical_signatures,
        evidence_log,
        offline_readiness,
        capabilities,
        diagnostics,
        next,
    })
}

struct Finding {
    satisfied: bool,
    missing: bool,
    damaged: bool,
    unverified: bool,
    optional_absent: bool,
    verified_bytes: u64,
    unverified_bytes: u64,
    reason: &'static str,
}

fn file_diagnostics(
    recipe: &Recipe,
    findings: &[Finding],
    runtime: Option<&Finding>,
) -> Vec<FileDiagnostic> {
    let mut diagnostics = Vec::new();
    let mut add = |path: &str, capability: Option<&str>, need, reason: &'static str| {
        let action = match reason {
            "directory_unavailable" => "Check --path and connect the model disk.",
            "missing" if capability.is_none() => {
                "Check --runtime-root or restore the runtime package."
            }
            "missing" => "Check --path or restore this file from a trusted copy.",
            "unsafe_link" => "Use a regular file under a directory without links.",
            "not_a_file" => "Point the recipe at a regular file.",
            "git_lfs_pointer" => {
                "Replace the Git LFS pointer with the actual file and check its identity."
            }
            "size_mismatch" | "hash_mismatch" => {
                "Check the pinned version and restore a known good copy."
            }
            "invalid_gguf_layout" => "Inspect the GGUF layout and restore a valid file.",
            "unverified" => "Use --full-hash to check these bytes.",
            _ => return,
        };
        diagnostics.push(FileDiagnostic {
            scope: if capability.is_some() {
                "model"
            } else {
                "runtime"
            },
            path: path.to_owned(),
            capability: capability.map(str::to_owned),
            need,
            reason,
            action,
        });
    };
    // Runtime problems affect every capability. Surface them even in a
    // shortened terminal report for a model with many shards.
    if let Some(finding) = runtime {
        add(
            &recipe.runtime.artifact.locator,
            None,
            Need::Required,
            finding.reason,
        );
    }
    for (index, file) in recipe.model.files.iter().enumerate() {
        if file.retention != Retention::Retained {
            continue;
        }
        let reason = match findings.get(index) {
            Some(finding) => finding.reason,
            None if file.need == Need::Required => "directory_unavailable",
            None => continue,
        };
        add(&file.path, Some(&file.capability), file.need, reason);
    }
    diagnostics
}

fn file_integrity<'a>(
    available: bool,
    findings: impl Iterator<Item = &'a Finding>,
) -> &'static str {
    if !available {
        return "unavailable";
    }
    let mut checked = false;
    let mut incomplete = false;
    for finding in findings {
        if finding.damaged {
            return "damaged";
        }
        checked |= finding.satisfied;
        incomplete |= finding.missing || finding.unverified;
    }
    if checked && !incomplete {
        "matched"
    } else {
        "not_checked"
    }
}

fn capability_report(id: &str, files: &[RecipeFile], findings: &[Finding]) -> CapabilityReport {
    let mut blocked_by = Vec::new();
    let mut excluded = Vec::new();
    let mut unknown = false;
    let mut missing = false;
    let mut unverified = false;
    let mut verified_bytes = 0_u64;
    let mut unverified_bytes = 0_u64;
    // Available model files produce one finding each in declaration order.
    let assets = files
        .iter()
        .enumerate()
        .filter(|(_, file)| file.capability == id)
        .map(|(index, file)| (file, findings.get(index)));
    let integrity = file_integrity(
        !findings.is_empty(),
        assets.clone().filter_map(|(_, finding)| finding),
    );
    for (file, finding) in assets {
        if let Some(finding) = finding {
            verified_bytes = verified_bytes.saturating_add(finding.verified_bytes);
            unverified_bytes = unverified_bytes.saturating_add(finding.unverified_bytes);
        }
        if file.need == Need::Unknown {
            unknown = true;
            blocked_by.push(format!("{} unknown", file.path));
            continue;
        }
        if let Some(base) = &file.base
            && base.resolved_revision.is_none()
        {
            unknown = true;
            blocked_by.push(format!("{} unresolved_base", file.path));
        }
        match finding {
            Some(finding) if finding.optional_absent => excluded.push(file.path.clone()),
            Some(finding) if finding.unverified && file.need == Need::Required => {
                unverified = true;
                blocked_by.push(format!("{} unverified", file.path));
            }
            Some(finding) if !finding.satisfied && file.need == Need::Required => {
                missing = true;
                blocked_by.push(format!("{} {}", file.path, finding.reason));
            }
            None if file.need == Need::Optional => excluded.push(file.path.clone()),
            None if file.retention != Retention::Retained => {
                missing = true;
                blocked_by.push(format!(
                    "{} {}",
                    file.path,
                    retention_reason(file.retention)
                ));
            }
            None => {
                missing = true;
                blocked_by.push(format!("{} missing", file.path));
            }
            _ => {}
        }
    }
    let closure = if unknown {
        "unknown"
    } else if missing {
        "missing"
    } else if unverified {
        "present_unverified"
    } else {
        "complete"
    };
    CapabilityReport {
        integrity,
        id: id.to_owned(),
        closure,
        verified_bytes,
        unverified_bytes,
        blocked_by,
        excluded,
    }
}

fn readiness_state(
    recipe: &Recipe,
    digest: &str,
    environment: &str,
    runtime_retention: &str,
    rights: &str,
    capabilities: &[CapabilityReport],
) -> &'static str {
    let Some(drill) = &recipe.recorded_drill else {
        return "untested";
    };
    let applies = drill.recipe_digest == digest
        && drill
            .observation
            .as_ref()
            .is_none_or(|o| o.isolation != Isolation::Unverified)
        && drill.runtime_version == recipe.runtime.version
        && drill.os == host_os()
        && drill.arch == host_arch()
        && drill.network == "disabled"
        && drill.cache == "empty"
        && environment == "compatible"
        && rights == "declared_matched"
        && runtime_retention == "retained"
        && capabilities.iter().any(|capability| {
            capability.id == drill.capability
                && capability.closure == "complete"
                && capability.integrity == "matched"
        });
    if !applies {
        return "stale";
    }
    match drill.result {
        DrillResult::Failed => "failed",
        DrillResult::LoadPassed => "load_passed",
        DrillResult::TaskPassed => "task_passed",
    }
}

fn next_action(
    available: bool,
    environment: &str,
    rights: &str,
    integrity: &str,
    runtime_retention: &str,
    readiness: &str,
    capabilities: &[CapabilityReport],
) -> String {
    if !available {
        return "pass the directory that holds the retained files; a missing directory is not created".into();
    }
    if environment == "incompatible" {
        return "this recipe declares a different operating system or architecture".into();
    }
    if rights != "declared_matched" {
        return "review the license evidence; an unresolved or unreviewed claim is not allowed"
            .into();
    }
    if let Some(capability) = capabilities
        .iter()
        .find(|capability| capability.closure == "unknown")
    {
        return format!(
            "{} closure is unknown: {}",
            capability.id,
            capability.blocked_by.join(", ")
        );
    }
    if let Some(capability) = capabilities
        .iter()
        .find(|capability| capability.closure == "missing")
    {
        return format!(
            "{} is missing: {}",
            capability.id,
            capability.blocked_by.join(", ")
        );
    }
    if integrity == "damaged" {
        return "a retained file does not match the recipe; do not treat it as ready".into();
    }
    if runtime_retention == "missing" {
        return "the retained runtime file is missing; do not treat that locator as a local package"
            .into();
    }
    if runtime_retention == "unverified" {
        return "the retained runtime file is larger than the ordinary hash limit and was not hashed; use --full-hash to read it"
            .into();
    }
    if runtime_retention != "retained" {
        return "the runtime is only named or remote; a lockfile or URL is not a retained package"
            .into();
    }
    if integrity == "not_checked" {
        return "a retained file is larger than the ordinary hash limit and was not hashed; use --full-hash to read it".into();
    }
    match readiness {
        "stale" => "the recorded drill does not apply to this recipe and machine".into(),
        "failed" => "the recorded drill failed; this command did not run the model again".into(),
        "load_passed" | "task_passed" => {
            "the recipe records a drill for this machine; this command did not run the model".into()
        }
        _ => "files match and the runtime was not run; a network-disabled empty-cache drill is still required".into(),
    }
}

fn check_evidence_log(recipe: &Recipe, path: &Path) -> Result<EvidenceLog> {
    let observation = recipe.recorded_drill.as_ref().and_then(|record| record.observation.as_ref())
        .ok_or_else(|| Error::new("missing_evidence_digest", "choose a recipe with a version 2 drill observation before checking its evidence log"))?;
    crate::vault::check_path(path)?;
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => metadata,
        Ok(_) => {
            return Err(Error::new(
                "unsafe_path",
                "the drill log must be a regular file",
            ));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(EvidenceLog {
                status: "missing",
                sha256: None,
            });
        }
        Err(error) => return Err(Error::new("input_read_failed", error.to_string())),
    };
    let input =
        File::open(path).map_err(|error| Error::new("input_read_failed", error.to_string()))?;
    let sha256 = hash_exact(
        input,
        metadata.len(),
        crate::inventory::HashAlgorithm::Sha256,
        |_| {},
    )?
    .sha256;
    let status = if sha256 == observation.evidence_sha256 {
        "matched"
    } else {
        "mismatch"
    };
    Ok(EvidenceLog {
        status,
        sha256: Some(sha256),
    })
}

fn directory_available(path: &Path) -> Result<bool> {
    if let Err(err) = crate::vault::check_path(path) {
        let code = match err.code {
            "unsafe_vault_path" => "unsafe_path",
            "vault_io_failed" => "input_read_failed",
            other => other,
        };
        return Err(Error::new(code, err.message));
    }
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            if link_or_reparse(&metadata) {
                return Err(Error::new(
                    "unsafe_path",
                    "the model directory is a symlink or reparse point and was not followed",
                ));
            }
            if !metadata.is_dir() {
                return Err(Error::new(
                    "unsafe_path",
                    "the model path must be a real directory",
                ));
            }
            Ok(true)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(Error::new(
            "input_read_failed",
            format!("{}: {error}", path.display()),
        )),
    }
}

fn inspect_retained(
    root: &Path,
    file: &RecipeFile,
    full_hash: bool,
    hashed_files: &mut u32,
    unverified_files: &mut u32,
) -> Result<Finding> {
    let mut finding = Finding {
        satisfied: false,
        missing: false,
        damaged: false,
        unverified: false,
        optional_absent: false,
        verified_bytes: 0,
        unverified_bytes: 0,
        reason: "",
    };
    if file.need == Need::Unknown {
        finding.reason = "unknown";
        return Ok(finding);
    }
    if file.retention != Retention::Retained {
        finding.reason = retention_reason(file.retention);
        return Ok(finding);
    }
    let meta = match verify::metadata_nofollow(root, &file.path) {
        Ok(Some(meta)) => meta,
        Ok(None) => {
            if file.need == Need::Optional {
                finding.optional_absent = true;
            } else {
                finding.missing = true;
                finding.reason = "missing";
            }
            return Ok(finding);
        }
        Err(error) if error.code == "unsafe_path" => {
            finding.damaged = true;
            finding.reason = "unsafe_link";
            return Ok(finding);
        }
        Err(error) => return Err(error),
    };
    if !meta.is_file() {
        finding.damaged = true;
        finding.reason = "not_a_file";
        return Ok(finding);
    }
    let declared = file.size_bytes.unwrap_or(0);
    if meta.len() != declared {
        finding.damaged = true;
        finding.reason = "size_mismatch";
        return Ok(finding);
    }
    if !full_hash && declared > HASH_LIMIT {
        finding.unverified = true;
        finding.unverified_bytes = declared;
        *unverified_files += 1;
        finding.reason = "unverified";
        return Ok(finding);
    }
    let hashed = match crate::integrity::hash_retained_payload(
        File::open(verify::local_path(root, &file.path))
            .map_err(|error| Error::new("input_read_failed", format!("{}: {error}", file.path)))?,
        declared,
        &file.path,
    ) {
        Ok(hashed) => hashed,
        Err(error) if error.code == "git_lfs_pointer" => {
            *hashed_files += 1;
            finding.damaged = true;
            finding.reason = "git_lfs_pointer";
            return Ok(finding);
        }
        Err(error) if error.code == "size_mismatch" => {
            finding.damaged = true;
            finding.reason = "size_mismatch";
            return Ok(finding);
        }
        Err(error) => return Err(error),
    };
    *hashed_files += 1;
    if Some(hashed.sha256.as_str()) != file.sha256.as_deref() {
        finding.damaged = true;
        finding.reason = "hash_mismatch";
        return Ok(finding);
    }
    finding.satisfied = true;
    finding.verified_bytes = declared;
    Ok(finding)
}

fn retention_reason(retention: Retention) -> &'static str {
    match retention {
        Retention::Named => "named",
        Retention::Remote => "remote",
        Retention::Retained => "retained",
    }
}

fn check_retention(retention: Retention, size: Option<u64>, sha256: Option<&str>) -> Result<()> {
    if retention != Retention::Retained {
        return Ok(());
    }
    let Some(sha256) = sha256 else {
        return Err(Error::new(
            "invalid_recipe",
            "a retained file declares its sha256",
        ));
    };
    validate_hex(sha256, 64)?;
    if size.is_none() {
        return Err(Error::new(
            "invalid_recipe",
            "a retained file declares its size",
        ));
    }
    Ok(())
}

fn check_locator(retention: Retention, locator: &str) -> Result<()> {
    if locator.is_empty() || locator.len() > 240 || !locator.is_ascii() {
        return Err(Error::new(
            "invalid_recipe",
            "a locator must be short ASCII",
        ));
    }
    match retention {
        Retention::Retained => validate_file_path(locator),
        Retention::Named => {
            if locator.contains("://") || locator.chars().any(char::is_whitespace) {
                Err(Error::new(
                    "invalid_recipe",
                    "a named artifact is a package name, not a URL",
                ))
            } else {
                Ok(())
            }
        }
        Retention::Remote => {
            let url = url::Url::parse(locator).map_err(|_| {
                Error::new(
                    "invalid_recipe",
                    "a remote locator must be https without credentials, a query, or a fragment",
                )
            })?;
            if url.scheme() != "https"
                || !url.username().is_empty()
                || url.password().is_some()
                || url.query().is_some()
                || url.fragment().is_some()
            {
                return Err(Error::new(
                    "invalid_recipe",
                    "a remote locator must be https without credentials, a query, or a fragment",
                ));
            }
            Ok(())
        }
    }
}

fn validate_platform(os: &str, arch: &str) -> Result<()> {
    if !matches!(os, "any" | "windows" | "linux" | "macos")
        || !matches!(arch, "any" | "x86_64" | "aarch64")
    {
        return Err(Error::new(
            "invalid_recipe",
            "os must be any, windows, linux, or macos; arch must be any, x86_64, or aarch64",
        ));
    }
    Ok(())
}

fn host_os() -> &'static str {
    std::env::consts::OS
}

fn host_arch() -> &'static str {
    std::env::consts::ARCH
}

fn link_or_reparse(meta: &fs::Metadata) -> bool {
    let linked = meta.file_type().is_symlink();
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        linked || meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    linked
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn preflight(recipe: &Recipe, path: &Path) -> Result<Report> {
        super::preflight(recipe, path, None, false, None)
    }

    const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

    fn sha(bytes: &[u8]) -> String {
        digest(bytes)
    }

    fn file(
        path: &str,
        role: Role,
        capability: &str,
        need: Need,
        retention: Retention,
        bytes: Option<&[u8]>,
    ) -> RecipeFile {
        RecipeFile {
            path: path.into(),
            role,
            capability: capability.into(),
            need,
            retention,
            size_bytes: bytes.map(|bytes| bytes.len() as u64),
            sha256: bytes.map(sha),
            base: None,
            locator: None,
        }
    }

    fn recipe(files: Vec<RecipeFile>, capabilities: &[&str]) -> Recipe {
        Recipe {
            schema_version: 1,
            profile: PROFILE.into(),
            model: RecipeModel {
                endpoint: "https://huggingface.co".into(),
                repo_id: "example/model".into(),
                resolved_revision: COMMIT.into(),
                files,
            },
            capabilities: capabilities.iter().map(|id| (*id).to_owned()).collect(),
            runtime: RuntimeDeclaration {
                name: "transformers".into(),
                version: "4.55.2".into(),
                os: "any".into(),
                arch: "any".into(),
                artifact: ArtifactDeclaration {
                    retention: Retention::Named,
                    locator: "transformers==4.55.2".into(),
                    size_bytes: None,
                    sha256: None,
                },
            },
            rights: RightsDeclaration {
                status: RightsStatus::Matched,
                license_id: "apache-2.0".into(),
            },
            recorded_drill: None,
        }
    }

    fn text_files() -> Vec<RecipeFile> {
        vec![
            file(
                "config.json",
                Role::Config,
                "text-generation",
                Need::Required,
                Retention::Retained,
                Some(b"{}"),
            ),
            file(
                "tokenizer.json",
                Role::Tokenizer,
                "text-generation",
                Need::Required,
                Retention::Retained,
                Some(b"{\"v\":1}"),
            ),
            file(
                "model.safetensors",
                Role::Weight,
                "text-generation",
                Need::Required,
                Retention::Retained,
                Some(b"weights"),
            ),
            file(
                "chat_template.jinja",
                Role::Template,
                "text-generation",
                Need::Required,
                Retention::Retained,
                Some(b"{{ content }}"),
            ),
        ]
    }

    fn write_files(dir: &Path, files: &[RecipeFile]) {
        fs::create_dir_all(dir).unwrap();
        for file in files {
            if file.retention != Retention::Retained {
                continue;
            }
            let bytes = match file.path.as_str() {
                "config.json" => b"{}".as_slice(),
                "tokenizer.json" => b"{\"v\":1}".as_slice(),
                "model.safetensors" => b"weights".as_slice(),
                "chat_template.jinja" => b"{{ content }}".as_slice(),
                "runtime.bin" => b"runtime".as_slice(),
                _ => b"extra".as_slice(),
            };
            fs::write(dir.join(&file.path), bytes).unwrap();
        }
    }

    #[test]
    fn complete_metadata_stays_untested_and_does_not_create_files() {
        let temp = tempfile::TempDir::new().unwrap();
        let dir = temp.path().join("model");
        let files = text_files();
        write_files(&dir, &files);
        let before = fs::read_dir(&dir).unwrap().count();
        let report = preflight(&recipe(files, &["text-generation"]), &dir).unwrap();
        assert_eq!(report.offline_readiness, "untested");
        assert_eq!(report.integrity, "matched");
        assert_eq!(report.availability, "present");
        assert_eq!(report.runtime_retention, "named");
        assert_eq!(report.rights, "declared_matched");
        assert_eq!(report.provenance, "declared_only");
        assert!(!report.transfer_authorized);
        assert!(!report.network_contact);
        assert!(!report.executed);
        assert!(!report.vault_mutated);
        assert_eq!(report.capabilities[0].closure, "complete");
        assert_eq!(report.hashed_files, 4);
        assert!(report.next.contains("named") || report.next.contains("lockfile"));
        let text = crate::present::render_readiness(&report, false, 80);
        assert!(text.starts_with("untested"));
        assert!(text.contains("matched"));
        assert!(text.contains("named"));
        assert!(text.contains("declared_matched"));
        assert!(text.contains("next:"));
        assert_eq!(fs::read_dir(&dir).unwrap().count(), before);
        assert!(!temp.path().join("catalog").exists());
    }

    #[test]
    fn missing_template_blocks_only_text_generation() {
        let temp = tempfile::TempDir::new().unwrap();
        let dir = temp.path().join("model");
        let mut files = text_files();
        write_files(&dir, &files);
        fs::remove_file(dir.join("chat_template.jinja")).unwrap();
        let report = preflight(&recipe(files.split_off(0), &["text-generation"]), &dir).unwrap();
        assert_eq!(report.capabilities[0].closure, "missing");
        assert!(
            report.capabilities[0]
                .blocked_by
                .iter()
                .any(|item| item.contains("chat_template.jinja"))
        );
        assert_eq!(report.offline_readiness, "untested");
        assert_ne!(report.integrity, "matched");
    }

    #[test]
    fn missing_optional_capability_does_not_block_text_generation() {
        let temp = tempfile::TempDir::new().unwrap();
        let dir = temp.path().join("model");
        let mut files = text_files();
        write_files(&dir, &files);
        files.push(file(
            "transcribe.bin",
            Role::Weight,
            "transcription",
            Need::Required,
            Retention::Retained,
            Some(b"audio"),
        ));
        let report =
            preflight(&recipe(files, &["text-generation", "transcription"]), &dir).unwrap();
        let text = report
            .capabilities
            .iter()
            .find(|item| item.id == "text-generation")
            .unwrap();
        let audio = report
            .capabilities
            .iter()
            .find(|item| item.id == "transcription")
            .unwrap();
        assert_eq!(text.closure, "complete");
        assert_eq!(audio.closure, "missing");
    }

    #[test]
    fn unresolved_base_is_unknown_rather_than_complete() {
        let temp = tempfile::TempDir::new().unwrap();
        let dir = temp.path().join("model");
        let mut files = text_files();
        write_files(&dir, &files);
        let mut adapter = file(
            "adapter.safetensors",
            Role::Weight,
            "text-generation",
            Need::Required,
            Retention::Retained,
            Some(b"adapter"),
        );
        fs::write(dir.join("adapter.safetensors"), b"adapter").unwrap();
        adapter.base = Some(BasePin {
            repo_id: "example/base".into(),
            resolved_revision: None,
        });
        files.push(adapter);
        let report = preflight(&recipe(files, &["text-generation"]), &dir).unwrap();
        assert_eq!(report.capabilities[0].closure, "unknown");
        assert!(
            report.capabilities[0]
                .blocked_by
                .iter()
                .any(|item| item.contains("unresolved_base"))
        );
    }

    #[test]
    fn changed_bytes_are_damaged_and_a_recorded_pass_becomes_stale() {
        let temp = tempfile::TempDir::new().unwrap();
        let dir = temp.path().join("model");
        let files = text_files();
        write_files(&dir, &files);
        fs::write(dir.join("model.safetensors"), b"changed").unwrap();
        let mut recipe = recipe(files, &["text-generation"]);
        recipe.recorded_drill = Some(DrillRecord {
            schema_version: 1,
            recipe_digest: recipe.digest(),
            result: DrillResult::TaskPassed,
            capability: "text-generation".into(),
            os: host_os().into(),
            arch: host_arch().into(),
            runtime_version: recipe.runtime.version.clone(),
            network: "disabled".into(),
            cache: "empty".into(),
            observation: None,
        });
        let report = preflight(&recipe, &dir).unwrap();
        assert_eq!(report.integrity, "damaged");
        assert_eq!(report.offline_readiness, "stale");
    }

    #[test]
    fn incompatible_platform_and_unresolved_rights_stay_distinct() {
        let temp = tempfile::TempDir::new().unwrap();
        let dir = temp.path().join("model");
        let files = text_files();
        write_files(&dir, &files);
        let mut recipe = recipe(files, &["text-generation"]);
        recipe.runtime.os = if host_os() == "windows" {
            "linux"
        } else {
            "windows"
        }
        .into();
        recipe.rights.status = RightsStatus::Unresolved;
        let report = preflight(&recipe, &dir).unwrap();
        assert_eq!(report.environment, "incompatible");
        assert_eq!(report.rights, "unresolved");
        assert_eq!(report.offline_readiness, "untested");
        assert!(report.next.contains("operating system") || report.next.contains("license"));
    }

    #[test]
    fn unavailable_directory_is_reported_and_not_created() {
        let temp = tempfile::TempDir::new().unwrap();
        let missing = temp.path().join("absent");
        let report = preflight(&recipe(text_files(), &["text-generation"]), &missing).unwrap();
        assert_eq!(report.availability, "unavailable");
        assert_eq!(report.integrity, "unavailable");
        assert_eq!(report.capabilities[0].closure, "missing");
        assert!(!missing.exists());
    }

    #[test]
    fn unknown_schema_and_remote_or_named_artifacts_do_not_count_as_complete() {
        let mut broken = recipe(text_files(), &["text-generation"]);
        broken.schema_version = 2;
        let text = serde_json::to_string(&broken).unwrap();
        assert_eq!(Recipe::parse(&text).unwrap_err().code, "unsupported_schema");
        let mut recipe = recipe(text_files(), &["text-generation"]);
        recipe.model.files[3].retention = Retention::Remote;
        recipe.model.files[3].size_bytes = None;
        recipe.model.files[3].sha256 = None;
        recipe.model.files[3].locator = Some("https://example.invalid/template".into());
        let temp = tempfile::TempDir::new().unwrap();
        let dir = temp.path().join("model");
        write_files(&dir, &recipe.model.files);
        let report = preflight(&recipe, &dir).unwrap();
        assert_eq!(report.capabilities[0].closure, "missing");
        assert!(
            report.capabilities[0]
                .blocked_by
                .iter()
                .any(|item| item.contains("remote"))
        );
        assert_eq!(report.runtime_retention, "named");
    }

    #[test]
    fn a_matching_recorded_drill_applies_only_to_retained_bytes() {
        let temp = tempfile::TempDir::new().unwrap();
        let dir = temp.path().join("model");
        let mut files = text_files();
        write_files(&dir, &files);
        fs::write(dir.join("runtime.bin"), b"runtime").unwrap();
        let mut recipe = recipe(files.split_off(0), &["text-generation"]);
        recipe.runtime.artifact = ArtifactDeclaration {
            retention: Retention::Retained,
            locator: "runtime.bin".into(),
            size_bytes: Some(b"runtime".len() as u64),
            sha256: Some(sha(b"runtime")),
        };
        let digest = recipe.digest();
        let untested = preflight(&recipe, &dir).unwrap();
        assert_eq!(untested.offline_readiness, "untested");
        assert!(untested.next.contains("drill"));
        recipe.recorded_drill = Some(DrillRecord {
            schema_version: 1,
            recipe_digest: "ab".repeat(32),
            result: DrillResult::TaskPassed,
            capability: "text-generation".into(),
            os: host_os().into(),
            arch: host_arch().into(),
            runtime_version: recipe.runtime.version.clone(),
            network: "disabled".into(),
            cache: "empty".into(),
            observation: None,
        });
        let stale = preflight(&recipe, &dir).unwrap();
        assert_eq!(stale.offline_readiness, "stale");
        recipe.recorded_drill.as_mut().unwrap().recipe_digest = digest;
        let report = preflight(&recipe, &dir).unwrap();
        assert_eq!(report.runtime_retention, "retained");
        assert_eq!(report.integrity, "matched");
        assert_eq!(report.offline_readiness, "task_passed");
        assert!(report.next.contains("did not run the model"));
    }

    #[test]
    fn a_large_retained_file_is_counted_and_not_hashed() {
        let temp = tempfile::TempDir::new().unwrap();
        let dir = temp.path().join("model");
        let mut files = text_files();
        write_files(&dir, &files);
        let large = HASH_LIMIT + 1;
        files[2].size_bytes = Some(large);
        files[2].sha256 = Some("ab".repeat(32));
        fs::File::create(dir.join("model.safetensors"))
            .unwrap()
            .set_len(large)
            .unwrap();
        let report = preflight(&recipe(files, &["text-generation"]), &dir).unwrap();
        assert_eq!(report.unverified_files, 1);
        assert_eq!(report.hashed_files, 3);
        assert_eq!(report.integrity, "not_checked");
        assert_eq!(report.capabilities[0].closure, "present_unverified");
        assert_eq!(report.offline_readiness, "untested");
    }

    #[test]
    fn full_hash_checks_large_model_and_runtime_before_showing_a_prior_observation() {
        let (_temp, dir, mut recipe) = prepared_runtime();
        let body = vec![b'x'; HASH_LIMIT as usize + 1];
        for path in ["model.safetensors", "runtime.bin"] {
            fs::write(dir.join(path), &body).unwrap();
        }
        let weight = recipe
            .model
            .files
            .iter_mut()
            .find(|f| f.path == "model.safetensors")
            .unwrap();
        weight.size_bytes = Some(body.len() as u64);
        weight.sha256 = Some(sha(&body));
        recipe.runtime.artifact.size_bytes = weight.size_bytes;
        recipe.runtime.artifact.sha256 = weight.sha256.clone();
        let mut drill = matching_drill(&recipe, DrillResult::TaskPassed);
        drill.schema_version = 2;
        drill.observation = Some(DrillObservation {
            observed_at_unix: 1_790_000_000,
            task: "fixture task".into(),
            runtime_source: "retained test package".into(),
            runtime_license: "MIT".into(),
            isolation: Isolation::NoInterface,
            outbound_attempts: OutboundAttempts::NotMeasured,
            evidence_sha256: sha(b"fixture log"),
            runtime_sha256: None,
            template_sha256: None,
            signature_algorithm: None,
            signer_key_id: None,
            signer_public_key_hex: None,
            signature_hex: None,
            secondary_public_key_hex: None,
            secondary_signature_hex: None,
            prior_signatures: None,
        });
        recipe.recorded_drill = Some(drill.clone());
        let recipe = Recipe::parse(&serde_json::to_string(&recipe).unwrap()).unwrap();
        let ordinary = preflight(&recipe, &dir).unwrap();
        assert_eq!(ordinary.unverified_files, 2);
        assert_eq!(ordinary.diagnostics.len(), 2);
        assert_eq!(ordinary.diagnostics[0].path, "runtime.bin");
        assert_eq!(ordinary.diagnostics[1].path, "model.safetensors");
        for diagnostic in &ordinary.diagnostics {
            assert_eq!(diagnostic.reason, "unverified");
            assert!(diagnostic.action.contains("--full-hash"));
        }
        let report = super::preflight(&recipe, &dir, None, true, None).unwrap();
        assert!(report.diagnostics.is_empty());
        assert_eq!(report.offline_readiness, "task_passed");
        assert!(!report.executed && !report.network_contact);
        assert_eq!(report.recorded_drill.as_ref(), Some(&drill));
        assert!(crate::present::render_readiness(&report, false, 80).contains("prior drill"));
        assert!(report.evidence_log.is_none());
        let log = fs::canonicalize(&dir).unwrap().join("observed.log");
        let check = || super::preflight(&recipe, &dir, None, true, Some(&log)).unwrap();
        let missing = check();
        assert_eq!(missing.offline_readiness, "stale");
        assert_eq!(missing.evidence_log.unwrap().status, "missing");
        fs::write(&log, b"fixture log").unwrap();
        let matched = check();
        assert_eq!(matched.offline_readiness, "task_passed");
        assert!(matched.evidence_log.as_ref().unwrap().matched());
        assert!(!matched.executed && !matched.network_contact);
        fs::write(&log, b"changed").unwrap();
        let changed_log = check();
        assert_eq!(changed_log.offline_readiness, "stale");
        assert_eq!(changed_log.integrity, "matched");
        assert_eq!(changed_log.evidence_log.unwrap().status, "mismatch");
        let mut unverified = recipe.clone();
        unverified
            .recorded_drill
            .as_mut()
            .unwrap()
            .observation
            .as_mut()
            .unwrap()
            .isolation = Isolation::Unverified;
        assert_eq!(
            super::preflight(&unverified, &dir, None, true, None)
                .unwrap()
                .offline_readiness,
            "stale"
        );
        let mut changed = body;
        changed[0] ^= 1;
        fs::write(dir.join("model.safetensors"), &changed).unwrap();
        let report = super::preflight(&recipe, &dir, None, true, None).unwrap();
        assert_eq!(report.integrity, "damaged");
        assert_eq!(report.offline_readiness, "stale");
    }

    #[test]
    fn separate_runtime_and_other_capabilities_are_checked_independently() {
        let (temp, model, mut recipe) = prepared_runtime();
        let root = temp.path().join("runtime-kit");
        recipe.capabilities.push("transcription".into());
        recipe.model.files.push(file(
            "audio.bin",
            Role::Weight,
            "transcription",
            Need::Required,
            Retention::Retained,
            Some(b"extra"),
        ));
        recipe.recorded_drill = Some(matching_drill(&recipe, DrillResult::TaskPassed));
        let recipe = Recipe::parse(&serde_json::to_string(&recipe).unwrap()).unwrap();
        let check = |path: &Path| super::preflight(&recipe, path, Some(&root), true, None).unwrap();
        // A valid runtime exists beside the model, but an explicit missing root never falls back.
        let missing_runtime = check(&model);
        assert_eq!(missing_runtime.runtime_retention, "missing");
        assert_eq!(missing_runtime.offline_readiness, "stale");
        assert!(!root.exists());
        fs::create_dir(&root).unwrap();
        fs::rename(model.join("runtime.bin"), root.join("runtime.bin")).unwrap();
        let recorded = check(&model);
        assert_eq!(recorded.recipe_digest, missing_runtime.recipe_digest);
        assert_eq!(recorded.runtime_retention, "retained");
        assert_eq!(recorded.offline_readiness, "task_passed");
        assert_eq!(recorded.capabilities[0].integrity, "matched");
        assert_eq!(recorded.capabilities[1].closure, "missing");
        assert_eq!(recorded.integrity, "not_checked");
        fs::write(model.join("audio.bin"), b"wrong").unwrap();
        let damaged = check(&model);
        assert_eq!(damaged.offline_readiness, "task_passed");
        assert_eq!(damaged.capabilities[1].integrity, "damaged");
        assert_eq!(damaged.integrity, "damaged");
        let unavailable = check(&temp.path().join("absent"));
        assert_eq!(unavailable.runtime_retention, "retained");
        assert_eq!(unavailable.availability, "unavailable");
        assert_eq!(unavailable.offline_readiness, "stale");
        fs::write(root.join("runtime.bin"), b"changed").unwrap();
        assert_eq!(check(&model).offline_readiness, "stale");
        assert!(!damaged.executed && !damaged.network_contact && !damaged.vault_mutated);
    }

    #[test]
    fn drill_observations_are_bounded_and_versioned() {
        let (_temp, _dir, mut recipe) = prepared_runtime();
        let mut drill = matching_drill(&recipe, DrillResult::Failed);
        drill.schema_version = 2;
        recipe.recorded_drill = Some(drill);
        assert_eq!(recipe.validate().unwrap_err().code, "invalid_recipe");
        let mut observation = DrillObservation {
            observed_at_unix: 1,
            runtime_source: "package".into(),
            runtime_license: "unresolved".into(),
            task: "fixture".into(),
            isolation: Isolation::FirewallBlock,
            outbound_attempts: OutboundAttempts::Observed(vec!["blocked package check".into()]),
            evidence_sha256: sha(b"log"),
            runtime_sha256: None,
            template_sha256: None,
            signature_algorithm: None,
            signer_key_id: None,
            signer_public_key_hex: None,
            signature_hex: None,
            secondary_public_key_hex: None,
            secondary_signature_hex: None,
            prior_signatures: None,
        };
        observation.validate().unwrap();
        observation.outbound_attempts = OutboundAttempts::Observed(Vec::new());
        assert!(observation.validate().is_err());
        observation.outbound_attempts = OutboundAttempts::NoneObserved;
        observation.task.clear();
        assert!(observation.validate().is_err());
    }

    #[test]
    fn a_directory_link_is_not_followed() {
        let temp = tempfile::TempDir::new().unwrap();
        let target = temp.path().join("target");
        let link = temp.path().join("link");
        fs::create_dir(&target).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&target, &link).unwrap();
        #[cfg(windows)]
        {
            let status = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&link)
                .arg(&target)
                .status()
                .unwrap();
            assert!(status.success());
        }
        assert_eq!(
            preflight(&recipe(text_files(), &["text-generation"]), &link)
                .unwrap_err()
                .code,
            "unsafe_path"
        );
        assert!(fs::read_dir(&target).unwrap().next().is_none());
    }

    fn reject(edit: impl FnOnce(&mut Recipe), code: &str, fragment: &str) {
        let mut recipe = recipe(text_files(), &["text-generation"]);
        edit(&mut recipe);
        let error = Recipe::parse(&serde_json::to_string(&recipe).unwrap()).unwrap_err();
        assert_eq!(error.code, code, "{}", error.message);
        assert!(
            error.message.contains(fragment),
            "{} missing from {}",
            fragment,
            error.message
        );
    }

    fn as_remote(recipe: &mut Recipe, locator: &str) {
        let file = &mut recipe.model.files[3];
        file.retention = Retention::Remote;
        file.size_bytes = None;
        file.sha256 = None;
        file.locator = Some(locator.into());
    }

    fn retained_runtime(recipe: &mut Recipe) {
        recipe.runtime.artifact = ArtifactDeclaration {
            retention: Retention::Retained,
            locator: "runtime.bin".into(),
            size_bytes: Some(b"runtime".len() as u64),
            sha256: Some(sha(b"runtime")),
        };
    }

    fn other_than(current: &str, left: &str, right: &str) -> String {
        if current == left { right } else { left }.into()
    }

    fn matching_drill(recipe: &Recipe, result: DrillResult) -> DrillRecord {
        DrillRecord {
            schema_version: 1,
            recipe_digest: recipe.digest(),
            result,
            capability: recipe.capabilities[0].clone(),
            os: host_os().into(),
            arch: host_arch().into(),
            runtime_version: recipe.runtime.version.clone(),
            network: "disabled".into(),
            cache: "empty".into(),
            observation: None,
        }
    }

    fn prepared_runtime() -> (tempfile::TempDir, std::path::PathBuf, Recipe) {
        let temp = tempfile::TempDir::new().unwrap();
        let dir = temp.path().join("model");
        let files = text_files();
        write_files(&dir, &files);
        fs::write(dir.join("runtime.bin"), b"runtime").unwrap();
        let mut recipe = recipe(files, &["text-generation"]);
        retained_runtime(&mut recipe);
        (temp, dir, recipe)
    }

    #[test]
    fn git_lfs_pointer_with_matching_digest_cannot_support_a_prior_pass() {
        let pointer = format!(
            "version https://git-lfs.github.com/spec/v1\noid sha256:{}\nsize 1048576\n",
            "b".repeat(64)
        );
        let size = Some(pointer.len() as u64);
        let digest = Some(sha(pointer.as_bytes()));
        for runtime in [true, false] {
            let (_tmp, dir, mut recipe) = prepared_runtime();
            let path = if runtime {
                let artifact = &mut recipe.runtime.artifact;
                artifact.size_bytes = size;
                artifact.sha256 = digest.clone();
                &artifact.locator
            } else {
                let weight = recipe
                    .model
                    .files
                    .iter_mut()
                    .find(|f| f.role == Role::Weight)
                    .unwrap();
                weight.size_bytes = size;
                weight.sha256 = digest.clone();
                &weight.path
            };
            fs::write(dir.join(path), &pointer).unwrap();
            recipe.recorded_drill = Some(matching_drill(&recipe, DrillResult::TaskPassed));
            for full_hash in [false, true] {
                let result = super::preflight(&recipe, &dir, None, full_hash, None).unwrap();
                assert_eq!(result.offline_readiness, "stale");
                assert_eq!(result.diagnostics[0].reason, "git_lfs_pointer");
                assert_eq!(
                    result.diagnostics[0].scope,
                    if runtime { "runtime" } else { "model" }
                );
                assert!(result.verified_bytes < pointer.len() as u64);
                assert!(!result.executed && !result.network_contact && !result.vault_mutated);
                if runtime {
                    assert_eq!(result.runtime_retention, "damaged");
                } else {
                    assert_eq!(result.capabilities[0].closure, "missing");
                }
            }
        }
    }

    #[test]
    fn only_the_tested_representation_and_runtime_show_a_prior_pass() {
        let (_tmp, dir, mut original) = prepared_runtime();
        original.recorded_drill = Some(matching_drill(&original, DrillResult::TaskPassed));
        let report = preflight(&original, &dir).unwrap();
        let passed = crate::present::render_readiness(&report, false, 80);
        assert!(passed.starts_with("task_passed"));
        assert!(passed.contains("prior record only"));
        assert!(!report.executed);
        let mut quant = original.clone();
        quant
            .model
            .files
            .iter_mut()
            .find(|f| f.role == Role::Weight)
            .unwrap()
            .path = "model-Q4.GGuF".into();
        // publisher-safetensors-text-v1 still rejects GGUF weights.
        assert_eq!(
            Recipe::parse(&serde_json::to_string(&quant).unwrap())
                .unwrap_err()
                .code,
            "unsupported_profile"
        );
        assert_eq!(
            preflight(&quant, &dir).unwrap_err().code,
            "unsupported_profile"
        );
        // selected-gguf-v1 accepts GGUF weights explicitly.
        quant.profile = GGUF_PROFILE.into();
        assert!(Recipe::parse(&serde_json::to_string(&quant).unwrap()).is_ok());
        // selected-gguf-v1 rejects a recipe with no required .gguf weight.
        let mut missing_gguf = quant.clone();
        missing_gguf
            .model
            .files
            .iter_mut()
            .find(|f| f.role == Role::Weight)
            .unwrap()
            .path = "model.safetensors".into();
        assert_eq!(
            Recipe::parse(&serde_json::to_string(&missing_gguf).unwrap())
                .unwrap_err()
                .code,
            "invalid_recipe"
        );
        let mut different = original.clone();
        different.runtime.version.push_str(".1");
        assert_eq!(
            preflight(&different, &dir).unwrap().offline_readiness,
            "stale"
        );
        fs::remove_file(dir.join("runtime.bin")).unwrap();
        let missing = preflight(&original, &dir).unwrap();
        assert_eq!(
            missing.retained_runtime_path.as_deref(),
            Some("runtime.bin")
        );
        let text = crate::present::render_readiness(&missing, false, 80);
        assert!(text.contains("runtime.bin") && text.contains("missing"));
        assert!(text.starts_with("stale") && !text.contains("task_passed"));
    }

    #[test]
    fn rejects_excessive_or_unsafe_capabilities_and_case_aliases() {
        let (_temp, _dir, mut value) = prepared_runtime();
        for name in [" ".into(), "bad\nname".into(), "x".repeat(129)] {
            value.capabilities = vec![name];
            assert!(value.validate().unwrap_err().message.contains("128"));
        }
        value.capabilities = (0..129).map(|i| i.to_string()).collect();
        assert!(value.validate().unwrap_err().message.contains("128"));
        value.capabilities = vec!["text-generation".into()];
        value.runtime.artifact.locator = "CONFIG.JSON".into();
        assert!(
            value
                .validate()
                .unwrap_err()
                .message
                .contains("runtime artifact path")
        );
    }

    #[test]
    fn invalid_recipes_name_the_failing_rule() {
        assert_eq!(Recipe::parse("{").unwrap_err().code, "invalid_recipe");
        assert_eq!(
            Recipe::parse(r#"{"schema_version":1,"unexpected":true}"#)
                .unwrap_err()
                .code,
            "invalid_recipe"
        );
        reject(
            |recipe| recipe.profile = "other".into(),
            "unsupported_profile",
            "publisher-safetensors-text-v1",
        );
        reject(
            |recipe| recipe.model.endpoint = "https://example.com".into(),
            "unsupported_source",
            "Hugging Face",
        );
        reject(
            |recipe| recipe.model.repo_id = "nope".into(),
            "invalid_repo",
            "owner/model",
        );
        reject(
            |recipe| recipe.model.resolved_revision = "abc".into(),
            "invalid_hash",
            "40",
        );
        reject(
            |recipe| recipe.capabilities.clear(),
            "invalid_recipe",
            "unique",
        );
        reject(
            |recipe| recipe.capabilities = vec![String::new()],
            "invalid_recipe",
            "unique",
        );
        reject(
            |recipe| recipe.capabilities.push("text-generation".into()),
            "invalid_recipe",
            "unique",
        );
        reject(
            |recipe| recipe.model.files.clear(),
            "invalid_recipe",
            "names its files",
        );
        reject(
            |recipe| recipe.model.files.push(recipe.model.files[0].clone()),
            "path_collision",
            "duplicate",
        );
        reject(
            |recipe| recipe.model.files[0].path = "..".into(),
            "unsafe_path",
            "unsafe",
        );
        reject(
            |recipe| recipe.model.files[0].capability = "other".into(),
            "invalid_recipe",
            "selected",
        );
        reject(
            |recipe| recipe.model.files[0].sha256 = None,
            "invalid_recipe",
            "sha256",
        );
        reject(
            |recipe| recipe.model.files[0].size_bytes = None,
            "invalid_recipe",
            "size",
        );
        reject(
            |recipe| recipe.model.files[0].sha256 = Some("zz".repeat(32)),
            "invalid_hash",
            "64",
        );
        reject(
            |recipe| recipe.model.files[0].locator = Some("..".into()),
            "unsafe_path",
            "unsafe",
        );
        reject(
            |recipe| {
                as_remote(recipe, "https://example.com/template");
                recipe.model.files[3].retention = Retention::Named;
                recipe.model.files[3].locator = Some("https://example.com/template".into());
            },
            "invalid_recipe",
            "package name",
        );
        reject(
            |recipe| {
                as_remote(recipe, "ignored");
                recipe.model.files[3].retention = Retention::Named;
                recipe.model.files[3].locator = Some("bad name".into());
            },
            "invalid_recipe",
            "package name",
        );
        for locator in [
            "not a url",
            "http://example.com/template",
            "https://user@example.com/template",
            "https://:secret@example.com/template",
            "https://example.com/template?x=1",
            "https://example.com/template#frag",
        ] {
            let mut recipe = recipe(text_files(), &["text-generation"]);
            as_remote(&mut recipe, locator);
            let error = Recipe::parse(&serde_json::to_string(&recipe).unwrap()).unwrap_err();
            assert_eq!(error.code, "invalid_recipe", "{locator}: {}", error.message);
            assert!(error.message.contains("https"), "{}", error.message);
            assert!(!error.message.contains("secret"), "{}", error.message);
        }
        reject(
            |recipe| recipe.runtime.artifact.locator.clear(),
            "invalid_recipe",
            "ASCII",
        );
        reject(
            |recipe| recipe.runtime.artifact.locator = "a".repeat(241),
            "invalid_recipe",
            "ASCII",
        );
        reject(
            |recipe| recipe.runtime.artifact.locator = "rä".into(),
            "invalid_recipe",
            "ASCII",
        );
        reject(
            |recipe| {
                recipe.model.files[0].base = Some(BasePin {
                    repo_id: "nope".into(),
                    resolved_revision: None,
                });
            },
            "invalid_repo",
            "owner/model",
        );
        reject(
            |recipe| {
                recipe.model.files[0].base = Some(BasePin {
                    repo_id: "example/base".into(),
                    resolved_revision: Some("abc".into()),
                });
            },
            "invalid_hash",
            "40",
        );
        reject(
            |recipe| {
                recipe.capabilities.push("embeddings".into());
                recipe.model.files.push(file(
                    "vectors.bin",
                    Role::Other,
                    "embeddings",
                    Need::Optional,
                    Retention::Named,
                    None,
                ));
            },
            "invalid_recipe",
            "embeddings",
        );
        reject(
            |recipe| recipe.model.files[3].need = Need::Optional,
            "invalid_recipe",
            "text-generation requires",
        );
        reject(
            |recipe| recipe.runtime.os = "freebsd".into(),
            "invalid_recipe",
            "os must",
        );
        reject(
            |recipe| recipe.runtime.arch = "wasm32".into(),
            "invalid_recipe",
            "arch must",
        );
        reject(
            |recipe| recipe.runtime.name.clear(),
            "invalid_recipe",
            "runtime name",
        );
        reject(
            |recipe| recipe.runtime.version.clear(),
            "invalid_recipe",
            "runtime name",
        );
        reject(
            |recipe| {
                recipe.runtime.artifact = ArtifactDeclaration {
                    retention: Retention::Retained,
                    locator: "config.json".into(),
                    size_bytes: Some(2),
                    sha256: Some(sha(b"{}")),
                };
            },
            "invalid_recipe",
            "not a model file",
        );
        reject(
            |recipe| recipe.rights.license_id.clear(),
            "invalid_recipe",
            "license id",
        );
        reject(
            |recipe| {
                let mut drill = matching_drill(recipe, DrillResult::Failed);
                drill.schema_version = 3;
                recipe.recorded_drill = Some(drill);
            },
            "unsupported_schema",
            "drill",
        );
        reject(
            |recipe| {
                let mut drill = matching_drill(recipe, DrillResult::Failed);
                drill.recipe_digest = "ab".into();
                recipe.recorded_drill = Some(drill);
            },
            "invalid_hash",
            "64",
        );
        reject(
            |recipe| {
                let mut drill = matching_drill(recipe, DrillResult::Failed);
                drill.os = "freebsd".into();
                recipe.recorded_drill = Some(drill);
            },
            "invalid_recipe",
            "os must",
        );
        reject(
            |recipe| {
                let mut drill = matching_drill(recipe, DrillResult::Failed);
                drill.capability.clear();
                recipe.recorded_drill = Some(drill);
            },
            "invalid_recipe",
            "original capability",
        );
        reject(
            |recipe| {
                let mut drill = matching_drill(recipe, DrillResult::Failed);
                drill.runtime_version.clear();
                recipe.recorded_drill = Some(drill);
            },
            "invalid_recipe",
            "runtime version",
        );
        reject(
            |recipe| {
                let mut drill = matching_drill(recipe, DrillResult::Failed);
                drill.network = "open".into();
                recipe.recorded_drill = Some(drill);
            },
            "invalid_recipe",
            "network disabled",
        );
        reject(
            |recipe| {
                let mut drill = matching_drill(recipe, DrillResult::Failed);
                drill.cache = "warm".into();
                recipe.recorded_drill = Some(drill);
            },
            "invalid_recipe",
            "cache empty",
        );
        assert_eq!(retention_reason(Retention::Retained), "retained");
        assert_eq!(retention_reason(Retention::Named), "named");
        assert_eq!(retention_reason(Retention::Remote), "remote");
    }

    #[test]
    fn a_recipe_may_declare_a_base_a_drill_and_a_remote_template() {
        let mut declared = recipe(text_files(), &["text-generation"]);
        declared.model.files[0].base = Some(BasePin {
            repo_id: "example/base".into(),
            resolved_revision: Some(COMMIT.into()),
        });
        declared.model.files[1].base = Some(BasePin {
            repo_id: "example/base".into(),
            resolved_revision: None,
        });
        as_remote(&mut declared, "https://example.com/template");
        retained_runtime(&mut declared);
        declared.recorded_drill = Some(matching_drill(&declared, DrillResult::LoadPassed));
        let parsed = Recipe::parse(&serde_json::to_string(&declared).unwrap()).unwrap();
        assert_eq!(parsed.digest(), declared.digest());

        let embeddings = recipe(
            vec![file(
                "model.safetensors",
                Role::Weight,
                "embeddings",
                Need::Required,
                Retention::Named,
                None,
            )],
            &["embeddings"],
        );
        assert!(Recipe::parse(&serde_json::to_string(&embeddings).unwrap()).is_ok());

        let mut reversed = declared.clone();
        reversed.model.files.reverse();
        reversed.capabilities.reverse();
        reversed.recorded_drill = None;
        let mut forward = declared.clone();
        forward.recorded_drill = None;
        assert_eq!(forward.digest(), reversed.digest());
    }

    #[test]
    fn preflight_distinguishes_each_retained_file_failure() {
        let (_temp, dir, mut declared) = prepared_runtime();
        declared.model.files.push(file(
            "README.md",
            Role::Documentation,
            "text-generation",
            Need::Optional,
            Retention::Retained,
            Some(b"note"),
        ));
        declared.model.files.push(file(
            "notes.md",
            Role::Documentation,
            "text-generation",
            Need::Unknown,
            Retention::Retained,
            Some(b"note"),
        ));
        let unknown = preflight(&declared, &dir).unwrap();
        assert!(unknown.diagnostics.is_empty());
        assert_eq!(unknown.capabilities[0].closure, "unknown");
        assert!(
            unknown.capabilities[0]
                .excluded
                .iter()
                .any(|item| item == "README.md")
        );
        assert!(unknown.next.contains("unknown"));

        let mut damaged = declared.clone();
        damaged.model.files.pop();
        fs::write(dir.join("README.md"), b"NOTE").unwrap();
        let damaged = preflight(&damaged, &dir).unwrap();
        assert_eq!(damaged.diagnostics[0].reason, "hash_mismatch");
        assert_eq!(damaged.diagnostics[0].need, Need::Optional);
        assert_eq!(damaged.capabilities[0].closure, "complete");
        assert_eq!(damaged.integrity, "damaged");
        assert!(damaged.next.contains("does not match"));

        let mut files = text_files();
        for file in &mut files {
            file.retention = Retention::Named;
            file.size_bytes = None;
            file.sha256 = None;
        }
        let named = preflight(&recipe(files, &["text-generation"]), &dir).unwrap();
        assert_eq!(named.hashed_files, 0);
        assert_eq!(named.integrity, "not_checked");
        assert_eq!(named.capabilities[0].closure, "missing");
        assert!(
            named.capabilities[0]
                .blocked_by
                .iter()
                .any(|item| item.contains("named"))
        );

        fs::write(dir.join("config.json"), b"x").unwrap();
        let mut sized = declared.clone();
        sized.model.files.retain(|file| file.need != Need::Unknown);
        let sized = preflight(&sized, &dir).unwrap();
        assert_eq!(sized.diagnostics[0].reason, "size_mismatch");
        assert!(
            sized.capabilities[0]
                .blocked_by
                .iter()
                .any(|item| item.contains("size_mismatch"))
        );

        fs::remove_file(dir.join("tokenizer.json")).unwrap();
        fs::create_dir(dir.join("tokenizer.json")).unwrap();
        let directory = preflight(&retained_copy(), &dir).unwrap();
        assert!(
            directory
                .diagnostics
                .iter()
                .any(|d| d.path == "tokenizer.json" && d.reason == "not_a_file")
        );
        assert!(
            directory.capabilities[0]
                .blocked_by
                .iter()
                .any(|item| item.contains("not_a_file"))
        );

        let temp = tempfile::TempDir::new().unwrap();
        let linked = temp.path().join("model");
        write_files(&linked, &text_files());
        fs::write(linked.join("runtime.bin"), b"runtime").unwrap();
        fs::remove_file(linked.join("config.json")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(linked.join("tokenizer.json"), linked.join("config.json"))
            .unwrap();
        #[cfg(windows)]
        {
            let target = temp.path().join("elsewhere");
            fs::create_dir(&target).unwrap();
            let status = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(linked.join("config.json"))
                .arg(&target)
                .status()
                .unwrap();
            assert!(status.success());
        }
        let unsafe_link = preflight(&retained_copy(), &linked).unwrap();
        assert_eq!(unsafe_link.diagnostics[0].reason, "unsafe_link");
        assert!(
            unsafe_link.capabilities[0]
                .blocked_by
                .iter()
                .any(|item| item.contains("unsafe_link"))
        );
    }

    #[test]
    fn file_diagnostics_omit_remote_locators_and_bound_terminal_output() {
        let (_temp, dir, mut recipe) = prepared_runtime();
        as_remote(&mut recipe, "https://example.org/private-template");
        recipe.runtime.artifact = ArtifactDeclaration {
            retention: Retention::Remote,
            locator: "https://example.org/private-package".into(),
            size_bytes: None,
            sha256: None,
        };
        for index in 0..8 {
            recipe.model.files.push(file(
                &format!("part-{index}.bin"),
                Role::Weight,
                "text-generation",
                Need::Required,
                Retention::Retained,
                Some(b"part"),
            ));
        }
        let recipe = Recipe::parse(&serde_json::to_string(&recipe).unwrap()).unwrap();
        let report = preflight(&recipe, &dir).unwrap();
        assert_eq!(report.diagnostics.len(), 8);
        let json = serde_json::to_string(&report).unwrap();
        let text = crate::present::render_readiness(&report, false, 80);
        assert!(!json.contains("example.org"));
        assert!(!text.contains("example.org"));
        assert!(text.contains("part-0.bin") && text.contains("--path"));
        assert!(text.contains("3 more") && text.contains("--json"));
        assert_eq!(
            text.lines()
                .filter(|line| line.starts_with("  model  "))
                .count(),
            5
        );
        let narrow = crate::present::render_readiness(&report, false, 42);
        assert!(narrow.lines().all(|line| line.chars().count() <= 42));
        let absent = preflight(&recipe, &dir.join("missing")).unwrap();
        assert_eq!(absent.diagnostics.len(), 11);
        assert!(
            absent
                .diagnostics
                .iter()
                .all(|d| d.reason == "directory_unavailable")
        );
    }

    fn retained_copy() -> Recipe {
        let mut recipe = recipe(text_files(), &["text-generation"]);
        retained_runtime(&mut recipe);
        recipe
    }

    #[test]
    fn a_missing_or_unreadable_directory_is_not_created() {
        let temp = tempfile::TempDir::new().unwrap();
        let missing = temp.path().join("absent");
        let mut files = text_files();
        files.push(file(
            "README.md",
            Role::Documentation,
            "text-generation",
            Need::Optional,
            Retention::Retained,
            Some(b"note"),
        ));
        files.push(file(
            "remote.bin",
            Role::Weight,
            "text-generation",
            Need::Required,
            Retention::Remote,
            None,
        ));
        files.last_mut().unwrap().locator = Some("https://example.com/remote.bin".into());
        let report = preflight(&recipe(files, &["text-generation"]), &missing).unwrap();
        assert!(
            report.capabilities[0]
                .excluded
                .iter()
                .any(|item| item == "README.md")
        );
        assert!(
            report.capabilities[0]
                .blocked_by
                .iter()
                .any(|item| item.contains("remote"))
        );
        assert!(!missing.exists());

        let file_path = temp.path().join("file");
        fs::write(&file_path, b"x").unwrap();
        assert_eq!(
            preflight(&recipe(text_files(), &["text-generation"]), &file_path)
                .unwrap_err()
                .code,
            "unsafe_path"
        );
        let nested_path = file_path.join("child");
        let nested = preflight(&recipe(text_files(), &["text-generation"]), &nested_path);
        #[cfg(unix)]
        {
            let error = nested.unwrap_err();
            assert_eq!(error.code, "input_read_failed", "{}", error.message);
        }
        #[cfg(windows)]
        {
            let report = nested.unwrap();
            assert_eq!(report.availability, "unavailable");
            assert!(!nested_path.exists());
        }
    }

    #[test]
    fn runtime_retention_and_platform_choose_the_next_step() {
        let (_temp, dir, recipe) = prepared_runtime();
        fs::remove_file(dir.join("runtime.bin")).unwrap();
        let missing = preflight(&recipe, &dir).unwrap();
        assert_eq!(missing.runtime_retention, "missing");
        assert_eq!(missing.capabilities[0].closure, "complete");
        assert!(missing.next.contains("missing"));

        let mut remote = recipe.clone();
        remote.runtime.artifact = ArtifactDeclaration {
            retention: Retention::Remote,
            locator: "https://example.com/runtime".into(),
            size_bytes: None,
            sha256: None,
        };
        fs::write(dir.join("runtime.bin"), b"runtime").unwrap();
        let remote = preflight(&remote, &dir).unwrap();
        assert_eq!(remote.runtime_retention, "remote");
        assert!(remote.next.contains("remote") || remote.next.contains("lockfile"));

        let mut large = recipe.clone();
        retained_runtime(&mut large);
        let optional = HASH_LIMIT + 1;
        large.model.files.push(file(
            "extra.bin",
            Role::Other,
            "text-generation",
            Need::Optional,
            Retention::Retained,
            Some(b"extra"),
        ));
        large.model.files.last_mut().unwrap().size_bytes = Some(optional);
        fs::File::create(dir.join("extra.bin"))
            .unwrap()
            .set_len(optional)
            .unwrap();
        let large = preflight(&large, &dir).unwrap();
        assert_eq!(large.capabilities[0].closure, "complete");
        assert_eq!(large.integrity, "not_checked");
        assert!(large.next.contains("not hashed"));

        let mut host = recipe.clone();
        host.runtime.os = host_os().into();
        host.runtime.arch = "any".into();
        assert_eq!(preflight(&host, &dir).unwrap().environment, "compatible");
        host.runtime.os = "any".into();
        host.runtime.arch = host_arch().into();
        assert_eq!(preflight(&host, &dir).unwrap().environment, "compatible");
        host.runtime.arch = other_than(host_arch(), "x86_64", "aarch64");
        let incompatible = preflight(&host, &dir).unwrap();
        assert_eq!(incompatible.environment, "incompatible");
        assert!(
            incompatible.next.contains("architecture")
                || incompatible.next.contains("operating system")
        );
    }

    #[test]
    fn a_present_runtime_is_not_reported_missing() {
        let (_temp, dir, mut recipe) = prepared_runtime();
        let large = HASH_LIMIT + 1;
        recipe.runtime.artifact.size_bytes = Some(large);
        recipe.runtime.artifact.sha256 = Some("ab".repeat(32));
        fs::File::create(dir.join("runtime.bin"))
            .unwrap()
            .set_len(large)
            .unwrap();
        let oversized = preflight(&recipe, &dir).unwrap();
        assert_eq!(oversized.runtime_retention, "unverified");
        assert_eq!(oversized.integrity, "not_checked");
        assert_eq!(oversized.unverified_files, 1);
        assert_eq!(oversized.capabilities[0].closure, "complete");
        assert!(oversized.next.contains("not hashed"), "{}", oversized.next);
        assert!(!oversized.next.contains("missing"), "{}", oversized.next);
        recipe.recorded_drill = Some(matching_drill(&recipe, DrillResult::TaskPassed));
        let drilled = preflight(&recipe, &dir).unwrap();
        assert_eq!(drilled.runtime_retention, "unverified");
        assert_eq!(drilled.offline_readiness, "stale");

        let (_temp, dir, recipe) = prepared_runtime();
        fs::write(dir.join("runtime.bin"), b"changed").unwrap();
        let damaged = preflight(&recipe, &dir).unwrap();
        assert_eq!(damaged.runtime_retention, "damaged");
        assert_eq!(damaged.integrity, "damaged");
        assert!(damaged.next.contains("does not match"), "{}", damaged.next);
        assert!(!damaged.next.contains("missing"), "{}", damaged.next);
    }

    #[test]
    fn a_recorded_drill_applies_only_when_every_condition_matches() {
        let (_temp, dir, mut recipe) = prepared_runtime();
        let expect = |recipe: &Recipe, readiness: &str, next: &str| {
            let report = preflight(recipe, &dir).unwrap();
            assert_eq!(report.offline_readiness, readiness, "{}", report.next);
            assert!(report.next.contains(next), "{}", report.next);
            report
        };

        recipe.recorded_drill = Some(matching_drill(&recipe, DrillResult::Failed));
        let failed = expect(&recipe, "failed", "did not run");
        assert!(crate::present::render_readiness(&failed, true, 40).contains("failed"));

        recipe.recorded_drill.as_mut().unwrap().result = DrillResult::LoadPassed;
        let loaded = expect(&recipe, "load_passed", "did not run");
        assert!(crate::present::render_readiness(&loaded, true, 80).contains("load_passed"));
        assert!(crate::present::render_readiness(&loaded, false, 80).contains("load_passed"));

        let mut stale = recipe.clone();
        stale.recorded_drill.as_mut().unwrap().os = other_than(host_os(), "windows", "linux");
        expect(&stale, "stale", "does not apply");
        stale.recorded_drill.as_mut().unwrap().os = host_os().into();
        stale.recorded_drill.as_mut().unwrap().arch = other_than(host_arch(), "x86_64", "aarch64");
        expect(&stale, "stale", "does not apply");
        stale.recorded_drill.as_mut().unwrap().arch = host_arch().into();
        stale.recorded_drill.as_mut().unwrap().network = "enabled".into();
        expect(&stale, "stale", "does not apply");
        stale.recorded_drill.as_mut().unwrap().network = "disabled".into();
        stale.recorded_drill.as_mut().unwrap().cache = "warm".into();
        expect(&stale, "stale", "does not apply");

        let mut rights = recipe.clone();
        rights.rights.status = RightsStatus::Unreviewed;
        rights.recorded_drill = Some(matching_drill(&rights, DrillResult::TaskPassed));
        let rights = expect(&rights, "stale", "license");
        assert_eq!(rights.rights, "unreviewed");

        let mut platform = recipe.clone();
        platform.runtime.os = other_than(host_os(), "windows", "linux");
        platform.recorded_drill = Some(matching_drill(&platform, DrillResult::TaskPassed));
        let platform = expect(&platform, "stale", "operating system");
        assert_eq!(platform.environment, "incompatible");

        let mut named = recipe.clone();
        named.runtime.artifact.retention = Retention::Named;
        named.runtime.artifact.locator = "transformers==4.55.2".into();
        named.runtime.artifact.size_bytes = None;
        named.runtime.artifact.sha256 = None;
        named.recorded_drill = Some(matching_drill(&named, DrillResult::TaskPassed));
        expect(&named, "stale", "named");

        let mut other = recipe.clone();
        other.recorded_drill.as_mut().unwrap().capability = "other".into();
        let historical = Recipe::parse(&serde_json::to_string(&other).unwrap()).unwrap();
        expect(&historical, "stale", "does not apply");
        let mut old_runtime = recipe.clone();
        old_runtime.recorded_drill.as_mut().unwrap().runtime_version = "previous-build".into();
        let historical = Recipe::parse(&serde_json::to_string(&old_runtime).unwrap()).unwrap();
        let stale = expect(&historical, "stale", "does not apply");
        assert_eq!(
            stale.recorded_drill.unwrap().runtime_version,
            "previous-build"
        );
    }

    #[cfg(unix)]
    #[test]
    fn an_unreadable_retained_file_is_an_input_failure() {
        use std::os::unix::fs::PermissionsExt;
        let (_temp, dir, recipe) = prepared_runtime();
        let path = dir.join("config.json");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
        let opened = preflight(&recipe, &dir);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let error = opened.unwrap_err();
        assert_eq!(error.code, "input_read_failed", "{}", error.message);

        let locked = dir.join("locked");
        fs::create_dir(&locked).unwrap();
        fs::write(locked.join("hidden.bin"), b"hidden").unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let mut hidden = recipe.clone();
        hidden.model.files.push(file(
            "locked/hidden.bin",
            Role::Other,
            "text-generation",
            Need::Optional,
            Retention::Retained,
            Some(b"hidden"),
        ));
        let opened = preflight(&hidden, &dir);
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        let error = opened.unwrap_err();
        assert_eq!(error.code, "input_read_failed", "{}", error.message);
    }

    #[test]
    fn report_tracks_verified_and_unverified_bytes_per_capability() {
        let (_temp, dir, mut recipe) = prepared_runtime();
        let big = vec![b'x'; (HASH_LIMIT + 1024) as usize];
        fs::write(dir.join("model.safetensors"), &big).unwrap();
        let weight = recipe
            .model
            .files
            .iter_mut()
            .find(|item| item.path == "model.safetensors")
            .unwrap();
        weight.size_bytes = Some(big.len() as u64);
        weight.sha256 = Some(digest(&big));
        let ordinary = preflight(&recipe, &dir).unwrap();
        assert_eq!(ordinary.unverified_bytes, big.len() as u64);
        assert!(ordinary.verified_bytes > 0);
        assert_eq!(ordinary.capabilities[0].unverified_bytes, big.len() as u64);
        assert!(ordinary.capabilities[0].verified_bytes > 0);
        let full = super::preflight(&recipe, &dir, None, true, None).unwrap();
        assert_eq!(full.unverified_bytes, 0);
        assert_eq!(full.capabilities[0].unverified_bytes, 0);
        assert_eq!(
            full.verified_bytes,
            ordinary.verified_bytes + ordinary.unverified_bytes
        );

        // Passing a missing directory with runtime_root == None stays unavailable/untested with the recipe's retained locator.
        let missing_dir = dir.join("does-not-exist");
        let missing = super::preflight(&recipe, &missing_dir, None, false, None).unwrap();
        assert_eq!(missing.availability, "unavailable");
        assert_eq!(missing.integrity, "unavailable");
        assert_eq!(missing.runtime_retention, "missing");
        assert_eq!(missing.offline_readiness, "untested");
        assert_eq!(
            missing.retained_runtime_path.as_deref(),
            Some(recipe.runtime.artifact.locator.as_str())
        );
    }

    #[test]
    fn gguf_preflight_checks_layout_template_and_digest_bindings() {
        fn build_gguf(template: Option<&str>) -> Vec<u8> {
            let mut data = b"GGUF".to_vec();
            data.extend(3_u32.to_le_bytes());
            data.extend(1_u64.to_le_bytes());
            data.extend(u64::from(template.is_some()).to_le_bytes());
            if let Some(tpl) = template {
                let k = "tokenizer.chat_template";
                data.extend((k.len() as u64).to_le_bytes());
                data.extend(k.as_bytes());
                data.extend(8_u32.to_le_bytes());
                data.extend((tpl.len() as u64).to_le_bytes());
                data.extend(tpl.as_bytes());
            }
            let n = "a";
            data.extend((n.len() as u64).to_le_bytes());
            data.extend(n.as_bytes());
            data.extend(1_u32.to_le_bytes());
            data.extend(1_u64.to_le_bytes());
            data.extend(0_u32.to_le_bytes());
            data.extend(0_u64.to_le_bytes());
            data.resize(data.len().next_multiple_of(32) + 4, 0);
            data
        }

        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let good_gguf = build_gguf(Some("{% for m in messages %}{{ m.content }}{% endfor %}"));
        let tpl_bytes = b"{% for m in messages %}{{ m.content }}{% endfor %}";
        let tpl_sha = sha(tpl_bytes);
        let rt_bytes = b"runtime-binary";
        fs::write(root.join("model.gguf"), &good_gguf).unwrap();
        fs::write(root.join("llama-cli"), rt_bytes).unwrap();

        let make_recipe = |gguf_bytes: &[u8], obs_rt: Option<String>, obs_tpl: Option<String>| {
            let mut r = Recipe {
                schema_version: 1,
                profile: GGUF_PROFILE.into(),
                model: RecipeModel {
                    endpoint: "https://huggingface.co".into(),
                    repo_id: "example/gguf".into(),
                    resolved_revision: "0123456789abcdef0123456789abcdef01234567".into(),
                    files: vec![RecipeFile {
                        path: "model.gguf".into(),
                        role: Role::Weight,
                        capability: "inference".into(),
                        need: Need::Required,
                        retention: Retention::Retained,
                        size_bytes: Some(gguf_bytes.len() as u64),
                        sha256: Some(sha(gguf_bytes)),
                        base: None,
                        locator: None,
                    }],
                },
                capabilities: vec!["inference".into()],
                runtime: RuntimeDeclaration {
                    name: "llama.cpp".into(),
                    version: "b1".into(),
                    os: host_os().into(),
                    arch: host_arch().into(),
                    artifact: ArtifactDeclaration {
                        retention: Retention::Retained,
                        locator: "llama-cli".into(),
                        size_bytes: Some(rt_bytes.len() as u64),
                        sha256: Some(sha(rt_bytes)),
                    },
                },
                rights: RightsDeclaration {
                    status: RightsStatus::Matched,
                    license_id: "MIT".into(),
                },
                recorded_drill: None,
            };
            let digest = r.digest();
            r.recorded_drill = Some(DrillRecord {
                schema_version: 2,
                recipe_digest: digest,
                result: DrillResult::TaskPassed,
                capability: "inference".into(),
                os: host_os().into(),
                arch: host_arch().into(),
                runtime_version: "b1".into(),
                network: "disabled".into(),
                cache: "empty".into(),
                observation: Some(DrillObservation {
                    observed_at_unix: 10,
                    runtime_source: "retained".into(),
                    runtime_license: "MIT".into(),
                    task: "prompt".into(),
                    isolation: Isolation::NoInterface,
                    outbound_attempts: OutboundAttempts::NoneObserved,
                    evidence_sha256: sha(b"log"),
                    runtime_sha256: obs_rt,
                    template_sha256: obs_tpl,
                    signature_algorithm: None,
                    signer_key_id: None,
                    signer_public_key_hex: None,
                    signature_hex: None,
                    secondary_public_key_hex: None,
                    secondary_signature_hex: None,
                    prior_signatures: None,
                }),
            });
            r.validate().unwrap();
            r
        };

        // Exact matching runtime + template digests keep task_passed.
        let matching = make_recipe(&good_gguf, Some(sha(rt_bytes)), Some(tpl_sha.clone()));
        let rep = preflight(&matching, &root).unwrap();
        assert_eq!(rep.integrity, "matched");
        assert_eq!(rep.offline_readiness, "task_passed");
        assert!(rep.diagnostics.is_empty());

        // Mismatched runtime_sha256 marks readiness stale.
        let bad_rt = make_recipe(&good_gguf, Some("f".repeat(64)), Some(tpl_sha.clone()));
        let rt_rep = preflight(&bad_rt, &root).unwrap();
        assert_eq!(rt_rep.offline_readiness, "stale");

        // Mismatched template_sha256 marks readiness stale.
        let bad_tpl = make_recipe(&good_gguf, Some(sha(rt_bytes)), Some("e".repeat(64)));
        let tpl_rep = preflight(&bad_tpl, &root).unwrap();
        assert_eq!(tpl_rep.offline_readiness, "stale");

        // Unsafe Jinja template emits template diagnostic.
        let unsafe_gguf = build_gguf(Some("{{ ''.__class__.__mro__ }}"));
        fs::write(root.join("model.gguf"), &unsafe_gguf).unwrap();
        let unsafe_recipe = make_recipe(&unsafe_gguf, None, None);
        let unsafe_rep = preflight(&unsafe_recipe, &root).unwrap();
        assert!(
            unsafe_rep
                .diagnostics
                .iter()
                .any(|d| d.scope == "template" && d.reason == "template_findings")
        );

        // Invalid GGUF layout marks integrity damaged and readiness stale.
        let corrupt = b"NOTGGUF1234567890";
        fs::write(root.join("model.gguf"), corrupt).unwrap();
        let corrupt_recipe = make_recipe(corrupt, None, None);
        let corrupt_rep = preflight(&corrupt_recipe, &root).unwrap();
        assert_eq!(corrupt_rep.integrity, "damaged");
        assert_eq!(corrupt_rep.offline_readiness, "stale");
        assert!(
            corrupt_rep
                .diagnostics
                .iter()
                .any(|d| d.reason == "invalid_gguf_layout")
        );
    }

    #[test]
    fn signed_drill_receipt_verifies_and_flags_tampering() {
        let (_temp, dir, mut recipe) = prepared_runtime();
        let mut drill = matching_drill(&recipe, DrillResult::TaskPassed);
        drill.schema_version = 2;
        drill.observation = Some(DrillObservation {
            observed_at_unix: 100,
            runtime_source: "retained".into(),
            runtime_license: "MIT".into(),
            task: "prompt".into(),
            isolation: Isolation::NoInterface,
            outbound_attempts: OutboundAttempts::NoneObserved,
            evidence_sha256: sha(b"log"),
            runtime_sha256: None,
            template_sha256: None,
            signature_algorithm: None,
            signer_key_id: None,
            signer_public_key_hex: None,
            signature_hex: None,
            secondary_public_key_hex: None,
            secondary_signature_hex: None,
            prior_signatures: None,
        });
        recipe.recorded_drill = Some(drill);
        let root = fs::canonicalize(&dir).unwrap();
        let key_path = root.join("drill.key");
        let generated = crate::vault::keygen(&key_path).unwrap();
        let recipe_path = root.join("recipe.json");
        let signed_path = root.join("signed.json");
        fs::write(&recipe_path, serde_json::to_vec(&recipe).unwrap()).unwrap();

        let sign_rep = sign_drill_recipe(&recipe_path, &key_path, &signed_path).unwrap();
        assert_eq!(sign_rep.status, "signed");
        assert_eq!(sign_rep.public_key_hex, generated.public_key_hex);
        assert!(crate::present::render_drill_sign(&sign_rep, 80).contains("signed"));

        let signed = Recipe::parse(&fs::read_to_string(&signed_path).unwrap()).unwrap();
        let ok = preflight(&signed, &root).unwrap();
        assert_eq!(ok.drill_signature, Some("verified"));
        assert_eq!(ok.offline_readiness, "task_passed");

        let pinned_ok = preflight_pinned(
            &signed,
            &root,
            None,
            false,
            None,
            Some(&generated.public_key_hex),
        )
        .unwrap();
        assert_eq!(pinned_ok.drill_signature, Some("verified"));
        assert_eq!(pinned_ok.offline_readiness, "task_passed");

        let wrong_pk = "0".repeat(64);
        let pinned_bad =
            preflight_pinned(&signed, &root, None, false, None, Some(&wrong_pk)).unwrap();
        assert_eq!(pinned_bad.drill_signature, Some("key_mismatch"));
        assert_eq!(pinned_bad.offline_readiness, "stale");

        let unsigned_recipe = Recipe::parse(&fs::read_to_string(&recipe_path).unwrap()).unwrap();
        let pinned_missing = preflight_pinned(
            &unsigned_recipe,
            &root,
            None,
            false,
            None,
            Some(&generated.public_key_hex),
        )
        .unwrap();
        assert_eq!(pinned_missing.drill_signature, Some("missing"));
        assert_eq!(pinned_missing.offline_readiness, "stale");

        // Signing refuses a stale recipe_digest mismatch.
        let mut stale_digest = recipe.clone();
        stale_digest.recorded_drill.as_mut().unwrap().recipe_digest = "0".repeat(64);
        let stale_path = root.join("stale-digest.json");
        fs::write(&stale_path, serde_json::to_vec(&stale_digest).unwrap()).unwrap();
        assert_eq!(
            sign_drill_recipe(&stale_path, &key_path, &root.join("out-stale.json"))
                .unwrap_err()
                .code,
            "invalid_recipe"
        );

        // Invalid --public-key hex is rejected upfront.
        assert_eq!(
            preflight_pinned(&signed, &root, None, false, None, Some("not-hex"))
                .unwrap_err()
                .code,
            "invalid_hash"
        );

        // Safetensors Role::Template digest binds observation.template_sha256 cleanly.
        let tpl_file = recipe
            .model
            .files
            .iter()
            .find(|f| f.role == Role::Template)
            .unwrap();
        let tpl_sha = tpl_file.sha256.clone().unwrap();
        let mut tpl_recipe = recipe.clone();
        tpl_recipe.recorded_drill.as_mut().unwrap().observation = Some(DrillObservation {
            observed_at_unix: 100,
            runtime_source: "retained".into(),
            runtime_license: "MIT".into(),
            task: "prompt".into(),
            isolation: Isolation::NoInterface,
            outbound_attempts: OutboundAttempts::NoneObserved,
            evidence_sha256: sha(b"log"),
            runtime_sha256: None,
            template_sha256: Some(tpl_sha),
            signature_algorithm: None,
            signer_key_id: None,
            signer_public_key_hex: None,
            signature_hex: None,
            secondary_public_key_hex: None,
            secondary_signature_hex: None,
            prior_signatures: None,
        });
        assert_eq!(
            preflight(&tpl_recipe, &root).unwrap().offline_readiness,
            "task_passed"
        );
        tpl_recipe
            .recorded_drill
            .as_mut()
            .unwrap()
            .observation
            .as_mut()
            .unwrap()
            .template_sha256 = Some("f".repeat(64));
        assert_eq!(
            preflight(&tpl_recipe, &root).unwrap().offline_readiness,
            "stale"
        );
        #[cfg(unix)]
        {
            let link_parent = root.join("link-parent");
            std::os::unix::fs::symlink(&root, &link_parent).unwrap();
            assert_eq!(
                directory_available(&link_parent.join("sub"))
                    .unwrap_err()
                    .code,
                "unsafe_path"
            );
        }

        let mut tampered = signed.clone();
        tampered
            .recorded_drill
            .as_mut()
            .unwrap()
            .observation
            .as_mut()
            .unwrap()
            .task = "other".into();
        let bad = preflight(&tampered, &root).unwrap();
        assert_eq!(bad.drill_signature, Some("invalid"));
        assert_eq!(bad.offline_readiness, "stale");

        let mut half = signed;
        half.recorded_drill
            .as_mut()
            .unwrap()
            .observation
            .as_mut()
            .unwrap()
            .signature_hex = None;
        assert_eq!(half.validate().unwrap_err().code, "invalid_recipe");
        assert_eq!(
            sign_drill_recipe(&recipe_path, &key_path, &signed_path)
                .unwrap_err()
                .code,
            "output_exists"
        );
        assert_eq!(
            sign_drill_recipe(&recipe_path, &key_path, Path::new("rel.json"))
                .unwrap_err()
                .code,
            "unsafe_path"
        );
        assert_eq!(
            sign_drill_recipe(
                &root.join("missing-recipe.json"),
                &key_path,
                &root.join("o2.json")
            )
            .unwrap_err()
            .code,
            "input_read_failed"
        );
        let mut obs_bad = recipe.clone();
        obs_bad
            .recorded_drill
            .as_mut()
            .unwrap()
            .observation
            .as_mut()
            .unwrap()
            .outbound_attempts = OutboundAttempts::Observed(Vec::new());
        assert_eq!(obs_bad.validate().unwrap_err().code, "invalid_recipe");
        let mut obs_runtime = recipe.clone();
        obs_runtime
            .recorded_drill
            .as_mut()
            .unwrap()
            .observation
            .as_mut()
            .unwrap()
            .runtime_sha256 = Some("bad".into());
        assert_eq!(obs_runtime.validate().unwrap_err().code, "invalid_hash");
        let mut obs_template = recipe.clone();
        obs_template
            .recorded_drill
            .as_mut()
            .unwrap()
            .observation
            .as_mut()
            .unwrap()
            .template_sha256 = Some("bad".into());
        assert_eq!(obs_template.validate().unwrap_err().code, "invalid_hash");
        let mut obs_blank = recipe;
        obs_blank
            .recorded_drill
            .as_mut()
            .unwrap()
            .observation
            .as_mut()
            .unwrap()
            .task = " ".into();
        assert_eq!(obs_blank.validate().unwrap_err().code, "invalid_recipe");
    }

    #[test]
    fn pq_and_hybrid_drill_receipts_renewal_and_trust_anchor_policy() {
        let (_temp, dir, mut recipe) = prepared_runtime();
        let mut drill = matching_drill(&recipe, DrillResult::TaskPassed);
        drill.schema_version = 2;
        drill.observation = Some(DrillObservation {
            observed_at_unix: 100,
            runtime_source: "retained".into(),
            runtime_license: "MIT".into(),
            task: "prompt".into(),
            isolation: Isolation::NoInterface,
            outbound_attempts: OutboundAttempts::NoneObserved,
            evidence_sha256: sha(b"log"),
            runtime_sha256: None,
            template_sha256: None,
            signature_algorithm: None,
            signer_key_id: None,
            signer_public_key_hex: None,
            signature_hex: None,
            secondary_public_key_hex: None,
            secondary_signature_hex: None,
            prior_signatures: None,
        });
        recipe.recorded_drill = Some(drill);
        let root = fs::canonicalize(&dir).unwrap();
        let recipe_path = root.join("recipe.json");
        fs::write(&recipe_path, serde_json::to_vec(&recipe).unwrap()).unwrap();

        let ed_key = root.join("ed.key");
        let pq_key = root.join("pq.key");
        let hyb_key = root.join("hyb.key");
        let ed_gen = crate::vault::keygen(&ed_key).unwrap();
        let pq_gen =
            crate::vault::keygen_with_algorithm(&pq_key, crate::vault::SignatureAlgorithm::MlDsa65)
                .unwrap();
        let hyb_gen = crate::vault::keygen_with_algorithm(
            &hyb_key,
            crate::vault::SignatureAlgorithm::HybridEd25519MlDsa65,
        )
        .unwrap();

        // Sign legacy Ed25519 v1 first, verify rejected under PqRequired.
        let ed_signed_path = root.join("ed-signed.json");
        sign_drill_recipe(&recipe_path, &ed_key, &ed_signed_path).unwrap();
        let ed_signed = Recipe::parse(&fs::read_to_string(&ed_signed_path).unwrap()).unwrap();
        let rej = preflight_with_policy(
            &ed_signed,
            &root,
            None,
            false,
            None,
            None,
            crate::vault::SignaturePolicy::PqRequired,
            None,
        )
        .unwrap();
        assert_eq!(rej.drill_signature, Some("policy_rejected"));
        assert_eq!(rej.offline_readiness, "stale");

        // Renew legacy Ed25519 receipt into hybrid v2 preserving prior_signatures.
        let hyb_signed_path = root.join("hyb-signed.json");
        let hyb_rep = sign_drill_recipe(&ed_signed_path, &hyb_key, &hyb_signed_path).unwrap();
        assert_eq!(hyb_rep.algorithm, "hybrid-ed25519-ml-dsa-65");
        assert_eq!(hyb_rep.prior_signature_count, 1);
        assert!(crate::present::render_drill_sign(&hyb_rep, 80).contains("prior sigs"));

        let hyb_signed = Recipe::parse(&fs::read_to_string(&hyb_signed_path).unwrap()).unwrap();
        let ok = preflight_with_policy(
            &hyb_signed,
            &root,
            None,
            false,
            None,
            Some(&hyb_gen.key_id),
            crate::vault::SignaturePolicy::HybridRequired,
            None,
        )
        .unwrap();
        assert_eq!(ok.drill_signature, Some("verified"));
        assert_eq!(ok.drill_post_quantum_verified, Some(true));
        assert_eq!(ok.drill_historical_signatures, Some(1));
        assert_eq!(ok.offline_readiness, "task_passed");
        assert!(crate::present::render_readiness(&ok, false, 120).contains("post-quantum"));

        // Stripping prior_signatures invalidates the v2 signature.
        let mut stripped_prior = hyb_signed.clone();
        stripped_prior
            .recorded_drill
            .as_mut()
            .unwrap()
            .observation
            .as_mut()
            .unwrap()
            .prior_signatures = None;
        let bad_hist = preflight(&stripped_prior, &root).unwrap();
        assert_eq!(bad_hist.drill_signature, Some("invalid"));
        assert_eq!(bad_hist.offline_readiness, "stale");

        // ML-DSA-65 standalone receipt verifies under PqRequired and fails when revoked in anchor.
        let pq_signed_path = root.join("pq-signed.json");
        sign_drill_recipe(&recipe_path, &pq_key, &pq_signed_path).unwrap();
        let pq_signed = Recipe::parse(&fs::read_to_string(&pq_signed_path).unwrap()).unwrap();
        let anchor_path = root.join("revoked-pq-anchor.json");
        fs::write(
            &anchor_path,
            serde_json::to_vec(&serde_json::json!({
                "schema_version": 1,
                "keys": [{
                    "key_id": pq_gen.key_id,
                    "algorithm": "ml-dsa-65",
                    "public_key_hex": pq_gen.public_key_hex,
                    "status": "revoked"
                }]
            }))
            .unwrap(),
        )
        .unwrap();
        let revoked = preflight_with_policy(
            &pq_signed,
            &root,
            None,
            false,
            None,
            None,
            crate::vault::SignaturePolicy::PqRequired,
            Some(&anchor_path),
        )
        .unwrap();
        assert_eq!(revoked.drill_signature, Some("key_revoked"));
        assert_eq!(revoked.offline_readiness, "stale");

        // Stripping hybrid secondary field fails recipe validation.
        let mut stripped_hyb = hyb_signed;
        stripped_hyb
            .recorded_drill
            .as_mut()
            .unwrap()
            .observation
            .as_mut()
            .unwrap()
            .secondary_signature_hex = None;
        assert_eq!(stripped_hyb.validate().unwrap_err().code, "invalid_recipe");

        // Unsigned receipt under PqRequired reports missing -> stale.
        let unsigned = Recipe::parse(&fs::read_to_string(&recipe_path).unwrap()).unwrap();
        let missing = preflight_with_policy(
            &unsigned,
            &root,
            None,
            false,
            None,
            None,
            crate::vault::SignaturePolicy::PqRequired,
            None,
        )
        .unwrap();
        assert_eq!(missing.drill_signature, Some("missing"));
        assert_eq!(missing.offline_readiness, "stale");

        // Full 3904-hex ML-DSA-65 public key pinning works in preflight_with_policy.
        let pinned_pq = preflight_with_policy(
            &pq_signed,
            &root,
            None,
            false,
            None,
            Some(&pq_gen.public_key_hex),
            crate::vault::SignaturePolicy::PqRequired,
            None,
        )
        .unwrap();
        assert_eq!(pinned_pq.drill_signature, Some("verified"));
        assert_eq!(pinned_pq.offline_readiness, "task_passed");

        // Half-signed existing observation is refused during renewal signing.
        let mut half_signed = unsigned.clone();
        half_signed
            .recorded_drill
            .as_mut()
            .unwrap()
            .observation
            .as_mut()
            .unwrap()
            .signer_public_key_hex = Some(ed_gen.public_key_hex.clone());
        let half_path = root.join("half-signed.json");
        fs::write(&half_path, serde_json::to_vec(&half_signed).unwrap()).unwrap();
        assert_eq!(
            sign_drill_recipe(&half_path, &pq_key, &root.join("half-out.json"))
                .unwrap_err()
                .code,
            "invalid_recipe"
        );

        // Mismatched signer_key_id on existing observation is refused during renewal signing.
        let mut bad_kid = pq_signed.clone();
        bad_kid
            .recorded_drill
            .as_mut()
            .unwrap()
            .observation
            .as_mut()
            .unwrap()
            .signer_key_id = Some("0".repeat(64));
        let bad_kid_path = root.join("bad-kid.json");
        fs::write(&bad_kid_path, serde_json::to_vec(&bad_kid).unwrap()).unwrap();
        assert_eq!(
            sign_drill_recipe(&bad_kid_path, &hyb_key, &root.join("bad-kid-out.json"))
                .unwrap_err()
                .code,
            "signature_invalid"
        );
    }
}
