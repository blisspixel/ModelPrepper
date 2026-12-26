//! Owner Ed25519, FIPS 204 ML-DSA-65, and hybrid Ed25519+ML-DSA-65 signing for
//! sealed bundles and drill receipts, plus bounded offline structural inspection
//! of OpenSSF Model Signing (OMS) envelopes.
//! Signatures never authorize transfers, verify licenses, or replace custody
//! SHA-256/SHA-512 hashes, transport KEMs, storage encryption, or release
//! attestations. Provider note: `aws-lc-rs 1.20.0` runs in non-FIPS mode here;
//! this module does not claim FIPS 140-3 certification.
use super::{
    adoption, check_path, db, identities, is_link_or_reparse, open_catalog, report,
    scrub::{validated_bundle_dir, verify_copy_dir_with_manifest},
    seal,
    watch::unix_now,
};
use crate::{Config, Error, Result, integrity::hex, validation::validate_hex};
use aws_lc_rs::{
    rand::{SecureRandom, SystemRandom},
    signature::{
        ED25519, Ed25519KeyPair, KeyPair, ML_DSA_65, ML_DSA_65_SIGNING, PqdsaKeyPair,
        UnparsedPublicKey,
    },
};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use zeroize::Zeroizing;

pub const BUNDLE_SIG_NAME: &str = ".modelprepper-bundle.sig.json";
pub const BUNDLE_SIG_TMP: &str = ".modelprepper-bundle.sig.tmp";
const BUNDLE_SIG_DOMAIN_V1: &[u8] = b"modelprepper-bundle-sig-v1\0";
const BUNDLE_SIG_DOMAIN_V2: &[u8] = b"modelprepper-bundle-sig-v2\0";
const BUNDLE_SIG_DOMAIN_V3: &[u8] = b"modelprepper-bundle-sig-v3\0";
const KEY_ID_DOMAIN_V1: &[u8] = b"modelprepper-key-id-v1\0";
const KEY_FILE_CAP: u64 = 16 * 1024;
const SIG_FILE_CAP: u64 = 128 * 1024;
const TRUST_ANCHOR_CAP: u64 = 64 * 1024;
const MAX_TRUST_ANCHORS: usize = 64;
pub(crate) const MAX_HISTORICAL_SIGNATURES: usize = 16;
const OMS_FILE_CAP: u64 = 2 * 1024 * 1024;
pub(crate) const ED25519_PK_BYTES: usize = 32;
pub(crate) const ED25519_SIG_BYTES: usize = 64;
pub(crate) const ML_DSA_65_PK_BYTES: usize = 1952;
pub(crate) const ML_DSA_65_SIG_BYTES: usize = 3309;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SignatureAlgorithm {
    Ed25519,
    MlDsa65,
    HybridEd25519MlDsa65,
}

impl SignatureAlgorithm {
    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "ed25519" => Ok(Self::Ed25519),
            "ml-dsa-65" | "mldsa65" => Ok(Self::MlDsa65),
            "hybrid-ed25519-ml-dsa-65" | "hybrid" => Ok(Self::HybridEd25519MlDsa65),
            other => Err(Error::new(
                "unsupported_algorithm",
                format!(
                    "unsupported signature algorithm {other:?}; expected ed25519, ml-dsa-65, or hybrid-ed25519-ml-dsa-65"
                ),
            )),
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ed25519 => "ed25519",
            Self::MlDsa65 => "ml-dsa-65",
            Self::HybridEd25519MlDsa65 => "hybrid-ed25519-ml-dsa-65",
        }
    }

    pub const fn is_post_quantum(self) -> bool {
        matches!(self, Self::MlDsa65 | Self::HybridEd25519MlDsa65)
    }

    pub const fn is_hybrid(self) -> bool {
        matches!(self, Self::HybridEd25519MlDsa65)
    }

    pub(crate) const fn primary_pk_bytes(self) -> usize {
        match self {
            Self::Ed25519 | Self::HybridEd25519MlDsa65 => ED25519_PK_BYTES,
            Self::MlDsa65 => ML_DSA_65_PK_BYTES,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SignaturePolicy {
    #[default]
    AllowLegacy,
    PqRequired,
    HybridRequired,
}

impl SignaturePolicy {
    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "allow-legacy" => Ok(Self::AllowLegacy),
            "pq-required" => Ok(Self::PqRequired),
            "hybrid-required" => Ok(Self::HybridRequired),
            other => Err(Error::new(
                "signature_policy_rejected",
                format!(
                    "unsupported signature policy {other:?}; expected allow-legacy, pq-required, or hybrid-required"
                ),
            )),
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AllowLegacy => "allow-legacy",
            Self::PqRequired => "pq-required",
            Self::HybridRequired => "hybrid-required",
        }
    }

    pub const fn strictest(self, other: Self) -> Self {
        match (self, other) {
            (Self::HybridRequired, _) | (_, Self::HybridRequired) => Self::HybridRequired,
            (Self::PqRequired, _) | (_, Self::PqRequired) => Self::PqRequired,
            (Self::AllowLegacy, Self::AllowLegacy) => Self::AllowLegacy,
        }
    }

    pub const fn permits(self, alg: SignatureAlgorithm) -> bool {
        match self {
            Self::AllowLegacy => true,
            Self::PqRequired => alg.is_post_quantum(),
            Self::HybridRequired => alg.is_hybrid(),
        }
    }
}

pub(crate) fn compute_key_id(
    alg: SignatureAlgorithm,
    primary_pk: &[u8],
    secondary_pk: Option<&[u8]>,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(KEY_ID_DOMAIN_V1);
    hasher.update(alg.as_str().as_bytes());
    hasher.update([0u8]);
    hasher.update(primary_pk);
    if let Some(sec) = secondary_pk {
        hasher.update([0u8]);
        hasher.update(sec);
    }
    hex(&hasher.finalize())
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Ed25519KeyFile {
    schema_version: u32,
    algorithm: String,
    seed_hex: String,
    public_key_hex: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct MlDsa65KeyFile {
    schema_version: u32,
    algorithm: String,
    key_id: String,
    seed_hex: String,
    public_key_hex: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct HybridKeyFile {
    schema_version: u32,
    algorithm: String,
    key_id: String,
    ed25519_seed_hex: String,
    ed25519_public_key_hex: String,
    ml_dsa_65_seed_hex: String,
    ml_dsa_65_public_key_hex: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct HistoricalBundleSignature {
    schema_version: u32,
    algorithm: String,
    domain: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    key_id: Option<String>,
    bundle_id: String,
    bundle_sha256: String,
    public_key_hex: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    secondary_public_key_hex: Option<String>,
    signature_hex: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    secondary_signature_hex: Option<String>,
    signed_at_unix: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    historical_chain_sha256: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct BundleSignatureFile {
    schema_version: u32,
    algorithm: String,
    domain: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    key_id: Option<String>,
    bundle_id: String,
    bundle_sha256: String,
    public_key_hex: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    secondary_public_key_hex: Option<String>,
    signature_hex: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    secondary_signature_hex: Option<String>,
    signed_at_unix: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    historical_chain_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    historical_signatures: Option<Vec<HistoricalBundleSignature>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TrustAnchorKey {
    pub key_id: String,
    pub algorithm: String,
    pub public_key_hex: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secondary_public_key_hex: Option<String>,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_after_unix: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TrustAnchorSet {
    pub schema_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub classical_deprecation_unix: Option<u64>,
    pub keys: Vec<TrustAnchorKey>,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct KeygenReport {
    pub schema_version: u32,
    pub status: &'static str,
    pub algorithm: &'static str,
    pub key_id: String,
    pub key_path: PathBuf,
    pub public_key_hex: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secondary_public_key_hex: Option<String>,
    pub network_contact: bool,
    pub transfer_authorized: bool,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct BundleSignatureReport {
    pub schema_version: u32,
    pub status: &'static str,
    pub algorithm: &'static str,
    pub key_id: String,
    pub plan_id: String,
    pub volume_label: String,
    pub signature_path: PathBuf,
    pub bundle_sha256: String,
    pub public_key_hex: String,
    pub signed_at_unix: u64,
    pub renewed_from_count: usize,
    pub network_contact: bool,
    pub transfer_authorized: bool,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct BundleSignatureVerifyReport {
    pub schema_version: u32,
    pub ok: bool,
    pub status: &'static str,
    pub algorithm: String,
    pub key_id: String,
    pub post_quantum_verified: bool,
    pub classical_only: bool,
    pub policy: &'static str,
    pub historical_count: usize,
    pub historical_verified_count: usize,
    pub trust_anchor_matched: Option<bool>,
    pub bundle_dir: PathBuf,
    pub bundle_id: String,
    pub bundle_sha256: String,
    pub public_key_hex: String,
    pub signed_at_unix: u64,
    pub expected_key_matched: Option<bool>,
    pub license_verified: bool,
    pub network_contact: bool,
    pub vault_mutated: bool,
    pub transfer_authorized: bool,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct OmsInspectionReport {
    pub schema_version: u32,
    pub status: &'static str,
    pub path: PathBuf,
    pub media_type: Option<String>,
    pub envelope_kind: &'static str,
    pub payload_type: Option<String>,
    pub has_verification_material: bool,
    pub has_signature: bool,
    pub cryptographically_verified: bool,
    pub note: &'static str,
    pub network_contact: bool,
    pub vault_mutated: bool,
    pub transfer_authorized: bool,
}

pub(crate) enum OwnerKeyPair {
    Ed25519 {
        kp: Ed25519KeyPair,
        public_key_hex: String,
        key_id: String,
    },
    MlDsa65 {
        kp: PqdsaKeyPair,
        public_key_hex: String,
        key_id: String,
    },
    Hybrid {
        ed25519: Ed25519KeyPair,
        ed25519_public_key_hex: String,
        ml_dsa_65: PqdsaKeyPair,
        ml_dsa_65_public_key_hex: String,
        key_id: String,
    },
}

impl OwnerKeyPair {
    pub(crate) const fn algorithm(&self) -> SignatureAlgorithm {
        match self {
            Self::Ed25519 { .. } => SignatureAlgorithm::Ed25519,
            Self::MlDsa65 { .. } => SignatureAlgorithm::MlDsa65,
            Self::Hybrid { .. } => SignatureAlgorithm::HybridEd25519MlDsa65,
        }
    }

    pub(crate) fn key_id(&self) -> &str {
        match self {
            Self::Ed25519 { key_id, .. }
            | Self::MlDsa65 { key_id, .. }
            | Self::Hybrid { key_id, .. } => key_id,
        }
    }

    pub(crate) fn primary_public_key_hex(&self) -> &str {
        match self {
            Self::Ed25519 { public_key_hex, .. } | Self::MlDsa65 { public_key_hex, .. } => {
                public_key_hex
            }
            Self::Hybrid {
                ed25519_public_key_hex,
                ..
            } => ed25519_public_key_hex,
        }
    }

    pub(crate) fn secondary_public_key_hex(&self) -> Option<&str> {
        match self {
            Self::Hybrid {
                ml_dsa_65_public_key_hex,
                ..
            } => Some(ml_dsa_65_public_key_hex),
            Self::Ed25519 { .. } | Self::MlDsa65 { .. } => None,
        }
    }

    pub(crate) fn sign_message(&self, msg: &[u8]) -> Result<(String, Option<String>)> {
        match self {
            Self::Ed25519 { kp, .. } => Ok((hex(kp.sign(msg).as_ref()), None)),
            Self::MlDsa65 { kp, .. } => {
                let mut buf = vec![0u8; ML_DSA_65_SIG_BYTES];
                let len = kp
                    .sign(msg, &mut buf)
                    .map_err(|_| Error::new("crypto_failed", "ML-DSA-65 signing failed"))?;
                Ok((hex(&buf[..len]), None))
            }
            Self::Hybrid {
                ed25519, ml_dsa_65, ..
            } => {
                let mut ed_msg = Vec::with_capacity(8 + msg.len());
                ed_msg.extend_from_slice(b"ed25519\0");
                ed_msg.extend_from_slice(msg);
                let ed_sig = hex(ed25519.sign(&ed_msg).as_ref());

                let mut pq_msg = Vec::with_capacity(10 + msg.len());
                pq_msg.extend_from_slice(b"ml-dsa-65\0");
                pq_msg.extend_from_slice(msg);
                let mut pq_buf = vec![0u8; ML_DSA_65_SIG_BYTES];
                let len = ml_dsa_65
                    .sign(&pq_msg, &mut pq_buf)
                    .map_err(|_| Error::new("crypto_failed", "ML-DSA-65 signing failed"))?;
                Ok((ed_sig, Some(hex(&pq_buf[..len]))))
            }
        }
    }
}

/// Validate an expected owner public key or key_id hex string:
/// either 64 hex chars (Ed25519 public key or SHA-256 key_id) or 3904 hex chars
/// (FIPS 204 ML-DSA-65 public key).
pub fn validate_expected_key_or_id_hex(raw: &str) -> Result<()> {
    let ml_dsa_hex_len = ML_DSA_65_PK_BYTES * 2;
    if raw.len() == 64 || raw.len() == ml_dsa_hex_len {
        validate_hex(raw, raw.len())
    } else {
        Err(Error::new(
            "invalid_hash",
            "expected a 64-hex key_id/Ed25519 public key or 3904-hex ML-DSA-65 public key",
        ))
    }
}

pub(crate) fn decode_hex(raw: &str, expected_bytes: usize) -> Result<Vec<u8>> {
    validate_hex(raw, expected_bytes * 2)?;
    let mut out = Vec::with_capacity(expected_bytes);
    for chunk in raw.as_bytes().as_chunks::<2>().0 {
        let pair = std::str::from_utf8(chunk)
            .map_err(|_| Error::new("invalid_hex", "hex string is not ASCII"))?;
        let byte = u8::from_str_radix(pair, 16)
            .map_err(|_| Error::new("invalid_hex", "invalid hex digit"))?;
        out.push(byte);
    }
    Ok(out)
}

fn read_key_file_bytes(key_path: &Path) -> Result<Zeroizing<Vec<u8>>> {
    if !key_path.is_absolute() {
        return Err(Error::new("unsafe_path", "use an absolute path for --key"));
    }
    check_path(key_path)?;
    let meta = fs::symlink_metadata(key_path)
        .map_err(|_| Error::new("key_not_found", "signing key file does not exist"))?;
    if is_link_or_reparse(&meta) || !meta.is_file() || meta.len() > KEY_FILE_CAP {
        return Err(Error::new(
            "invalid_key_file",
            "signing key must be a regular file within 16 KiB",
        ));
    }
    let mut bytes = Zeroizing::new(Vec::new());
    File::open(key_path)
        .map_err(super::io)?
        .take(KEY_FILE_CAP + 1)
        .read_to_end(&mut bytes)
        .map_err(super::io)?;
    if bytes.len() as u64 > KEY_FILE_CAP {
        return Err(Error::new(
            "invalid_key_file",
            "signing key file exceeds 16 KiB limit",
        ));
    }
    Ok(bytes)
}

#[cfg(test)]
pub(crate) fn load_ed25519_keypair(key_path: &Path) -> Result<(Ed25519KeyPair, String)> {
    let bytes = read_key_file_bytes(key_path)?;
    let parsed: Ed25519KeyFile = serde_json::from_slice(&bytes)
        .map_err(|_| Error::new("invalid_key_file", "signing key JSON is malformed"))?;
    let seed_hex = Zeroizing::new(parsed.seed_hex);
    if parsed.schema_version != 1 || parsed.algorithm != "ed25519" {
        return Err(Error::new(
            "invalid_key_file",
            "unsupported signing key schema or algorithm",
        ));
    }
    let seed = Zeroizing::new(decode_hex(&seed_hex, ED25519_PK_BYTES)?);
    let expected_pk = decode_hex(&parsed.public_key_hex, ED25519_PK_BYTES)?;
    let kp = Ed25519KeyPair::from_seed_and_public_key(&seed, &expected_pk)
        .map_err(|_| Error::new("invalid_key_file", "Ed25519 seed/public key mismatch"))?;
    Ok((kp, parsed.public_key_hex.to_ascii_lowercase()))
}

pub(crate) fn load_owner_keypair(key_path: &Path) -> Result<OwnerKeyPair> {
    let bytes = read_key_file_bytes(key_path)?;
    let header: serde_json::Value = serde_json::from_slice(&bytes)
        .map_err(|_| Error::new("invalid_key_file", "signing key JSON is malformed"))?;
    let schema = header
        .get("schema_version")
        .and_then(serde_json::Value::as_u64);
    let alg = header
        .get("algorithm")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    match (schema, alg) {
        (Some(1), "ed25519") => {
            let parsed: Ed25519KeyFile = serde_json::from_slice(&bytes)
                .map_err(|_| Error::new("invalid_key_file", "signing key JSON is malformed"))?;
            let seed_hex = Zeroizing::new(parsed.seed_hex);
            let seed = Zeroizing::new(decode_hex(&seed_hex, ED25519_PK_BYTES)?);
            let expected_pk = decode_hex(&parsed.public_key_hex, ED25519_PK_BYTES)?;
            let kp = Ed25519KeyPair::from_seed_and_public_key(&seed, &expected_pk)
                .map_err(|_| Error::new("invalid_key_file", "Ed25519 seed/public key mismatch"))?;
            let key_id = compute_key_id(SignatureAlgorithm::Ed25519, &expected_pk, None);
            Ok(OwnerKeyPair::Ed25519 {
                kp,
                public_key_hex: parsed.public_key_hex.to_ascii_lowercase(),
                key_id,
            })
        }
        (Some(2), "ml-dsa-65") => {
            let parsed: MlDsa65KeyFile = serde_json::from_slice(&bytes)
                .map_err(|_| Error::new("invalid_key_file", "ML-DSA-65 key JSON is malformed"))?;
            let seed_hex = Zeroizing::new(parsed.seed_hex);
            let seed = Zeroizing::new(decode_hex(&seed_hex, 32)?);
            let expected_pk = decode_hex(&parsed.public_key_hex, ML_DSA_65_PK_BYTES)?;
            let kp = PqdsaKeyPair::from_seed(&ML_DSA_65_SIGNING, &seed)
                .map_err(|_| Error::new("invalid_key_file", "invalid ML-DSA-65 seed"))?;
            if kp.public_key().as_ref() != expected_pk.as_slice() {
                return Err(Error::new(
                    "invalid_key_file",
                    "ML-DSA-65 seed/public key mismatch",
                ));
            }
            let key_id = compute_key_id(SignatureAlgorithm::MlDsa65, &expected_pk, None);
            if !parsed.key_id.eq_ignore_ascii_case(&key_id) {
                return Err(Error::new("invalid_key_file", "key_id mismatch"));
            }
            Ok(OwnerKeyPair::MlDsa65 {
                kp,
                public_key_hex: parsed.public_key_hex.to_ascii_lowercase(),
                key_id,
            })
        }
        (Some(2), "hybrid-ed25519-ml-dsa-65") => {
            let parsed: HybridKeyFile = serde_json::from_slice(&bytes)
                .map_err(|_| Error::new("invalid_key_file", "hybrid key JSON is malformed"))?;
            let ed_seed_hex = Zeroizing::new(parsed.ed25519_seed_hex);
            let pq_seed_hex = Zeroizing::new(parsed.ml_dsa_65_seed_hex);
            let ed_seed = Zeroizing::new(decode_hex(&ed_seed_hex, 32)?);
            let pq_seed = Zeroizing::new(decode_hex(&pq_seed_hex, 32)?);
            let ed_pk = decode_hex(&parsed.ed25519_public_key_hex, ED25519_PK_BYTES)?;
            let pq_pk = decode_hex(&parsed.ml_dsa_65_public_key_hex, ML_DSA_65_PK_BYTES)?;
            let ed25519 = Ed25519KeyPair::from_seed_and_public_key(&ed_seed, &ed_pk)
                .map_err(|_| Error::new("invalid_key_file", "Ed25519 seed/public key mismatch"))?;
            let ml_dsa_65 = PqdsaKeyPair::from_seed(&ML_DSA_65_SIGNING, &pq_seed)
                .map_err(|_| Error::new("invalid_key_file", "invalid ML-DSA-65 seed"))?;
            if ml_dsa_65.public_key().as_ref() != pq_pk.as_slice() {
                return Err(Error::new(
                    "invalid_key_file",
                    "ML-DSA-65 seed/public key mismatch",
                ));
            }
            let key_id = compute_key_id(
                SignatureAlgorithm::HybridEd25519MlDsa65,
                &ed_pk,
                Some(&pq_pk),
            );
            if !parsed.key_id.eq_ignore_ascii_case(&key_id) {
                return Err(Error::new("invalid_key_file", "key_id mismatch"));
            }
            Ok(OwnerKeyPair::Hybrid {
                ed25519,
                ed25519_public_key_hex: parsed.ed25519_public_key_hex.to_ascii_lowercase(),
                ml_dsa_65,
                ml_dsa_65_public_key_hex: parsed.ml_dsa_65_public_key_hex.to_ascii_lowercase(),
                key_id,
            })
        }
        _ => Err(Error::new(
            "invalid_key_file",
            "unsupported signing key schema or algorithm",
        )),
    }
}

pub(crate) fn verify_ed25519(pk_hex: &str, msg: &[u8], sig_hex: &str) -> Result<()> {
    let pk = decode_hex(pk_hex, ED25519_PK_BYTES)?;
    let sig = decode_hex(sig_hex, ED25519_SIG_BYTES)?;
    UnparsedPublicKey::new(&ED25519, pk)
        .verify(msg, &sig)
        .map_err(|_| Error::new("signature_invalid", "Ed25519 signature verification failed"))
}

pub(crate) fn verify_ml_dsa_65(pk_hex: &str, msg: &[u8], sig_hex: &str) -> Result<()> {
    let pk = decode_hex(pk_hex, ML_DSA_65_PK_BYTES)?;
    let sig = decode_hex(sig_hex, ML_DSA_65_SIG_BYTES)?;
    UnparsedPublicKey::new(&ML_DSA_65, pk)
        .verify(msg, &sig)
        .map_err(|_| {
            Error::new(
                "signature_invalid",
                "ML-DSA-65 signature verification failed",
            )
        })
}

pub(crate) fn verify_owner_signature(
    alg: SignatureAlgorithm,
    pk_hex: &str,
    sec_pk_hex: Option<&str>,
    msg: &[u8],
    sig_hex: &str,
    sec_sig_hex: Option<&str>,
) -> Result<()> {
    match alg {
        SignatureAlgorithm::Ed25519 => {
            if sec_pk_hex.is_some() || sec_sig_hex.is_some() {
                return Err(Error::new(
                    "signature_invalid",
                    "unexpected secondary key or signature field for ed25519",
                ));
            }
            verify_ed25519(pk_hex, msg, sig_hex)
        }
        SignatureAlgorithm::MlDsa65 => {
            if sec_pk_hex.is_some() || sec_sig_hex.is_some() {
                return Err(Error::new(
                    "signature_invalid",
                    "unexpected secondary key or signature field for ml-dsa-65",
                ));
            }
            verify_ml_dsa_65(pk_hex, msg, sig_hex)
        }
        SignatureAlgorithm::HybridEd25519MlDsa65 => {
            let (Some(pq_pk), Some(pq_sig)) = (sec_pk_hex, sec_sig_hex) else {
                return Err(Error::new(
                    "signature_invalid",
                    "hybrid signature is missing ML-DSA-65 public key or signature",
                ));
            };
            let mut ed_msg = Vec::with_capacity(8 + msg.len());
            ed_msg.extend_from_slice(b"ed25519\0");
            ed_msg.extend_from_slice(msg);
            verify_ed25519(pk_hex, &ed_msg, sig_hex)?;

            let mut pq_msg = Vec::with_capacity(10 + msg.len());
            pq_msg.extend_from_slice(b"ml-dsa-65\0");
            pq_msg.extend_from_slice(msg);
            verify_ml_dsa_65(pq_pk, &pq_msg, pq_sig)
        }
    }
}

/// Load and validate an independently established trust-anchor JSON file offline.
pub fn load_trust_anchor(path: &Path) -> Result<TrustAnchorSet> {
    if !path.is_absolute() {
        return Err(Error::new(
            "unsafe_path",
            "use an absolute path for --trust-anchor",
        ));
    }
    check_path(path)?;
    let meta = fs::symlink_metadata(path)
        .map_err(|_| Error::new("invalid_trust_anchor", "trust anchor file does not exist"))?;
    if is_link_or_reparse(&meta) || !meta.is_file() || meta.len() > TRUST_ANCHOR_CAP {
        return Err(Error::new(
            "invalid_trust_anchor",
            "trust anchor must be a regular file within 64 KiB",
        ));
    }
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(super::io)?
        .take(TRUST_ANCHOR_CAP + 1)
        .read_to_end(&mut bytes)
        .map_err(super::io)?;
    if bytes.len() as u64 > TRUST_ANCHOR_CAP {
        return Err(Error::new(
            "invalid_trust_anchor",
            "trust anchor exceeds 64 KiB limit",
        ));
    }
    let set: TrustAnchorSet = serde_json::from_slice(&bytes)
        .map_err(|_| Error::new("invalid_trust_anchor", "trust anchor JSON is malformed"))?;
    if set.schema_version != 1 {
        return Err(Error::new(
            "invalid_trust_anchor",
            "unsupported trust anchor schema_version; expected 1",
        ));
    }
    if let Some(policy) = set.policy.as_deref() {
        SignaturePolicy::parse(policy).map_err(|_| {
            Error::new(
                "invalid_trust_anchor",
                "trust anchor policy must be allow-legacy, pq-required, or hybrid-required",
            )
        })?;
    }
    if set.keys.is_empty() || set.keys.len() > MAX_TRUST_ANCHORS {
        return Err(Error::new(
            "invalid_trust_anchor",
            "trust anchor keys must contain between 1 and 64 entries",
        ));
    }
    let mut seen = BTreeSet::new();
    for entry in &set.keys {
        let alg = SignatureAlgorithm::parse(&entry.algorithm)
            .map_err(|e| Error::new("invalid_trust_anchor", e.message))?;
        let pk = decode_hex(&entry.public_key_hex, alg.primary_pk_bytes())
            .map_err(|_| Error::new("invalid_trust_anchor", "invalid anchor public_key_hex"))?;
        let sec_pk = match (alg, entry.secondary_public_key_hex.as_deref()) {
            (SignatureAlgorithm::HybridEd25519MlDsa65, Some(raw)) => {
                Some(decode_hex(raw, ML_DSA_65_PK_BYTES).map_err(|_| {
                    Error::new(
                        "invalid_trust_anchor",
                        "invalid anchor secondary_public_key_hex",
                    )
                })?)
            }
            (SignatureAlgorithm::HybridEd25519MlDsa65, None) => {
                return Err(Error::new(
                    "invalid_trust_anchor",
                    "hybrid anchor requires secondary_public_key_hex",
                ));
            }
            (_, Some(_)) => {
                return Err(Error::new(
                    "invalid_trust_anchor",
                    "unexpected secondary_public_key_hex on non-hybrid anchor",
                ));
            }
            (_, None) => None,
        };
        let expected_id = compute_key_id(alg, &pk, sec_pk.as_deref());
        if !entry.key_id.eq_ignore_ascii_case(&expected_id) {
            return Err(Error::new(
                "invalid_trust_anchor",
                "trust anchor key_id does not match algorithm and public key bytes",
            ));
        }
        if !seen.insert(expected_id) {
            return Err(Error::new(
                "invalid_trust_anchor",
                "duplicate key_id in trust anchor set",
            ));
        }
        if !matches!(entry.status.as_str(), "active" | "revoked") {
            return Err(Error::new(
                "invalid_trust_anchor",
                "trust anchor key status must be active or revoked",
            ));
        }
    }
    Ok(set)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn evaluate_policy_and_anchor(
    alg: SignatureAlgorithm,
    key_id: &str,
    pk_hex: &str,
    sec_pk_hex: Option<&str>,
    signed_at_unix: u64,
    now_unix: u64,
    cli_policy: SignaturePolicy,
    anchor: Option<&TrustAnchorSet>,
) -> Result<(SignaturePolicy, Option<bool>)> {
    let anchor_policy = match anchor.and_then(|a| a.policy.as_deref()) {
        Some(raw) => SignaturePolicy::parse(raw)?,
        None => SignaturePolicy::AllowLegacy,
    };
    let effective = cli_policy.strictest(anchor_policy);
    if !effective.permits(alg) {
        return Err(Error::new(
            "signature_policy_rejected",
            format!(
                "algorithm {} is rejected under policy {}",
                alg.as_str(),
                effective.as_str()
            ),
        ));
    }
    let Some(set) = anchor else {
        return Ok((effective, None));
    };
    if let Some(cutoff) = set.classical_deprecation_unix
        && !alg.is_post_quantum()
        && now_unix >= cutoff
    {
        return Err(Error::new(
            "signature_policy_rejected",
            "classical-only signature is rejected past classical_deprecation_unix",
        ));
    }
    let Some(entry) = set
        .keys
        .iter()
        .find(|k| k.key_id.eq_ignore_ascii_case(key_id))
    else {
        return Err(Error::new(
            "signature_key_mismatch",
            "signer key_id is not present in the trust anchor set",
        ));
    };
    let anchor_alg = SignatureAlgorithm::parse(&entry.algorithm)?;
    if anchor_alg != alg
        || !entry.public_key_hex.eq_ignore_ascii_case(pk_hex)
        || match (entry.secondary_public_key_hex.as_deref(), sec_pk_hex) {
            (Some(a), Some(b)) => !a.eq_ignore_ascii_case(b),
            (None, None) => false,
            _ => true,
        }
    {
        return Err(Error::new(
            "signature_policy_rejected",
            "signature algorithm or public key does not match the trust anchor record",
        ));
    }
    if entry.status == "revoked" {
        return Err(Error::new(
            "signature_key_revoked",
            "signer key is revoked in the trust anchor set",
        ));
    }
    if let Some(not_after) = entry.not_after_unix
        && (now_unix > not_after || signed_at_unix > not_after)
    {
        return Err(Error::new(
            "signature_policy_rejected",
            "signer key has expired per trust anchor not_after_unix",
        ));
    }
    Ok((effective, Some(true)))
}

/// Generate a fresh private Ed25519 owner signing key (mode 0600 on Unix).
pub fn keygen(output: &Path) -> Result<KeygenReport> {
    keygen_with_algorithm(output, SignatureAlgorithm::Ed25519)
}

/// Generate a fresh private owner signing key for the requested algorithm (mode 0600 on Unix).
pub fn keygen_with_algorithm(output: &Path, alg: SignatureAlgorithm) -> Result<KeygenReport> {
    if !output.is_absolute() {
        return Err(Error::new(
            "unsafe_path",
            "use an absolute path for --output",
        ));
    }
    check_path(output)?;
    if output.exists() {
        return Err(Error::new(
            "output_exists",
            "refusing to overwrite an existing signing key file",
        ));
    }
    let rng = SystemRandom::new();
    let (key_id, public_key_hex, secondary_public_key_hex, mut json) = match alg {
        SignatureAlgorithm::Ed25519 => {
            let mut seed = Zeroizing::new([0u8; 32]);
            rng.fill(seed.as_mut())
                .map_err(|_| Error::new("crypto_failed", "system randomness unavailable"))?;
            let kp = Ed25519KeyPair::from_seed_unchecked(seed.as_ref())
                .map_err(|_| Error::new("crypto_failed", "failed to derive Ed25519 key pair"))?;
            let pk_hex = hex(kp.public_key().as_ref());
            let kid = compute_key_id(alg, kp.public_key().as_ref(), None);
            let seed_hex = Zeroizing::new(hex(seed.as_ref()));
            let body = Ed25519KeyFile {
                schema_version: 1,
                algorithm: "ed25519".into(),
                seed_hex: seed_hex.as_str().to_owned(),
                public_key_hex: pk_hex.clone(),
            };
            let encoded = Zeroizing::new(
                serde_json::to_vec_pretty(&body)
                    .map_err(|e| Error::new("output_failed", e.to_string()))?,
            );
            (kid, pk_hex, None, encoded)
        }
        SignatureAlgorithm::MlDsa65 => {
            let mut seed = Zeroizing::new([0u8; 32]);
            rng.fill(seed.as_mut())
                .map_err(|_| Error::new("crypto_failed", "system randomness unavailable"))?;
            let kp = PqdsaKeyPair::from_seed(&ML_DSA_65_SIGNING, seed.as_ref())
                .map_err(|_| Error::new("crypto_failed", "failed to derive ML-DSA-65 key pair"))?;
            let pk_hex = hex(kp.public_key().as_ref());
            let kid = compute_key_id(alg, kp.public_key().as_ref(), None);
            let seed_hex = Zeroizing::new(hex(seed.as_ref()));
            let body = MlDsa65KeyFile {
                schema_version: 2,
                algorithm: "ml-dsa-65".into(),
                key_id: kid.clone(),
                seed_hex: seed_hex.as_str().to_owned(),
                public_key_hex: pk_hex.clone(),
            };
            let encoded = Zeroizing::new(
                serde_json::to_vec_pretty(&body)
                    .map_err(|e| Error::new("output_failed", e.to_string()))?,
            );
            (kid, pk_hex, None, encoded)
        }
        SignatureAlgorithm::HybridEd25519MlDsa65 => {
            let mut ed_seed = Zeroizing::new([0u8; 32]);
            let mut pq_seed = Zeroizing::new([0u8; 32]);
            rng.fill(ed_seed.as_mut())
                .map_err(|_| Error::new("crypto_failed", "system randomness unavailable"))?;
            rng.fill(pq_seed.as_mut())
                .map_err(|_| Error::new("crypto_failed", "system randomness unavailable"))?;
            let ed_kp = Ed25519KeyPair::from_seed_unchecked(ed_seed.as_ref())
                .map_err(|_| Error::new("crypto_failed", "failed to derive Ed25519 key pair"))?;
            let pq_kp = PqdsaKeyPair::from_seed(&ML_DSA_65_SIGNING, pq_seed.as_ref())
                .map_err(|_| Error::new("crypto_failed", "failed to derive ML-DSA-65 key pair"))?;
            let ed_pk_hex = hex(ed_kp.public_key().as_ref());
            let pq_pk_hex = hex(pq_kp.public_key().as_ref());
            let kid = compute_key_id(
                alg,
                ed_kp.public_key().as_ref(),
                Some(pq_kp.public_key().as_ref()),
            );
            let ed_seed_hex = Zeroizing::new(hex(ed_seed.as_ref()));
            let pq_seed_hex = Zeroizing::new(hex(pq_seed.as_ref()));
            let body = HybridKeyFile {
                schema_version: 2,
                algorithm: "hybrid-ed25519-ml-dsa-65".into(),
                key_id: kid.clone(),
                ed25519_seed_hex: ed_seed_hex.as_str().to_owned(),
                ed25519_public_key_hex: ed_pk_hex.clone(),
                ml_dsa_65_seed_hex: pq_seed_hex.as_str().to_owned(),
                ml_dsa_65_public_key_hex: pq_pk_hex.clone(),
            };
            let encoded = Zeroizing::new(
                serde_json::to_vec_pretty(&body)
                    .map_err(|e| Error::new("output_failed", e.to_string()))?,
            );
            (kid, ed_pk_hex, Some(pq_pk_hex), encoded)
        }
    };
    json.push(b'\n');

    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| Error::new("unsafe_path", "choose a valid signing key directory"))?;
    check_path(parent)?;
    let mut temp = tempfile::Builder::new()
        .prefix(".modelprepper-key-")
        .tempfile_in(parent)
        .map_err(super::io)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        temp.as_file()
            .set_permissions(fs::Permissions::from_mode(0o600))
            .map_err(super::io)?;
    }
    temp.as_file_mut().write_all(&json).map_err(super::io)?;
    temp.as_file().sync_all().map_err(super::io)?;
    temp.persist_noclobber(output).map_err(|e| {
        if e.error.kind() == std::io::ErrorKind::AlreadyExists {
            Error::new(
                "output_exists",
                "refusing to overwrite an existing signing key file",
            )
        } else {
            super::io(e.error)
        }
    })?;
    adoption::sync_dir(parent)?;

    Ok(KeygenReport {
        schema_version: 1,
        status: "created",
        algorithm: alg.as_str(),
        key_id,
        key_path: output.to_path_buf(),
        public_key_hex,
        secondary_public_key_hex,
        network_contact: false,
        transfer_authorized: false,
    })
}

fn bundle_sig_message_v2(signed_at_unix: u64, bundle_bytes: &[u8]) -> Vec<u8> {
    let mut msg = Vec::with_capacity(BUNDLE_SIG_DOMAIN_V2.len() + 8 + bundle_bytes.len());
    msg.extend_from_slice(BUNDLE_SIG_DOMAIN_V2);
    msg.extend_from_slice(&signed_at_unix.to_le_bytes());
    msg.extend_from_slice(bundle_bytes);
    msg
}

fn historical_chain_sha256(entries: &[HistoricalBundleSignature]) -> Result<String> {
    let raw =
        serde_json::to_vec(entries).map_err(|e| Error::new("output_failed", e.to_string()))?;
    Ok(hex(&Sha256::digest(&raw)))
}

fn bundle_sig_message_v3(
    alg: SignatureAlgorithm,
    key_id: &str,
    signed_at_unix: u64,
    chain_sha256: Option<&str>,
    bundle_bytes: &[u8],
) -> Vec<u8> {
    let chain = chain_sha256.unwrap_or("none");
    let mut msg = Vec::with_capacity(
        BUNDLE_SIG_DOMAIN_V3.len()
            + alg.as_str().len()
            + key_id.len()
            + chain.len()
            + 12
            + bundle_bytes.len(),
    );
    msg.extend_from_slice(BUNDLE_SIG_DOMAIN_V3);
    msg.extend_from_slice(alg.as_str().as_bytes());
    msg.push(0);
    msg.extend_from_slice(key_id.as_bytes());
    msg.push(0);
    msg.extend_from_slice(&signed_at_unix.to_le_bytes());
    msg.extend_from_slice(chain.as_bytes());
    msg.push(0);
    msg.extend_from_slice(bundle_bytes);
    msg
}

fn read_bundle_sig_file(sig_path: &Path) -> Result<BundleSignatureFile> {
    check_path(sig_path)?;
    let meta = fs::symlink_metadata(sig_path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            Error::new(
                "signature_missing",
                "no owner bundle signature found in this directory",
            )
        } else {
            super::io(e)
        }
    })?;
    if is_link_or_reparse(&meta) || !meta.is_file() || meta.len() > SIG_FILE_CAP {
        return Err(Error::new(
            "signature_invalid",
            "bundle signature must be a regular file within 128 KiB",
        ));
    }
    let mut sig_bytes = Vec::new();
    File::open(sig_path)
        .map_err(super::io)?
        .take(SIG_FILE_CAP + 1)
        .read_to_end(&mut sig_bytes)
        .map_err(super::io)?;
    if sig_bytes.len() as u64 > SIG_FILE_CAP {
        return Err(Error::new(
            "signature_invalid",
            "bundle signature exceeds 128 KiB limit",
        ));
    }
    serde_json::from_slice(&sig_bytes)
        .map_err(|_| Error::new("signature_invalid", "bundle signature JSON is malformed"))
}

#[allow(clippy::too_many_arguments)]
fn verify_sig_record(
    schema_version: u32,
    algorithm: &str,
    domain: &str,
    key_id: Option<&str>,
    bundle_id: &str,
    bundle_sha256: &str,
    public_key_hex: &str,
    secondary_public_key_hex: Option<&str>,
    signature_hex: &str,
    secondary_signature_hex: Option<&str>,
    signed_at_unix: u64,
    historical_chain_sha256: Option<&str>,
    expected_bundle_id: &str,
    actual_sha256: &str,
    bundle_bytes: &[u8],
) -> Result<(SignatureAlgorithm, String)> {
    let alg = SignatureAlgorithm::parse(algorithm)
        .map_err(|_| Error::new("signature_invalid", "unsupported signature algorithm"))?;
    match (schema_version, alg, domain) {
        (1, SignatureAlgorithm::Ed25519, "modelprepper-bundle-sig-v1")
        | (2, SignatureAlgorithm::Ed25519, "modelprepper-bundle-sig-v2")
        | (3, _, "modelprepper-bundle-sig-v3") => {}
        _ => {
            return Err(Error::new(
                "signature_invalid",
                "unsupported bundle signature format or domain",
            ));
        }
    }
    if bundle_id != expected_bundle_id || bundle_sha256 != actual_sha256 {
        return Err(Error::new(
            "signature_invalid",
            "bundle manifest changed since signing",
        ));
    }
    let pk = decode_hex(public_key_hex, alg.primary_pk_bytes())?;
    let sec_pk = match (alg, secondary_public_key_hex) {
        (SignatureAlgorithm::HybridEd25519MlDsa65, Some(raw)) => {
            Some(decode_hex(raw, ML_DSA_65_PK_BYTES)?)
        }
        (SignatureAlgorithm::HybridEd25519MlDsa65, None) => {
            return Err(Error::new(
                "signature_invalid",
                "hybrid bundle signature is missing secondary_public_key_hex",
            ));
        }
        (_, Some(_)) => {
            return Err(Error::new(
                "signature_invalid",
                "unexpected secondary_public_key_hex field",
            ));
        }
        (_, None) => None,
    };
    let computed_id = compute_key_id(alg, &pk, sec_pk.as_deref());
    if schema_version == 3 {
        let Some(recorded_id) = key_id else {
            return Err(Error::new(
                "signature_invalid",
                "v3 bundle signature requires key_id",
            ));
        };
        if !recorded_id.eq_ignore_ascii_case(&computed_id) {
            return Err(Error::new(
                "signature_invalid",
                "bundle signature key_id does not match public key",
            ));
        }
    } else if key_id.is_some() || historical_chain_sha256.is_some() {
        return Err(Error::new(
            "signature_invalid",
            "unexpected v3 fields in legacy bundle signature",
        ));
    }
    let msg = match schema_version {
        1 => {
            let mut legacy = Vec::with_capacity(BUNDLE_SIG_DOMAIN_V1.len() + bundle_bytes.len());
            legacy.extend_from_slice(BUNDLE_SIG_DOMAIN_V1);
            legacy.extend_from_slice(bundle_bytes);
            legacy
        }
        2 => bundle_sig_message_v2(signed_at_unix, bundle_bytes),
        3 => bundle_sig_message_v3(
            alg,
            &computed_id,
            signed_at_unix,
            historical_chain_sha256,
            bundle_bytes,
        ),
        _ => unreachable!(),
    };
    verify_owner_signature(
        alg,
        public_key_hex,
        secondary_public_key_hex,
        &msg,
        signature_hex,
        secondary_signature_hex,
    )?;
    Ok((alg, computed_id))
}

fn verify_historical_chain(
    entries: &[HistoricalBundleSignature],
    expected_bundle_id: &str,
    actual_sha256: &str,
    bundle_bytes: &[u8],
) -> Result<usize> {
    if entries.len() > MAX_HISTORICAL_SIGNATURES {
        return Err(Error::new(
            "signature_invalid",
            "historical signature chain exceeds maximum of 16 entries",
        ));
    }
    for (idx, entry) in entries.iter().enumerate() {
        if idx == 0 {
            if entry.historical_chain_sha256.is_some() {
                return Err(Error::new(
                    "signature_invalid",
                    "historical signature chain prefix is truncated",
                ));
            }
        } else {
            if entry.schema_version != 3 {
                return Err(Error::new(
                    "signature_invalid",
                    "chained historical signature entries after index 0 must be schema v3",
                ));
            }
            let expected_prefix = historical_chain_sha256(&entries[..idx])?;
            let matches = entry
                .historical_chain_sha256
                .as_deref()
                .is_some_and(|recorded| recorded.eq_ignore_ascii_case(&expected_prefix));
            if !matches {
                return Err(Error::new(
                    "signature_invalid",
                    "historical signature chain continuity check failed",
                ));
            }
        }
        verify_sig_record(
            entry.schema_version,
            &entry.algorithm,
            &entry.domain,
            entry.key_id.as_deref(),
            &entry.bundle_id,
            &entry.bundle_sha256,
            &entry.public_key_hex,
            entry.secondary_public_key_hex.as_deref(),
            &entry.signature_hex,
            entry.secondary_signature_hex.as_deref(),
            entry.signed_at_unix,
            entry.historical_chain_sha256.as_deref(),
            expected_bundle_id,
            actual_sha256,
            bundle_bytes,
        )?;
    }
    Ok(entries.len())
}

/// Sign one verified custody bundle manifest with an owner Ed25519 key.
/// Stores `.modelprepper-bundle.sig.json` beside `modelprepper-bundle.json`.
pub fn sign_bundle(
    config: &Config,
    plan_id: &str,
    key_path: &Path,
) -> Result<BundleSignatureReport> {
    sign_bundle_with_options(config, plan_id, key_path, false)
}

/// Sign or non-destructively renew one verified custody bundle manifest with an owner key.
/// When `renew` is true, preserves verified prior signatures in `historical_signatures`.
pub fn sign_bundle_with_options(
    config: &Config,
    plan_id: &str,
    key_path: &Path,
    renew: bool,
) -> Result<BundleSignatureReport> {
    let now = unix_now()?;
    let owner_key = load_owner_keypair(key_path)?;
    let alg = owner_key.algorithm();
    let key_id = owner_key.key_id().to_owned();
    let public_key_hex = owner_key.primary_public_key_hex().to_owned();
    let secondary_public_key_hex = owner_key.secondary_public_key_hex().map(str::to_owned);

    let catalog = open_catalog(config, false)?;
    let owner = identities(&catalog, config)?;
    let status = report(&catalog, config)?;
    let (volume_label, repo_id, revision, relative_dir, provenance, manifest): (
        String,
        String,
        String,
        String,
        String,
        String,
    ) = catalog
        .db
        .query_row(
            "SELECT volume_label, repo_id, resolved_revision, relative_dir, provenance, manifest FROM custody WHERE plan_id = ?1",
            [plan_id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            },
        )
        .optional()
        .map_err(db)?
        .ok_or_else(|| Error::new("plan_not_found", "no custody record found for this plan"))?;
    let vol = status
        .volumes
        .iter()
        .find(|v| v.label == volume_label && v.state == "mounted" && !v.read_only)
        .ok_or_else(|| {
            Error::new(
                "volume_unavailable",
                "custody volume must be mounted and writable",
            )
        })?;
    vol.require_identity(&owner.vault_id)?;
    let bundle_dir = validated_bundle_dir(&vol.path, &repo_id, &revision, &relative_dir)?;
    verify_copy_dir_with_manifest(
        &bundle_dir,
        plan_id,
        &repo_id,
        &revision,
        "custody",
        &provenance,
        Some(&manifest),
        true,
    )?;
    let bundle_bytes = seal::read_capped(&bundle_dir.join(seal::BUNDLE_NAME), seal::BUNDLE_CAP)?;
    let bundle_sha256 = hex(&Sha256::digest(&bundle_bytes));

    let final_path = bundle_dir.join(BUNDLE_SIG_NAME);
    let mut historical: Vec<HistoricalBundleSignature> = Vec::new();
    if renew {
        let existing = read_bundle_sig_file(&final_path)?;
        // Verify existing signature and any prior history before renewing.
        let prev_chain_ok = match (
            existing.historical_signatures.as_deref(),
            existing.historical_chain_sha256.as_deref(),
        ) {
            (None, None) => true,
            (Some(entries), Some(expected_hash)) => {
                historical_chain_sha256(entries)?.eq_ignore_ascii_case(expected_hash)
            }
            _ => false,
        };
        if !prev_chain_ok {
            return Err(Error::new(
                "signature_invalid",
                "existing historical signature chain does not match its digest",
            ));
        }
        verify_sig_record(
            existing.schema_version,
            &existing.algorithm,
            &existing.domain,
            existing.key_id.as_deref(),
            &existing.bundle_id,
            &existing.bundle_sha256,
            &existing.public_key_hex,
            existing.secondary_public_key_hex.as_deref(),
            &existing.signature_hex,
            existing.secondary_signature_hex.as_deref(),
            existing.signed_at_unix,
            existing.historical_chain_sha256.as_deref(),
            plan_id,
            &bundle_sha256,
            &bundle_bytes,
        )?;
        if let Some(entries) = existing.historical_signatures {
            verify_historical_chain(&entries, plan_id, &bundle_sha256, &bundle_bytes)?;
            historical.extend(entries);
        }
        if historical.len() >= MAX_HISTORICAL_SIGNATURES {
            return Err(Error::new(
                "signature_invalid",
                "historical signature chain reached maximum of 16 entries",
            ));
        }
        historical.push(HistoricalBundleSignature {
            schema_version: existing.schema_version,
            algorithm: existing.algorithm,
            domain: existing.domain,
            key_id: existing.key_id,
            bundle_id: existing.bundle_id,
            bundle_sha256: existing.bundle_sha256,
            public_key_hex: existing.public_key_hex,
            secondary_public_key_hex: existing.secondary_public_key_hex,
            signature_hex: existing.signature_hex,
            secondary_signature_hex: existing.secondary_signature_hex,
            signed_at_unix: existing.signed_at_unix,
            historical_chain_sha256: existing.historical_chain_sha256,
        });
    }

    let renewed_from_count = historical.len();
    let doc = if !renew && alg == SignatureAlgorithm::Ed25519 {
        let msg = bundle_sig_message_v2(now, &bundle_bytes);
        let (sig_hex, _) = owner_key.sign_message(&msg)?;
        BundleSignatureFile {
            schema_version: 2,
            algorithm: "ed25519".into(),
            domain: "modelprepper-bundle-sig-v2".into(),
            key_id: None,
            bundle_id: plan_id.to_owned(),
            bundle_sha256: bundle_sha256.clone(),
            public_key_hex: public_key_hex.clone(),
            secondary_public_key_hex: None,
            signature_hex: sig_hex,
            secondary_signature_hex: None,
            signed_at_unix: now,
            historical_chain_sha256: None,
            historical_signatures: None,
        }
    } else {
        let chain_sha256 = if historical.is_empty() {
            None
        } else {
            Some(historical_chain_sha256(&historical)?)
        };
        let msg = bundle_sig_message_v3(alg, &key_id, now, chain_sha256.as_deref(), &bundle_bytes);
        let (sig_hex, secondary_signature_hex) = owner_key.sign_message(&msg)?;
        BundleSignatureFile {
            schema_version: 3,
            algorithm: alg.as_str().into(),
            domain: "modelprepper-bundle-sig-v3".into(),
            key_id: Some(key_id.clone()),
            bundle_id: plan_id.to_owned(),
            bundle_sha256: bundle_sha256.clone(),
            public_key_hex: public_key_hex.clone(),
            secondary_public_key_hex,
            signature_hex: sig_hex,
            secondary_signature_hex,
            signed_at_unix: now,
            historical_chain_sha256: chain_sha256,
            historical_signatures: (!historical.is_empty()).then_some(historical),
        }
    };
    let mut encoded =
        serde_json::to_vec_pretty(&doc).map_err(|e| Error::new("output_failed", e.to_string()))?;
    encoded.push(b'\n');
    if encoded.len() as u64 > SIG_FILE_CAP {
        return Err(Error::new(
            "signature_invalid",
            "bundle signature exceeds 128 KiB limit",
        ));
    }

    let tmp_path = bundle_dir.join(BUNDLE_SIG_TMP);
    check_path(&tmp_path)?;
    check_path(&final_path)?;
    if tmp_path.exists() {
        fs::remove_file(&tmp_path).map_err(super::io)?;
    }
    let mut out = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_path)
        .map_err(super::io)?;
    out.write_all(&encoded).map_err(super::io)?;
    out.sync_all().map_err(super::io)?;
    drop(out);
    fs::rename(&tmp_path, &final_path).map_err(super::io)?;
    adoption::sync_dir(&bundle_dir)?;

    Ok(BundleSignatureReport {
        schema_version: 1,
        status: "signed",
        algorithm: alg.as_str(),
        key_id,
        plan_id: plan_id.to_owned(),
        volume_label,
        signature_path: final_path,
        bundle_sha256,
        public_key_hex,
        signed_at_unix: now,
        renewed_from_count,
        network_contact: false,
        transfer_authorized: false,
    })
}

/// Verify an owner signature over `modelprepper-bundle.json` completely offline.
pub fn verify_bundle_signature(
    bundle_dir: &Path,
    expected_public_key: Option<&str>,
) -> Result<BundleSignatureVerifyReport> {
    verify_bundle_signature_with_options(
        bundle_dir,
        expected_public_key,
        SignaturePolicy::AllowLegacy,
        None,
    )
}

/// Verify an owner signature over `modelprepper-bundle.json` offline under an explicit
/// policy and optional trust anchor set.
pub fn verify_bundle_signature_with_options(
    bundle_dir: &Path,
    expected_public_key: Option<&str>,
    policy: SignaturePolicy,
    trust_anchor_path: Option<&Path>,
) -> Result<BundleSignatureVerifyReport> {
    if let Some(expected) = expected_public_key {
        validate_expected_key_or_id_hex(expected)?;
    }
    let anchor = trust_anchor_path.map(load_trust_anchor).transpose()?;
    check_path(bundle_dir)?;
    let sig = read_bundle_sig_file(&bundle_dir.join(BUNDLE_SIG_NAME))?;
    let bundle_bytes = seal::read_capped(&bundle_dir.join(seal::BUNDLE_NAME), seal::BUNDLE_CAP)?;
    let bundle = seal::parse_published_bundle(&bundle_bytes)?;
    let actual_sha256 = hex(&Sha256::digest(&bundle_bytes));

    let hist_entries = sig.historical_signatures.as_deref().unwrap_or(&[]);
    if hist_entries.len() > MAX_HISTORICAL_SIGNATURES {
        return Err(Error::new(
            "signature_invalid",
            "historical signature chain exceeds maximum of 16 entries",
        ));
    }
    match (
        sig.historical_signatures.as_deref(),
        sig.historical_chain_sha256.as_deref(),
    ) {
        (None, None) => {}
        (Some(entries), Some(expected_hash)) => {
            if entries.is_empty()
                || !historical_chain_sha256(entries)?.eq_ignore_ascii_case(expected_hash)
            {
                return Err(Error::new(
                    "signature_invalid",
                    "historical signature chain does not match its digest",
                ));
            }
        }
        _ => {
            return Err(Error::new(
                "signature_invalid",
                "historical signature chain or digest is missing",
            ));
        }
    }

    let (alg, key_id) = verify_sig_record(
        sig.schema_version,
        &sig.algorithm,
        &sig.domain,
        sig.key_id.as_deref(),
        &sig.bundle_id,
        &sig.bundle_sha256,
        &sig.public_key_hex,
        sig.secondary_public_key_hex.as_deref(),
        &sig.signature_hex,
        sig.secondary_signature_hex.as_deref(),
        sig.signed_at_unix,
        sig.historical_chain_sha256.as_deref(),
        &bundle.bundle_id,
        &actual_sha256,
        &bundle_bytes,
    )?;

    let expected_key_matched = expected_public_key.map(|exp| {
        exp.eq_ignore_ascii_case(&sig.public_key_hex)
            || sig
                .secondary_public_key_hex
                .as_deref()
                .is_some_and(|sec| exp.eq_ignore_ascii_case(sec))
            || exp.eq_ignore_ascii_case(&key_id)
    });
    if expected_key_matched == Some(false) {
        return Err(Error::new(
            "signature_key_mismatch",
            "signature public key or key_id does not match --public-key",
        ));
    }

    let now = unix_now()?;
    let (effective_policy, trust_anchor_matched) = evaluate_policy_and_anchor(
        alg,
        &key_id,
        &sig.public_key_hex,
        sig.secondary_public_key_hex.as_deref(),
        sig.signed_at_unix,
        now,
        policy,
        anchor.as_ref(),
    )?;

    let historical_verified_count = verify_historical_chain(
        hist_entries,
        &bundle.bundle_id,
        &actual_sha256,
        &bundle_bytes,
    )?;

    Ok(BundleSignatureVerifyReport {
        schema_version: 1,
        ok: true,
        status: "verified",
        algorithm: alg.as_str().to_owned(),
        key_id,
        post_quantum_verified: alg.is_post_quantum(),
        classical_only: !alg.is_post_quantum(),
        policy: effective_policy.as_str(),
        historical_count: hist_entries.len(),
        historical_verified_count,
        trust_anchor_matched,
        bundle_dir: bundle_dir.to_path_buf(),
        bundle_id: bundle.bundle_id,
        bundle_sha256: actual_sha256,
        public_key_hex: sig.public_key_hex,
        signed_at_unix: sig.signed_at_unix,
        expected_key_matched,
        license_verified: false,
        network_contact: false,
        vault_mutated: false,
        transfer_authorized: false,
    })
}

/// Bounded offline structural inspector for OpenSSF Model Signing / Sigstore JSON bundles.
/// Never contacts Rekor/Fulcio or treats an unverified envelope as custody proof.
pub fn inspect_oms_envelope(path: &Path) -> Result<OmsInspectionReport> {
    if !path.is_absolute() {
        return Err(Error::new(
            "unsafe_path",
            "use an absolute path for --envelope",
        ));
    }
    check_path(path)?;
    let meta = fs::symlink_metadata(path)
        .map_err(|_| Error::new("oms_invalid", "OMS envelope file does not exist"))?;
    if is_link_or_reparse(&meta) || !meta.is_file() || meta.len() > OMS_FILE_CAP {
        return Err(Error::new(
            "oms_invalid",
            "OMS envelope must be a regular file within 2 MiB",
        ));
    }
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(super::io)?
        .take(OMS_FILE_CAP + 1)
        .read_to_end(&mut bytes)
        .map_err(super::io)?;
    if bytes.len() as u64 > OMS_FILE_CAP {
        return Err(Error::new(
            "oms_invalid",
            "OMS envelope exceeds 2 MiB limit",
        ));
    }
    let value: serde_json::Value = serde_json::from_slice(&bytes)
        .map_err(|_| Error::new("oms_invalid", "OMS envelope is not valid JSON"))?;
    let Some(obj) = value.as_object() else {
        return Err(Error::new(
            "oms_invalid",
            "OMS envelope root must be a JSON object",
        ));
    };
    let media_type = obj
        .get("mediaType")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);
    let has_verification_material = obj.get("verificationMaterial").is_some();
    let (envelope_kind, payload_type, has_signature) = if let Some(dsse) = obj
        .get("dsseEnvelope")
        .and_then(serde_json::Value::as_object)
    {
        let pt = dsse
            .get("payloadType")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        let sig = dsse
            .get("signatures")
            .and_then(serde_json::Value::as_array)
            .is_some_and(|a| !a.is_empty());
        ("dsse", pt, sig)
    } else if let Some(ms) = obj
        .get("messageSignature")
        .and_then(serde_json::Value::as_object)
    {
        let sig = ms
            .get("signature")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|s| !s.is_empty());
        ("message_signature", None, sig)
    } else {
        ("unknown", None, false)
    };
    let status = if has_signature && has_verification_material && envelope_kind != "unknown" {
        "parsed_unverified"
    } else {
        "incomplete"
    };
    Ok(OmsInspectionReport {
        schema_version: 1,
        status,
        path: path.to_path_buf(),
        media_type,
        envelope_kind,
        payload_type,
        has_verification_material,
        has_signature,
        cryptographically_verified: false,
        note: "Structural inspection only; Sigstore/TUF root trust verification is not performed offline here.",
        network_contact: false,
        vault_mutated: false,
        transfer_authorized: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ed25519_keygen_sign_verify_and_oms_inspection_cover_guards() {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let key_path = root.join("owner.key");
        let generated = keygen(&key_path).unwrap();
        assert_eq!(generated.status, "created");
        assert_eq!(generated.public_key_hex.len(), 64);
        assert!(!generated.transfer_authorized);
        // Existing key file and relative path are refused.
        assert_eq!(keygen(&key_path).unwrap_err().code, "output_exists");
        assert_eq!(
            keygen(Path::new("rel.key")).unwrap_err().code,
            "unsafe_path"
        );

        let primary = root.join("primary");
        let mut config = Config::default_for(root.join("catalog"), primary);
        config.storage.min_free_bytes = 1024;
        crate::vault::initialize(&config).unwrap();
        let src = root.join("src");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("model.bin"), b"weights").unwrap();
        let imported = crate::vault::import_baseline(
            &config,
            &src,
            "example/signed",
            "0123456789abcdef0123456789abcdef01234567",
            "primary",
        )
        .unwrap();

        // Missing signature fails cleanly.
        assert_eq!(
            verify_bundle_signature(&imported.path, None)
                .unwrap_err()
                .code,
            "signature_missing"
        );
        // Sign and verify with and without expected public key.
        let signed = sign_bundle(&config, &imported.plan_id, &key_path).unwrap();
        assert_eq!(signed.status, "signed");
        assert!(signed.signature_path.is_file());
        let verified =
            verify_bundle_signature(&imported.path, Some(&generated.public_key_hex)).unwrap();
        assert!(verified.ok);
        assert_eq!(verified.expected_key_matched, Some(true));
        assert!(!verified.license_verified);
        assert!(verify_bundle_signature(&imported.path, None).unwrap().ok);

        // Wrong expected public key fails.
        assert_eq!(
            verify_bundle_signature(&imported.path, Some(&"0".repeat(64)))
                .unwrap_err()
                .code,
            "signature_key_mismatch"
        );
        // Tampered manifest fails signature verification.
        let manifest_path = imported.path.join(seal::BUNDLE_NAME);
        let orig_manifest = fs::read(&manifest_path).unwrap();
        fs::write(
            &manifest_path,
            format!("{}\n", String::from_utf8_lossy(&orig_manifest)),
        )
        .unwrap();
        assert_eq!(
            verify_bundle_signature(&imported.path, None)
                .unwrap_err()
                .code,
            "signature_invalid"
        );
        fs::write(&manifest_path, &orig_manifest).unwrap();

        // Bad key file and hex validation.
        let bad_key = root.join("bad.key");
        fs::write(&bad_key, b"{}").unwrap();
        assert_eq!(
            load_ed25519_keypair(&bad_key).unwrap_err().code,
            "invalid_key_file"
        );
        assert_eq!(
            load_ed25519_keypair(Path::new("rel.key")).unwrap_err().code,
            "unsafe_path"
        );
        assert_eq!(
            load_ed25519_keypair(&root.join("missing.key"))
                .unwrap_err()
                .code,
            "key_not_found"
        );
        assert_eq!(
            verify_ed25519(&generated.public_key_hex, b"m", &"0".repeat(128))
                .unwrap_err()
                .code,
            "signature_invalid"
        );
        // Missing plan fails.
        assert_eq!(
            sign_bundle(&config, &"0".repeat(64), &key_path)
                .unwrap_err()
                .code,
            "plan_not_found"
        );

        // Render helpers smoke check.
        assert!(crate::present::render_keygen(&generated, 80).contains("created"));
        assert!(crate::present::render_bundle_sign(&signed, 80).contains("signed"));
        assert!(crate::present::render_bundle_verify_sig(&verified, 80).contains("verified"));

        // OMS structural envelope inspection (DSSE, messageSignature, unknown, malformed).
        let dsse_path = root.join("model.dsse.sig");
        fs::write(
            &dsse_path,
            serde_json::to_vec(&serde_json::json!({
                "mediaType": "application/vnd.dev.sigstore.bundle.v0.3+json",
                "verificationMaterial": {"certificate": {}},
                "dsseEnvelope": {"payloadType": "application/vnd.in-toto+json", "signatures": [{"sig": "abc"}]}
            }))
            .unwrap(),
        )
        .unwrap();
        let dsse = inspect_oms_envelope(&dsse_path).unwrap();
        assert_eq!(dsse.status, "parsed_unverified");
        assert_eq!(dsse.envelope_kind, "dsse");
        assert!(!dsse.cryptographically_verified);
        assert!(crate::present::render_oms_inspection(&dsse, 80).contains("parsed_unverified"));

        let ms_path = root.join("model.ms.sig");
        fs::write(
            &ms_path,
            serde_json::to_vec(&serde_json::json!({
                "verificationMaterial": {},
                "messageSignature": {"signature": "xyz"}
            }))
            .unwrap(),
        )
        .unwrap();
        assert_eq!(
            inspect_oms_envelope(&ms_path).unwrap().envelope_kind,
            "message_signature"
        );

        let unk_path = root.join("unknown.sig");
        fs::write(&unk_path, b"{}").unwrap();
        assert_eq!(
            inspect_oms_envelope(&unk_path).unwrap().status,
            "incomplete"
        );

        let bad_oms = root.join("bad.sig");
        fs::write(&bad_oms, b"[]").unwrap();
        assert_eq!(
            inspect_oms_envelope(&bad_oms).unwrap_err().code,
            "oms_invalid"
        );
        assert_eq!(
            inspect_oms_envelope(Path::new("rel.sig")).unwrap_err().code,
            "unsafe_path"
        );
        assert_eq!(
            inspect_oms_envelope(&root.join("missing.sig"))
                .unwrap_err()
                .code,
            "oms_invalid"
        );
        let malformed_oms = root.join("malformed.sig");
        fs::write(&malformed_oms, b"{bad").unwrap();
        assert_eq!(
            inspect_oms_envelope(&malformed_oms).unwrap_err().code,
            "oms_invalid"
        );
        let wrong_schema_key = root.join("wrong-schema.key");
        fs::write(
            &wrong_schema_key,
            serde_json::to_vec(&serde_json::json!({
                "schema_version": 2,
                "algorithm": "ed25519",
                "seed_hex": "0".repeat(64),
                "public_key_hex": "0".repeat(64)
            }))
            .unwrap(),
        )
        .unwrap();
        assert_eq!(
            load_ed25519_keypair(&wrong_schema_key).unwrap_err().code,
            "invalid_key_file"
        );
        let mismatch_key = root.join("mismatch.key");
        fs::write(
            &mismatch_key,
            serde_json::to_vec(&serde_json::json!({
                "schema_version": 1,
                "algorithm": "ed25519",
                "seed_hex": "1".repeat(64),
                "public_key_hex": "2".repeat(64)
            }))
            .unwrap(),
        )
        .unwrap();
        assert_eq!(
            load_ed25519_keypair(&mismatch_key).unwrap_err().code,
            "invalid_key_file"
        );
        let stale_tmp = imported.path.join(BUNDLE_SIG_TMP);
        fs::write(&stale_tmp, b"stale").unwrap();
        assert_eq!(
            sign_bundle(&config, &imported.plan_id, &key_path)
                .unwrap()
                .status,
            "signed"
        );
        assert!(!stale_tmp.exists());
        let sig_path = imported.path.join(BUNDLE_SIG_NAME);
        // v2 signatures bind signed_at_unix; mutating the timestamp invalidates verification.
        let mut v2_doc: serde_json::Value =
            serde_json::from_slice(&fs::read(&sig_path).unwrap()).unwrap();
        assert_eq!(v2_doc["schema_version"], 2);
        assert_eq!(v2_doc["domain"], "modelprepper-bundle-sig-v2");
        v2_doc["signed_at_unix"] =
            serde_json::json!(v2_doc["signed_at_unix"].as_u64().unwrap() + 1);
        fs::write(&sig_path, serde_json::to_vec(&v2_doc).unwrap()).unwrap();
        assert_eq!(
            verify_bundle_signature(&imported.path, None)
                .unwrap_err()
                .code,
            "signature_invalid"
        );
        // Legacy v1 bundle signatures remain accepted for backwards compatibility.
        let bundle_bytes =
            seal::read_capped(&imported.path.join(seal::BUNDLE_NAME), seal::BUNDLE_CAP).unwrap();
        let (kp, pk_hex) = load_ed25519_keypair(&key_path).unwrap();
        let mut legacy_msg = Vec::with_capacity(BUNDLE_SIG_DOMAIN_V1.len() + bundle_bytes.len());
        legacy_msg.extend_from_slice(BUNDLE_SIG_DOMAIN_V1);
        legacy_msg.extend_from_slice(&bundle_bytes);
        let legacy_sig = hex(kp.sign(&legacy_msg).as_ref());
        fs::write(
            &sig_path,
            serde_json::to_vec(&serde_json::json!({
                "schema_version": 1,
                "algorithm": "ed25519",
                "domain": "modelprepper-bundle-sig-v1",
                "bundle_id": imported.plan_id,
                "bundle_sha256": hex(&Sha256::digest(&bundle_bytes)),
                "public_key_hex": pk_hex,
                "signature_hex": legacy_sig,
                "signed_at_unix": 1234
            }))
            .unwrap(),
        )
        .unwrap();
        assert!(
            verify_bundle_signature(&imported.path, Some(&pk_hex))
                .unwrap()
                .ok
        );
        fs::write(&sig_path, b"not-json").unwrap();
        assert_eq!(
            verify_bundle_signature(&imported.path, None)
                .unwrap_err()
                .code,
            "signature_invalid"
        );
        fs::write(
            &sig_path,
            serde_json::to_vec(&serde_json::json!({
                "schema_version": 1,
                "algorithm": "ed25519",
                "domain": "wrong-domain",
                "bundle_id": imported.plan_id,
                "bundle_sha256": "0".repeat(64),
                "public_key_hex": generated.public_key_hex,
                "signature_hex": "0".repeat(128),
                "signed_at_unix": 1
            }))
            .unwrap(),
        )
        .unwrap();
        assert_eq!(
            verify_bundle_signature(&imported.path, None)
                .unwrap_err()
                .code,
            "signature_invalid"
        );
        assert!(
            crate::present::render_oms_inspection(&inspect_oms_envelope(&unk_path).unwrap(), 80)
                .contains("incomplete")
        );
        // Verify schema_version, algorithm, bundle_id mismatch, oversized sig, and OMS variants.
        for (sv, alg, dom, bid) in [
            (
                2,
                "ed25519",
                "modelprepper-bundle-sig-v1",
                imported.plan_id.as_str(),
            ),
            (
                1,
                "rsa",
                "modelprepper-bundle-sig-v1",
                imported.plan_id.as_str(),
            ),
            (1, "ed25519", "modelprepper-bundle-sig-v1", "f"),
        ] {
            fs::write(
                &sig_path,
                serde_json::to_vec(&serde_json::json!({
                    "schema_version": sv,
                    "algorithm": alg,
                    "domain": dom,
                    "bundle_id": bid,
                    "bundle_sha256": "0".repeat(64),
                    "public_key_hex": generated.public_key_hex,
                    "signature_hex": "0".repeat(128),
                    "signed_at_unix": 1
                }))
                .unwrap(),
            )
            .unwrap();
            assert_eq!(
                verify_bundle_signature(&imported.path, None)
                    .unwrap_err()
                    .code,
                "signature_invalid"
            );
        }
        fs::write(&sig_path, vec![b'x'; (SIG_FILE_CAP + 1) as usize]).unwrap();
        assert_eq!(
            verify_bundle_signature(&imported.path, None)
                .unwrap_err()
                .code,
            "signature_invalid"
        );
        let oms_empty_dsse = root.join("empty-dsse.sig");
        fs::write(
            &oms_empty_dsse,
            br#"{"verificationMaterial":{},"dsseEnvelope":{"signatures":[]}}"#,
        )
        .unwrap();
        assert!(!inspect_oms_envelope(&oms_empty_dsse).unwrap().has_signature);
        let oms_empty_ms = root.join("empty-ms.sig");
        fs::write(
            &oms_empty_ms,
            br#"{"verificationMaterial":{},"messageSignature":{"signature":""}}"#,
        )
        .unwrap();
        assert!(!inspect_oms_envelope(&oms_empty_ms).unwrap().has_signature);
        let oms_huge = root.join("huge.sig");
        fs::write(&oms_huge, vec![b' '; (OMS_FILE_CAP + 1) as usize]).unwrap();
        assert_eq!(
            inspect_oms_envelope(&oms_huge).unwrap_err().code,
            "oms_invalid"
        );
        // Oversized key file, directory/symlink guards, incomplete OMS, and invalid hex.
        let huge_key = root.join("huge.key");
        fs::write(&huge_key, vec![b' '; (KEY_FILE_CAP + 1) as usize]).unwrap();
        assert_eq!(
            load_ed25519_keypair(&huge_key).unwrap_err().code,
            "invalid_key_file"
        );
        let guard_dir = root.join("guard-dir");
        fs::create_dir_all(&guard_dir).unwrap();
        assert_eq!(
            load_ed25519_keypair(&guard_dir).unwrap_err().code,
            "invalid_key_file"
        );
        assert_eq!(
            inspect_oms_envelope(&guard_dir).unwrap_err().code,
            "oms_invalid"
        );
        fs::remove_file(&sig_path).unwrap();
        fs::create_dir_all(&sig_path).unwrap();
        assert_eq!(
            verify_bundle_signature(&imported.path, None)
                .unwrap_err()
                .code,
            "signature_invalid"
        );
        fs::remove_dir(&sig_path).unwrap();
        #[cfg(unix)]
        {
            let key_link = root.join("key-link.json");
            std::os::unix::fs::symlink(&key_path, &key_link).unwrap();
            assert_eq!(
                load_ed25519_keypair(&key_link).unwrap_err().code,
                "unsafe_vault_path"
            );
            let oms_link = root.join("oms-link.sig");
            std::os::unix::fs::symlink(&oms_empty_dsse, &oms_link).unwrap();
            assert_eq!(
                inspect_oms_envelope(&oms_link).unwrap_err().code,
                "unsafe_vault_path"
            );
            std::os::unix::fs::symlink(&oms_empty_dsse, &sig_path).unwrap();
            assert_eq!(
                verify_bundle_signature(&imported.path, None)
                    .unwrap_err()
                    .code,
                "unsafe_vault_path"
            );
            fs::remove_file(&sig_path).unwrap();
        }
        let oms_no_vm = root.join("no-vm.sig");
        fs::write(&oms_no_vm, br#"{"dsseEnvelope":{"signatures":[{}]}}"#).unwrap();
        let no_vm_rep = inspect_oms_envelope(&oms_no_vm).unwrap();
        assert!(no_vm_rep.has_signature);
        assert!(!no_vm_rep.has_verification_material);
        assert_eq!(no_vm_rep.status, "incomplete");
        let oms_no_sig = root.join("no-sig.sig");
        fs::write(
            &oms_no_sig,
            br#"{"verificationMaterial":{},"messageSignature":{}}"#,
        )
        .unwrap();
        assert!(!inspect_oms_envelope(&oms_no_sig).unwrap().has_signature);
        assert!(decode_hex("zz", 1).is_err());
    }

    #[test]
    fn pq_and_hybrid_bundle_signing_renewal_policy_and_trust_anchors() {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        assert_eq!(
            SignatureAlgorithm::parse("bogus").unwrap_err().code,
            "unsupported_algorithm"
        );
        assert_eq!(
            SignaturePolicy::parse("bogus").unwrap_err().code,
            "signature_policy_rejected"
        );
        assert_eq!(
            SignaturePolicy::AllowLegacy.strictest(SignaturePolicy::PqRequired),
            SignaturePolicy::PqRequired
        );
        assert_eq!(
            SignaturePolicy::PqRequired.strictest(SignaturePolicy::HybridRequired),
            SignaturePolicy::HybridRequired
        );

        let ed_key = root.join("owner-ed.key");
        let pq_key = root.join("owner-pq.key");
        let hyb_key = root.join("owner-hyb.key");
        let ed_gen = keygen_with_algorithm(&ed_key, SignatureAlgorithm::Ed25519).unwrap();
        let pq_gen = keygen_with_algorithm(&pq_key, SignatureAlgorithm::MlDsa65).unwrap();
        let hyb_gen =
            keygen_with_algorithm(&hyb_key, SignatureAlgorithm::HybridEd25519MlDsa65).unwrap();
        assert_eq!(pq_gen.algorithm, "ml-dsa-65");
        assert_eq!(pq_gen.public_key_hex.len(), ML_DSA_65_PK_BYTES * 2);
        assert_eq!(hyb_gen.algorithm, "hybrid-ed25519-ml-dsa-65");
        assert!(hyb_gen.secondary_public_key_hex.is_some());
        assert!(crate::present::render_keygen(&hyb_gen, 80).contains("hybrid-ed25519-ml-dsa-65"));

        // Corrupt key_id / seed mismatch checks on schema-2 keys.
        let mut bad_pq_key: serde_json::Value =
            serde_json::from_slice(&fs::read(&pq_key).unwrap()).unwrap();
        bad_pq_key["key_id"] = serde_json::json!("0".repeat(64));
        let bad_pq_path = root.join("bad-pq.key");
        fs::write(&bad_pq_path, serde_json::to_vec(&bad_pq_key).unwrap()).unwrap();
        assert_eq!(
            load_owner_keypair(&bad_pq_path).err().unwrap().code,
            "invalid_key_file"
        );
        let mut bad_hyb_key: serde_json::Value =
            serde_json::from_slice(&fs::read(&hyb_key).unwrap()).unwrap();
        bad_hyb_key["key_id"] = serde_json::json!("0".repeat(64));
        let bad_hyb_path = root.join("bad-hyb.key");
        fs::write(&bad_hyb_path, serde_json::to_vec(&bad_hyb_key).unwrap()).unwrap();
        assert_eq!(
            load_owner_keypair(&bad_hyb_path).err().unwrap().code,
            "invalid_key_file"
        );

        // Set up a tiny offline vault and sealed baseline bundle.
        let mut config = Config::default_for(root.join("catalog"), root.join("primary"));
        config.storage.min_free_bytes = 1024;
        crate::vault::initialize(&config).unwrap();
        let src = root.join("src");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("model.bin"), b"weights").unwrap();
        let imported = crate::vault::import_baseline(
            &config,
            &src,
            "example/pq-signed",
            "0123456789abcdef0123456789abcdef01234567",
            "primary",
        )
        .unwrap();

        // 1. Classical v2 Ed25519 verifies under AllowLegacy, rejected under PQ/Hybrid policy.
        sign_bundle(&config, &imported.plan_id, &ed_key).unwrap();
        let legacy_rep = verify_bundle_signature(&imported.path, Some(&ed_gen.key_id)).unwrap();
        assert!(legacy_rep.classical_only);
        assert!(!legacy_rep.post_quantum_verified);
        assert_eq!(
            verify_bundle_signature_with_options(
                &imported.path,
                None,
                SignaturePolicy::PqRequired,
                None,
            )
            .unwrap_err()
            .code,
            "signature_policy_rejected"
        );
        assert_eq!(
            verify_bundle_signature_with_options(
                &imported.path,
                None,
                SignaturePolicy::HybridRequired,
                None,
            )
            .unwrap_err()
            .code,
            "signature_policy_rejected"
        );

        // 2. ML-DSA-65 standalone signs v3 and passes PqRequired, fails HybridRequired.
        let pq_sig = sign_bundle_with_options(&config, &imported.plan_id, &pq_key, false).unwrap();
        assert_eq!(pq_sig.algorithm, "ml-dsa-65");
        assert!(
            verify_bundle_signature_with_options(
                &imported.path,
                Some(&pq_gen.key_id),
                SignaturePolicy::PqRequired,
                None,
            )
            .unwrap()
            .post_quantum_verified
        );
        assert_eq!(
            verify_bundle_signature_with_options(
                &imported.path,
                None,
                SignaturePolicy::HybridRequired,
                None,
            )
            .unwrap_err()
            .code,
            "signature_policy_rejected"
        );

        // 3. Re-sign classical v2, then non-destructively renew to hybrid v3.
        sign_bundle(&config, &imported.plan_id, &ed_key).unwrap();
        let renewed = sign_bundle_with_options(&config, &imported.plan_id, &hyb_key, true).unwrap();
        assert_eq!(renewed.algorithm, "hybrid-ed25519-ml-dsa-65");
        assert_eq!(renewed.renewed_from_count, 1);
        assert!(crate::present::render_bundle_sign(&renewed, 80).contains("renewed from"));
        assert!(!imported.path.join("owner-hyb.key").exists());

        // Trust anchor revokes legacy Ed25519 key while trusting active hybrid key.
        let anchor_path = root.join("trust-anchor.json");
        let now = unix_now().unwrap();
        let anchor_doc = serde_json::json!({
            "schema_version": 1,
            "policy": "pq-required",
            "classical_deprecation_unix": now.saturating_sub(10),
            "keys": [
                {
                    "key_id": ed_gen.key_id,
                    "algorithm": "ed25519",
                    "public_key_hex": ed_gen.public_key_hex,
                    "status": "revoked",
                    "label": "retired-classical"
                },
                {
                    "key_id": hyb_gen.key_id,
                    "algorithm": "hybrid-ed25519-ml-dsa-65",
                    "public_key_hex": hyb_gen.public_key_hex,
                    "secondary_public_key_hex": hyb_gen.secondary_public_key_hex,
                    "status": "active",
                    "not_after_unix": now + 86400,
                    "label": "primary-hybrid"
                },
                {
                    "key_id": pq_gen.key_id,
                    "algorithm": "ml-dsa-65",
                    "public_key_hex": pq_gen.public_key_hex,
                    "status": "active"
                }
            ]
        });
        fs::write(&anchor_path, serde_json::to_vec(&anchor_doc).unwrap()).unwrap();

        let hyb_ok = verify_bundle_signature_with_options(
            &imported.path,
            Some(&hyb_gen.key_id),
            SignaturePolicy::AllowLegacy,
            Some(&anchor_path),
        )
        .unwrap();
        assert!(hyb_ok.post_quantum_verified);
        assert!(!hyb_ok.classical_only);
        assert_eq!(hyb_ok.policy, "pq-required");
        assert_eq!(hyb_ok.trust_anchor_matched, Some(true));
        assert_eq!(hyb_ok.historical_count, 1);
        assert_eq!(hyb_ok.historical_verified_count, 1);
        assert!(crate::present::render_bundle_verify_sig(&hyb_ok, 80).contains("1/1 verified"));

        // Verify tampering checks: stripped secondary half, flipped classical half, flipped PQ half, stripped history.
        let sig_path = imported.path.join(BUNDLE_SIG_NAME);
        let good_raw = fs::read(&sig_path).unwrap();
        let good_doc: serde_json::Value = serde_json::from_slice(&good_raw).unwrap();

        let mut stripped_sec = good_doc.clone();
        stripped_sec
            .as_object_mut()
            .unwrap()
            .remove("secondary_signature_hex");
        fs::write(&sig_path, serde_json::to_vec(&stripped_sec).unwrap()).unwrap();
        assert_eq!(
            verify_bundle_signature(&imported.path, None)
                .unwrap_err()
                .code,
            "signature_invalid"
        );

        let mut stripped_hist = good_doc.clone();
        stripped_hist
            .as_object_mut()
            .unwrap()
            .remove("historical_signatures");
        fs::write(&sig_path, serde_json::to_vec(&stripped_hist).unwrap()).unwrap();
        assert_eq!(
            verify_bundle_signature(&imported.path, None)
                .unwrap_err()
                .code,
            "signature_invalid"
        );

        let mut bad_ed = good_doc.clone();
        let mut ed_sig = bad_ed["signature_hex"].as_str().unwrap().to_owned();
        let flip = if ed_sig.starts_with('0') { '1' } else { '0' };
        ed_sig.replace_range(0..1, &flip.to_string());
        bad_ed["signature_hex"] = serde_json::json!(ed_sig);
        fs::write(&sig_path, serde_json::to_vec(&bad_ed).unwrap()).unwrap();
        assert_eq!(
            verify_bundle_signature(&imported.path, None)
                .unwrap_err()
                .code,
            "signature_invalid"
        );

        let mut bad_pq = good_doc.clone();
        let mut pq_sig_hex = bad_pq["secondary_signature_hex"]
            .as_str()
            .unwrap()
            .to_owned();
        let flip_pq = if pq_sig_hex.starts_with('0') {
            '1'
        } else {
            '0'
        };
        pq_sig_hex.replace_range(0..1, &flip_pq.to_string());
        bad_pq["secondary_signature_hex"] = serde_json::json!(pq_sig_hex);
        fs::write(&sig_path, serde_json::to_vec(&bad_pq).unwrap()).unwrap();
        assert_eq!(
            verify_bundle_signature(&imported.path, None)
                .unwrap_err()
                .code,
            "signature_invalid"
        );
        fs::write(&sig_path, &good_raw).unwrap();

        // Revoked active key, expired key, and classical deprecation cutoff.
        let mut revoked_anchor = anchor_doc.clone();
        revoked_anchor["keys"][1]["status"] = serde_json::json!("revoked");
        let revoked_path = root.join("revoked-anchor.json");
        fs::write(&revoked_path, serde_json::to_vec(&revoked_anchor).unwrap()).unwrap();
        assert_eq!(
            verify_bundle_signature_with_options(
                &imported.path,
                None,
                SignaturePolicy::AllowLegacy,
                Some(&revoked_path),
            )
            .unwrap_err()
            .code,
            "signature_key_revoked"
        );

        let mut expired_anchor = anchor_doc.clone();
        expired_anchor["keys"][1]["not_after_unix"] = serde_json::json!(1);
        let expired_path = root.join("expired-anchor.json");
        fs::write(&expired_path, serde_json::to_vec(&expired_anchor).unwrap()).unwrap();
        assert_eq!(
            verify_bundle_signature_with_options(
                &imported.path,
                None,
                SignaturePolicy::AllowLegacy,
                Some(&expired_path),
            )
            .unwrap_err()
            .code,
            "signature_policy_rejected"
        );

        // Classical past classical_deprecation_unix is rejected even under allow-legacy.
        sign_bundle(&config, &imported.plan_id, &ed_key).unwrap();
        let mut dep_anchor = serde_json::json!({
            "schema_version": 1,
            "policy": "allow-legacy",
            "classical_deprecation_unix": now.saturating_sub(1),
            "keys": [{
                "key_id": ed_gen.key_id,
                "algorithm": "ed25519",
                "public_key_hex": ed_gen.public_key_hex,
                "status": "active"
            }]
        });
        let dep_path = root.join("dep-anchor.json");
        fs::write(&dep_path, serde_json::to_vec(&dep_anchor).unwrap()).unwrap();
        assert_eq!(
            verify_bundle_signature_with_options(
                &imported.path,
                None,
                SignaturePolicy::AllowLegacy,
                Some(&dep_path),
            )
            .unwrap_err()
            .code,
            "signature_policy_rejected"
        );

        // Invalid trust anchors fail closed.
        assert_eq!(
            load_trust_anchor(Path::new("rel.json")).unwrap_err().code,
            "unsafe_path"
        );
        dep_anchor["schema_version"] = serde_json::json!(2);
        let bad_anchor = root.join("bad-anchor.json");
        fs::write(&bad_anchor, serde_json::to_vec(&dep_anchor).unwrap()).unwrap();
        assert_eq!(
            load_trust_anchor(&bad_anchor).unwrap_err().code,
            "invalid_trust_anchor"
        );
        let dup_anchor = root.join("dup-anchor.json");
        fs::write(
            &dup_anchor,
            serde_json::to_vec(&serde_json::json!({
                "schema_version": 1,
                "keys": [
                    anchor_doc["keys"][2].clone(),
                    anchor_doc["keys"][2].clone()
                ]
            }))
            .unwrap(),
        )
        .unwrap();
        assert_eq!(
            load_trust_anchor(&dup_anchor).unwrap_err().code,
            "invalid_trust_anchor"
        );
        let missing_sec_anchor = root.join("missing-sec.json");
        let mut ms = anchor_doc["keys"][1].clone();
        ms.as_object_mut()
            .unwrap()
            .remove("secondary_public_key_hex");
        fs::write(
            &missing_sec_anchor,
            serde_json::to_vec(&serde_json::json!({"schema_version": 1, "keys": [ms]})).unwrap(),
        )
        .unwrap();
        assert_eq!(
            load_trust_anchor(&missing_sec_anchor).unwrap_err().code,
            "invalid_trust_anchor"
        );
    }

    #[test]
    fn pq_security_guards_and_chained_renewal() {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();

        let ed_key = root.join("ed.key");
        let pq_key = root.join("pq.key");
        let hyb_key = root.join("hyb.key");
        let ed_gen = keygen_with_algorithm(&ed_key, SignatureAlgorithm::Ed25519).unwrap();
        let pq_gen = keygen_with_algorithm(&pq_key, SignatureAlgorithm::MlDsa65).unwrap();
        let hyb_gen =
            keygen_with_algorithm(&hyb_key, SignatureAlgorithm::HybridEd25519MlDsa65).unwrap();

        // Unexpected secondary fields rejected on single-algorithm verify.
        assert_eq!(
            verify_owner_signature(
                SignatureAlgorithm::Ed25519,
                &ed_gen.public_key_hex,
                Some(&pq_gen.public_key_hex),
                b"msg",
                &"0".repeat(128),
                None,
            )
            .unwrap_err()
            .code,
            "signature_invalid"
        );
        assert_eq!(
            verify_owner_signature(
                SignatureAlgorithm::MlDsa65,
                &pq_gen.public_key_hex,
                None,
                b"msg",
                &"0".repeat(ML_DSA_65_SIG_BYTES * 2),
                Some("00"),
            )
            .unwrap_err()
            .code,
            "signature_invalid"
        );

        // Trust anchor negative cases: missing, bad policy, empty, bad key_id, bad status, extra sec, dir, oversized.
        assert_eq!(
            load_trust_anchor(&root.join("missing.json"))
                .unwrap_err()
                .code,
            "invalid_trust_anchor"
        );
        let anchor_dir = root.join("anchor-dir");
        fs::create_dir_all(&anchor_dir).unwrap();
        assert_eq!(
            load_trust_anchor(&anchor_dir).unwrap_err().code,
            "invalid_trust_anchor"
        );
        let huge_anchor = root.join("huge-anchor.json");
        fs::write(&huge_anchor, vec![b' '; (TRUST_ANCHOR_CAP + 1) as usize]).unwrap();
        assert_eq!(
            load_trust_anchor(&huge_anchor).unwrap_err().code,
            "invalid_trust_anchor"
        );
        for bad in [
            serde_json::json!({"schema_version": 1, "policy": "bad", "keys": []}),
            serde_json::json!({"schema_version": 1, "keys": []}),
            serde_json::json!({"schema_version": 1, "keys": [{
                "key_id": "0".repeat(64),
                "algorithm": "ml-dsa-65",
                "public_key_hex": pq_gen.public_key_hex,
                "status": "active"
            }]}),
            serde_json::json!({"schema_version": 1, "keys": [{
                "key_id": pq_gen.key_id,
                "algorithm": "ml-dsa-65",
                "public_key_hex": pq_gen.public_key_hex,
                "secondary_public_key_hex": "00",
                "status": "active"
            }]}),
            serde_json::json!({"schema_version": 1, "keys": [{
                "key_id": pq_gen.key_id,
                "algorithm": "ml-dsa-65",
                "public_key_hex": pq_gen.public_key_hex,
                "status": "unknown"
            }]}),
        ] {
            let p = root.join("bad-case.json");
            fs::write(&p, serde_json::to_vec(&bad).unwrap()).unwrap();
            assert_eq!(
                load_trust_anchor(&p).unwrap_err().code,
                "invalid_trust_anchor",
                "expected invalid_trust_anchor for {bad}"
            );
        }

        // Policy/anchor checks: unknown key_id and algorithm mismatch downgrade attempt.
        let pq_anchor = TrustAnchorSet {
            schema_version: 1,
            policy: Some("allow-legacy".into()),
            classical_deprecation_unix: None,
            keys: vec![TrustAnchorKey {
                key_id: pq_gen.key_id.clone(),
                algorithm: "ml-dsa-65".into(),
                public_key_hex: pq_gen.public_key_hex.clone(),
                secondary_public_key_hex: None,
                status: "active".into(),
                not_after_unix: None,
                label: None,
            }],
        };
        assert_eq!(
            evaluate_policy_and_anchor(
                SignatureAlgorithm::Ed25519,
                &ed_gen.key_id,
                &ed_gen.public_key_hex,
                None,
                100,
                100,
                SignaturePolicy::AllowLegacy,
                Some(&pq_anchor),
            )
            .unwrap_err()
            .code,
            "signature_key_mismatch"
        );
        assert_eq!(
            evaluate_policy_and_anchor(
                SignatureAlgorithm::Ed25519,
                &pq_gen.key_id,
                &pq_gen.public_key_hex,
                None,
                100,
                100,
                SignaturePolicy::AllowLegacy,
                Some(&pq_anchor),
            )
            .unwrap_err()
            .code,
            "signature_policy_rejected"
        );

        // Chained renewal: Ed25519 v2 -> hybrid v3 -> ML-DSA-65 v3 (2 historical entries preserved).
        let mut config = Config::default_for(root.join("catalog"), root.join("primary"));
        config.storage.min_free_bytes = 1024;
        crate::vault::initialize(&config).unwrap();
        let src = root.join("src");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("model.bin"), b"weights").unwrap();
        let imported = crate::vault::import_baseline(
            &config,
            &src,
            "example/chain",
            "0123456789abcdef0123456789abcdef01234567",
            "primary",
        )
        .unwrap();
        sign_bundle(&config, &imported.plan_id, &ed_key).unwrap();
        let r1 = sign_bundle_with_options(&config, &imported.plan_id, &hyb_key, true).unwrap();
        assert_eq!(r1.renewed_from_count, 1);
        let r2 = sign_bundle_with_options(&config, &imported.plan_id, &pq_key, true).unwrap();
        assert_eq!(r2.renewed_from_count, 2);
        let v = verify_bundle_signature_with_options(
            &imported.path,
            Some(&pq_gen.key_id),
            SignaturePolicy::PqRequired,
            None,
        )
        .unwrap();
        assert_eq!(v.historical_count, 2);
        assert_eq!(v.historical_verified_count, 2);

        // v3 missing key_id, mismatched key_id, and unexpected v3 fields in v2 rejected.
        let sig_path = imported.path.join(BUNDLE_SIG_NAME);
        let mut doc: serde_json::Value =
            serde_json::from_slice(&fs::read(&sig_path).unwrap()).unwrap();
        let saved = doc.clone();
        doc.as_object_mut().unwrap().remove("key_id");
        fs::write(&sig_path, serde_json::to_vec(&doc).unwrap()).unwrap();
        assert_eq!(
            verify_bundle_signature(&imported.path, None)
                .unwrap_err()
                .code,
            "signature_invalid"
        );
        let mut wrong_kid = saved.clone();
        wrong_kid["key_id"] = serde_json::json!("0".repeat(64));
        fs::write(&sig_path, serde_json::to_vec(&wrong_kid).unwrap()).unwrap();
        assert_eq!(
            verify_bundle_signature(&imported.path, None)
                .unwrap_err()
                .code,
            "signature_invalid"
        );
        let mut extra_sec = saved.clone();
        extra_sec["secondary_public_key_hex"] = serde_json::json!(hyb_gen.secondary_public_key_hex);
        fs::write(&sig_path, serde_json::to_vec(&extra_sec).unwrap()).unwrap();
        assert_eq!(
            verify_bundle_signature(&imported.path, None)
                .unwrap_err()
                .code,
            "signature_invalid"
        );

        // Full 3904-hex ML-DSA-65 public key pinning works for standalone and hybrid keys.
        fs::write(&sig_path, serde_json::to_vec(&saved).unwrap()).unwrap();
        assert_eq!(
            verify_bundle_signature_with_options(
                &imported.path,
                Some(&pq_gen.public_key_hex),
                SignaturePolicy::PqRequired,
                None,
            )
            .unwrap()
            .expected_key_matched,
            Some(true)
        );
        assert_eq!(
            validate_expected_key_or_id_hex("abcd").unwrap_err().code,
            "invalid_hash"
        );

        // Truncated history prefix (entries[0] has historical_chain_sha256) is refused.
        let mut truncated = saved.clone();
        truncated["historical_signatures"] =
            serde_json::json!([saved["historical_signatures"][1].clone()]);
        truncated["historical_chain_sha256"] = serde_json::json!(
            historical_chain_sha256(
                &serde_json::from_value::<Vec<HistoricalBundleSignature>>(
                    truncated["historical_signatures"].clone()
                )
                .unwrap()
            )
            .unwrap()
        );
        fs::write(&sig_path, serde_json::to_vec(&truncated).unwrap()).unwrap();
        assert_eq!(
            verify_bundle_signature(&imported.path, None)
                .unwrap_err()
                .code,
            "signature_invalid"
        );

        // Reordered / spliced multi-step history is refused.
        let mut reordered = saved.clone();
        let h0 = saved["historical_signatures"][0].clone();
        let h1 = saved["historical_signatures"][1].clone();
        reordered["historical_signatures"] = serde_json::json!([h1, h0]);
        reordered["historical_chain_sha256"] = serde_json::json!(
            historical_chain_sha256(
                &serde_json::from_value::<Vec<HistoricalBundleSignature>>(
                    reordered["historical_signatures"].clone()
                )
                .unwrap()
            )
            .unwrap()
        );
        fs::write(&sig_path, serde_json::to_vec(&reordered).unwrap()).unwrap();
        assert_eq!(
            verify_bundle_signature(&imported.path, None)
                .unwrap_err()
                .code,
            "signature_invalid"
        );

        // Non-v3 entry at index > 0 is refused.
        let mut non_v3 = saved.clone();
        let dup_v2 = saved["historical_signatures"][0].clone();
        non_v3["historical_signatures"] = serde_json::json!([dup_v2.clone(), dup_v2]);
        non_v3["historical_chain_sha256"] = serde_json::json!(
            historical_chain_sha256(
                &serde_json::from_value::<Vec<HistoricalBundleSignature>>(
                    non_v3["historical_signatures"].clone()
                )
                .unwrap()
            )
            .unwrap()
        );
        fs::write(&sig_path, serde_json::to_vec(&non_v3).unwrap()).unwrap();
        assert_eq!(
            verify_bundle_signature(&imported.path, None)
                .unwrap_err()
                .code,
            "signature_invalid"
        );

        // Hybrid secondary 3904-hex ML-DSA-65 public key pinning succeeds.
        sign_bundle_with_options(&config, &imported.plan_id, &hyb_key, false).unwrap();
        assert_eq!(
            verify_bundle_signature_with_options(
                &imported.path,
                hyb_gen.secondary_public_key_hex.as_deref(),
                SignaturePolicy::HybridRequired,
                None,
            )
            .unwrap()
            .expected_key_matched,
            Some(true)
        );
    }
}
