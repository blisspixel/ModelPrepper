# OpenSSF Model Signing (OMS) Offline Evaluation

Status: offline structural inspection shipped in `v0.25.0` (`modelprepper sign inspect-oms`). Full Sigstore/TUF cryptographic verification remains deferred.

## Why Separate Owner Signing and OMS

ModelPrepper keeps three integrity signals distinct:

1. **Bundle SHA-256 and SHA-512 hashes** inside `modelprepper-bundle.json` prove local byte continuity for ordinary files without external keys or network access.
2. **Owner Ed25519 signatures** (`.modelprepper-bundle.sig.json`, shipped in `v0.25.0` via `sign keygen`, `sign bundle`, `sign verify`, and `sign drill`) let an owner verify their own sealed bundles and drill receipts across untrusted backup disks with zero network contact or external PKI.
3. **OpenSSF Model Signing (OMS) / Sigstore bundles** attest that a third-party publisher signed an artifact via Fulcio/Rekor transparency logs.

## Findings

- Full offline Sigstore verification requires an explicitly pinned, periodically refreshed TUF root (`trusted_root.json`), X.509/SCT/Rekor inclusion-proof verification, and an independent trust policy naming the expected OIDC issuer and subject identity.
- Bundling mutable root keys or fetching Rekor logs automatically violates ModelPrepper's zero-telemetry, offline-first contract.
- `modelprepper sign inspect-oms --envelope FILE` therefore inspects OMS/Sigstore JSON envelopes strictly offline (2 MiB cap, no symlinks), classifies `dsse` vs `message_signature`, checks presence of `verificationMaterial` and signature bytes, and always reports `cryptographically_verified: false`.

## Safe Next Step

If an operator later supplies a pinned `trusted_root.json` and expected publisher OIDC identity, an opt-in offline verifier can be built on top of `aws-lc-rs` without network access or automatic transfer authorization.
