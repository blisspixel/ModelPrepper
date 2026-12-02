# Public repository and release preparation

The project name is ModelPrepper. Its code and documentation use the [MIT license](../LICENSE). Publishing the repository does not imply that a preservation release is complete.

## Repository checklist

- A concise README explains current capabilities, installation/build steps, limitations, responsibilities, and links to detailed docs.
- One CI workflow covers native tests/builds, documentation, line/branch coverage, and dependency checks. A final aggregate job represents the required check on main.
- A workflow badge references the actual repository and main branch. A passing claim requires an observed successful run for the current commit.
- CLI captures come from the current executable and are described accurately. Proposed screens are never presented as implemented UI.
- Contributions use the existing MIT terms. Model payloads, live vaults, credentials, dependency caches, and build artifacts are excluded from Git.

## Release gate

The [installer/archive contract](installation.md) defines asset names, checksums, version pinning, offline installation, and fixture checks. Scripts and packaging tools do not imply published or qualified binaries.

Before publishing downloadable release artifacts, qualify the supported OS/architecture combinations, native dependencies, filesystem behavior, workspace bounds, crash recovery, manifest reconstruction, replicas, and offline-load drills described in [quality.md](quality.md).

Publish artifact checksums and the source commit. Preserve applicable third-party dependency notices. Signing/provenance should be documented before claiming authenticated releases; a checksum alone is not a signature.

Do not tag a stable release while core approvals, accounting, transfer publication, or recovery remain experiments. A public source repository can openly host that work with a clear prototype status.

## December 2026 qualification status

The existing `v0.1.0` Windows preview remains bound to source commit `e913b40a61355e7e62dd72e6f516af47b9d3fdde`. Do not replace its asset bytes, move its tag or describe current main features as features of that binary. The next release is tracked in [delivery issue 107](https://github.com/blisspixel/ModelPrepper/issues/107).

Native CI now requests tests, release builds and offline installer fixtures on all five intended OS/architecture combinations. This prepares release qualification; a job definition is not a passing run. The optional container is built and exercised on Linux x64 only, with no image publication. VM, independent-media, clean-cache inference, transfer approval/accounting and provenance gates remain open. A new tag remains blocked until the canonical roadmap gates pass.
