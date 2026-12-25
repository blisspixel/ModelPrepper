//! Owner Ed25519 signing for sealed bundles and drill receipts, plus bounded
//! offline structural inspection of OpenSSF Model Signing (OMS) envelopes.
//! Signatures never authorize transfers, verify licenses, or replace custody
//! SHA-256/SHA-512 hashes.
use super::{
    adoption, check_path, db, identities, is_link_or_reparse, open_catalog, report,
    scrub::{validated_bundle_dir, verify_copy_dir_with_manifest},
    seal,
    watch::unix_now,
};
use crate::{Config, Error, Result, integrity::hex, validation::validate_hex};
use aws_lc_rs::{
    rand::{SecureRandom, SystemRandom},
    signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey},
};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use zeroize::Zeroizing;

pub const BUNDLE_SIG_NAME: &str = ".modelprepper-bundle.sig.json";
pub const BUNDLE_SIG_TMP: &str = ".modelprepper-bundle.sig.tmp";
const BUNDLE_SIG_DOMAIN_V1: &[u8] = b"modelprepper-bundle-sig-v1\0";
const BUNDLE_SIG_DOMAIN_V2: &[u8] = b"modelprepper-bundle-sig-v2\0";
const KEY_FILE_CAP: u64 = 4096;
const SIG_FILE_CAP: u64 = 16 * 1024;
const OMS_FILE_CAP: u64 = 2 * 1024 * 1024;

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
struct BundleSignatureFile {
    schema_version: u32,
    algorithm: String,
    domain: String,
    bundle_id: String,
    bundle_sha256: String,
    public_key_hex: String,
    signature_hex: String,
    signed_at_unix: u64,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct KeygenReport {
    pub schema_version: u32,
    pub status: &'static str,
    pub algorithm: &'static str,
    pub key_path: PathBuf,
    pub public_key_hex: String,
    pub network_contact: bool,
    pub transfer_authorized: bool,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct BundleSignatureReport {
    pub schema_version: u32,
    pub status: &'static str,
    pub plan_id: String,
    pub volume_label: String,
    pub signature_path: PathBuf,
    pub bundle_sha256: String,
    pub public_key_hex: String,
    pub signed_at_unix: u64,
    pub network_contact: bool,
    pub transfer_authorized: bool,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct BundleSignatureVerifyReport {
    pub schema_version: u32,
    pub ok: bool,
    pub status: &'static str,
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

pub(crate) fn load_ed25519_keypair(key_path: &Path) -> Result<(Ed25519KeyPair, String)> {
    if !key_path.is_absolute() {
        return Err(Error::new("unsafe_path", "use an absolute path for --key"));
    }
    check_path(key_path)?;
    let meta = fs::symlink_metadata(key_path)
        .map_err(|_| Error::new("key_not_found", "signing key file does not exist"))?;
    if is_link_or_reparse(&meta) || !meta.is_file() || meta.len() > KEY_FILE_CAP {
        return Err(Error::new(
            "invalid_key_file",
            "signing key must be a regular file within 4 KiB",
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
            "signing key file exceeds 4 KiB limit",
        ));
    }
    let parsed: Ed25519KeyFile = serde_json::from_slice(&bytes)
        .map_err(|_| Error::new("invalid_key_file", "signing key JSON is malformed"))?;
    let seed_hex = Zeroizing::new(parsed.seed_hex);
    if parsed.schema_version != 1 || parsed.algorithm != "ed25519" {
        return Err(Error::new(
            "invalid_key_file",
            "unsupported signing key schema or algorithm",
        ));
    }
    let seed = Zeroizing::new(decode_hex(&seed_hex, 32)?);
    let expected_pk = decode_hex(&parsed.public_key_hex, 32)?;
    let kp = Ed25519KeyPair::from_seed_and_public_key(&seed, &expected_pk)
        .map_err(|_| Error::new("invalid_key_file", "Ed25519 seed/public key mismatch"))?;
    Ok((kp, parsed.public_key_hex.to_ascii_lowercase()))
}

pub(crate) fn verify_ed25519(pk_hex: &str, msg: &[u8], sig_hex: &str) -> Result<()> {
    let pk = decode_hex(pk_hex, 32)?;
    let sig = decode_hex(sig_hex, 64)?;
    UnparsedPublicKey::new(&ED25519, pk)
        .verify(msg, &sig)
        .map_err(|_| Error::new("signature_invalid", "Ed25519 signature verification failed"))
}

/// Generate a fresh private Ed25519 owner signing key (mode 0600 on Unix).
pub fn keygen(output: &Path) -> Result<KeygenReport> {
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
    let mut seed = Zeroizing::new([0u8; 32]);
    rng.fill(seed.as_mut())
        .map_err(|_| Error::new("crypto_failed", "system randomness unavailable"))?;
    let kp = Ed25519KeyPair::from_seed_unchecked(seed.as_ref())
        .map_err(|_| Error::new("crypto_failed", "failed to derive Ed25519 key pair"))?;
    let public_key_hex = hex(kp.public_key().as_ref());
    let seed_hex = Zeroizing::new(hex(seed.as_ref()));
    let body = Ed25519KeyFile {
        schema_version: 1,
        algorithm: "ed25519".into(),
        seed_hex: seed_hex.as_str().to_owned(),
        public_key_hex: public_key_hex.clone(),
    };
    let mut json = Zeroizing::new(
        serde_json::to_vec_pretty(&body).map_err(|e| Error::new("output_failed", e.to_string()))?,
    );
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
        algorithm: "ed25519",
        key_path: output.to_path_buf(),
        public_key_hex,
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

/// Sign one verified custody bundle manifest with an owner Ed25519 key.
/// Stores `.modelprepper-bundle.sig.json` beside `modelprepper-bundle.json`.
pub fn sign_bundle(
    config: &Config,
    plan_id: &str,
    key_path: &Path,
) -> Result<BundleSignatureReport> {
    let now = unix_now()?;
    let (kp, public_key_hex) = load_ed25519_keypair(key_path)?;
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

    let msg = bundle_sig_message_v2(now, &bundle_bytes);
    let sig_hex = hex(kp.sign(&msg).as_ref());

    let doc = BundleSignatureFile {
        schema_version: 2,
        algorithm: "ed25519".into(),
        domain: "modelprepper-bundle-sig-v2".into(),
        bundle_id: plan_id.to_owned(),
        bundle_sha256: bundle_sha256.clone(),
        public_key_hex: public_key_hex.clone(),
        signature_hex: sig_hex,
        signed_at_unix: now,
    };
    let mut encoded =
        serde_json::to_vec_pretty(&doc).map_err(|e| Error::new("output_failed", e.to_string()))?;
    encoded.push(b'\n');

    let tmp_path = bundle_dir.join(BUNDLE_SIG_TMP);
    let final_path = bundle_dir.join(BUNDLE_SIG_NAME);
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
        plan_id: plan_id.to_owned(),
        volume_label,
        signature_path: final_path,
        bundle_sha256,
        public_key_hex,
        signed_at_unix: now,
        network_contact: false,
        transfer_authorized: false,
    })
}

/// Verify an owner Ed25519 signature over `modelprepper-bundle.json` completely offline.
pub fn verify_bundle_signature(
    bundle_dir: &Path,
    expected_public_key: Option<&str>,
) -> Result<BundleSignatureVerifyReport> {
    if let Some(expected) = expected_public_key {
        validate_hex(expected, 64)?;
    }
    check_path(bundle_dir)?;
    let sig_path = bundle_dir.join(BUNDLE_SIG_NAME);
    check_path(&sig_path)?;
    let meta = fs::symlink_metadata(&sig_path).map_err(|e| {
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
            "bundle signature must be a regular file within 16 KiB",
        ));
    }
    let mut sig_bytes = Vec::new();
    File::open(&sig_path)
        .map_err(super::io)?
        .take(SIG_FILE_CAP + 1)
        .read_to_end(&mut sig_bytes)
        .map_err(super::io)?;
    if sig_bytes.len() as u64 > SIG_FILE_CAP {
        return Err(Error::new(
            "signature_invalid",
            "bundle signature exceeds 16 KiB limit",
        ));
    }
    let sig: BundleSignatureFile = serde_json::from_slice(&sig_bytes)
        .map_err(|_| Error::new("signature_invalid", "bundle signature JSON is malformed"))?;
    let is_v2 = match (
        sig.schema_version,
        sig.algorithm.as_str(),
        sig.domain.as_str(),
    ) {
        (1, "ed25519", "modelprepper-bundle-sig-v1") => false,
        (2, "ed25519", "modelprepper-bundle-sig-v2") => true,
        _ => {
            return Err(Error::new(
                "signature_invalid",
                "unsupported bundle signature format or domain",
            ));
        }
    };
    let bundle_bytes = seal::read_capped(&bundle_dir.join(seal::BUNDLE_NAME), seal::BUNDLE_CAP)?;
    let bundle = seal::parse_published_bundle(&bundle_bytes)?;
    let actual_sha256 = hex(&Sha256::digest(&bundle_bytes));
    if sig.bundle_id != bundle.bundle_id || sig.bundle_sha256 != actual_sha256 {
        return Err(Error::new(
            "signature_invalid",
            "bundle manifest changed since signing",
        ));
    }
    let expected_key_matched =
        expected_public_key.map(|exp| exp.eq_ignore_ascii_case(&sig.public_key_hex));
    if expected_key_matched == Some(false) {
        return Err(Error::new(
            "signature_key_mismatch",
            "signature public key does not match --public-key",
        ));
    }
    let msg = if is_v2 {
        bundle_sig_message_v2(sig.signed_at_unix, &bundle_bytes)
    } else {
        let mut legacy = Vec::with_capacity(BUNDLE_SIG_DOMAIN_V1.len() + bundle_bytes.len());
        legacy.extend_from_slice(BUNDLE_SIG_DOMAIN_V1);
        legacy.extend_from_slice(&bundle_bytes);
        legacy
    };
    verify_ed25519(&sig.public_key_hex, &msg, &sig.signature_hex)?;

    Ok(BundleSignatureVerifyReport {
        schema_version: 1,
        ok: true,
        status: "verified",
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
}
