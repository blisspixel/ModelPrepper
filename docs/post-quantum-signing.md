# Post-quantum and hybrid owner signing

ModelPrepper supports versioned owner signatures over sealed custody bundle manifests (`.modelprepper-bundle.sig.json`) and readiness drill receipts (`recorded_drill.observation`) using `aws-lc-rs 1.20.0`.

## Security boundaries

Owner signatures establish key-holder authenticity over exact canonical bytes. They are strictly separate from:

- **Custody hashes:** SHA-256 and SHA-512 in `modelprepper-bundle.json` detect corruption and tampering on disk.
- **Transport KEMs and TLS:** Publisher downloads use TLS; owner signing uses digital signatures only.
- **Storage confidentiality:** Encrypted catalog snapshots (`MPENC001`) protect confidentiality at rest; signatures do not encrypt anything.
- **Release attestations:** Published binaries use GitHub build provenance attestations (`slsa.dev/provenance/v1`), separate from owner vault keys.
- **License and transfer authority:** A valid signature never proves license compliance, authorizes a download, or proves a model runs offline.

## Supported profiles

| Algorithm | Key file schema | Bundle signature schema / domain | Drill signature domain | Notes |
| --- | --- | --- | --- | --- |
| `ed25519` | `1` (legacy compatible) | `1` (`modelprepper-bundle-sig-v1`), `2` (`modelprepper-bundle-sig-v2`), or `3` on renewal | `modelprepper-drill-sig-v1` (or `v2` on renewal) | Classical only; kept for historical records and backwards compatibility. |
| `ml-dsa-65` | `2` | `3` (`modelprepper-bundle-sig-v3`) | `modelprepper-drill-sig-v2` | NIST FIPS 204 ML-DSA-65 (32-byte seed, 1952-byte public key, 3309-byte signature). |
| `hybrid-ed25519-ml-dsa-65` | `2` | `3` (`modelprepper-bundle-sig-v3`) | `modelprepper-drill-sig-v2` | Independent Ed25519 and ML-DSA-65 keys; both halves must verify over domain-separated messages. |

Every schema-2 key file and v3 signature binds a SHA-256 `key_id` derived from `modelprepper-key-id-v1\0`, the algorithm name, and the public key bytes.

## Provider limitations

`aws-lc-rs 1.20.0` runs in non-FIPS mode in this build (`aws-lc-sys`, `prebuilt-nasm`, `alloc`). No FIPS 140-3 module validation or certification is claimed. Private seeds are stored in `0600` files (Unix) outside bundle directories and cleared in memory with `zeroize` where owned buffers are read. Do not store private keys inside portable bags, replicas, or shared backups.

## Trust anchors and monotonic policies

An operator can establish an independent trust anchor JSON file (`schema_version: 1`, maximum 64 KiB, 1 to 64 unique keys) outside the signed bundle:

```json
{
  "schema_version": 1,
  "policy": "pq-required",
  "classical_deprecation_unix": 1893456000,
  "keys": [
    {
      "key_id": "<64-hex key_id>",
      "algorithm": "hybrid-ed25519-ml-dsa-65",
      "public_key_hex": "<64-hex ed25519 pk>",
      "secondary_public_key_hex": "<3904-hex ml-dsa-65 pk>",
      "status": "active",
      "not_after_unix": 1924992000,
      "label": "primary-owner-2026"
    }
  ]
}
```

Verification policies combine monotonically with the anchor's `policy` (`hybrid-required` > `pq-required` > `allow-legacy`):

- `allow-legacy`: accepts verified legacy `ed25519` (marked `classical_only: true`), `ml-dsa-65`, and `hybrid-ed25519-ml-dsa-65`.
- `pq-required`: rejects classical-only `ed25519` signatures with `signature_policy_rejected` (and marks readiness `stale`).
- `hybrid-required`: accepts only `hybrid-ed25519-ml-dsa-65` where both Ed25519 and ML-DSA-65 verify.

Trust anchors also enforce:

- Exact `key_id`, algorithm, and public key binding (preventing downgrade attacks).
- Key revocation (`status: "revoked"` returns `signature_key_revoked`).
- Key expiration (`not_after_unix`) and classical deprecation cutoff (`classical_deprecation_unix`).

## Non-destructive renewal

Do not overwrite or discard old classical signatures before completing migration. Renew with an owner PQ or hybrid key:

```text
modelprepper sign keygen --algorithm hybrid-ed25519-ml-dsa-65 --output /path/to/owner-pq.key
modelprepper sign bundle --plan <PLAN_ID> --key /path/to/owner-pq.key --renew
modelprepper sign verify --bundle <BUNDLE_DIR> --policy pq-required --trust-anchor /path/to/trust-anchor.json
```

Renewal verifies the existing signature (and any prior history) before writing a v3 sidecar that retains the old signature entries inside `historical_signatures` and binds them via `historical_chain_sha256` (capped at 16 historical entries). Verification independently checks every preserved entry and fails with `signature_invalid` if history is stripped or altered. Drill receipts follow the same non-destructive rule via `modelprepper sign drill`, storing prior verified signatures inside `observation.prior_signatures` inside the newly signed body.

No actual owner key rotation or deployment is performed automatically by ModelPrepper.
