# Xet Content-Addressed Deduplication Technical Spike

Status: design spike only. No Xet network protocol or chunk cache is implemented in `v0.24.0`.

## Context

Hugging Face increasingly serves large weight repositories backed by Xet content-addressed storage (CAS), where files are split into variable-length content-defined chunks (typically 8 KiB to 64 KiB) referenced by Merkle hashes. ModelPrepper's current preservation contract seals complete ordinary files identified by full-file SHA-256 and SHA-512 inside `modelprepper-bundle.json`.

## Compatibility Boundary

1. **Ordinary sealed bundles remain canonical.** Every preserved revision on disk keeps plain readable files plus `modelprepper-bundle.json` so any tool or future owner can recover weights without ModelPrepper or a chunk database.
2. **Do not conflate chunk hashes with full-file digests.** A Xet reconstruction hash or Merkle root is not interchangeable with a file's raw SHA-256, SHA-512, or Git blob SHA-1. Upstream validation already rejects unsupported object formats with `unsupported_object_format` (issue #251).
3. **Deduplication belongs strictly in a local staging cache or copy-on-write layer.** Cross-revision sharing in `preserved/` must never hide a missing byte from `verify-sealed`, `scrub`, or `rebuild`, and must never replace a file with a directory symlink.

## Safe Options for Future Work

- **CoW reflinks on supported filesystems:** When sealing or replicating across copies on the same Btrfs, XFS, or APFS volume, CoW cloning avoids doubling allocated physical bytes without introducing a shared mutable chunk store. Today `verify-sealed` reports Unix `allocated_bytes` alongside logical payload bytes so owners can observe real disk consumption.
- **Verified local custody seeding (shipped in v0.23.0):** Identical whole files across revisions are already seeded from verified mounted custody bundles before reserving weekly HTTPS transfer budget (`seed_verified_file`).
- **Optional read-only Xet range fetcher (future):** If Hugging Face publishes a stable, documented, unauthenticated public specification for verifying reconstructed full-file SHA-256 directly from Xet chunks, a bounded adapter can fetch missing chunks into staging while still publishing an ordinary full-file bundle verified by SHA-256 and SHA-512.

## Open Questions

- Confirm whether official Hub APIs guarantee stable full-file SHA-256 headers for all Xet-backed LFS pointers before designing any adapter.
- Measure real-world cross-revision file reuse versus sub-file chunk overlap on a representative owner kit before adding chunk-index complexity.
- Verify offline recovery guarantees so deleting a cache or losing one drive never compromises another sealed revision.
