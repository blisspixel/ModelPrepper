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

## Preview releases

At the end of each wave of work, once `main` passes CI, the maintainer publishes a `v0.x` preview: native archives for all four targets with combined `SHA256SUMS` and `SHA512SUMS` and build provenance attestations, from the release workflow. Every `v0.x` tag is published as a GitHub prerelease and is never marked latest, so the default installer and `modelprepper update` lookups do not select it. Install a preview by naming its version; see [installation](installation.md#install-a-preview).

Starting with v0.7.0 the workflow packages the CLI and desktop separately on each target. Keep the CLI installer layout unchanged. The desktop archive has `-desktop-` between the version and platform. Both checksum lists cover all eight archives. Verify provenance for each archive and both lists. Publishing requires a tag matching both binary versions. The desktop archive includes the project license and platform dependency notices. From v0.13.0 it also includes `START-HERE.txt` for offline use.

A preview is not a qualified release. It has passed CI on all four targets, not the Version 1 gates below: clean-machine setup, the planning drill, an offline drill, and a recovery drill on each OS. Version 1 needs the owner's approval.

## December 2026 qualification status

The existing `v0.1.0` Windows preview remains bound to source commit `e913b40a61355e7e62dd72e6f516af47b9d3fdde`. Do not replace its asset bytes, move its tag or describe current main features as features of that binary. The next release is tracked in [delivery issue 107](https://github.com/blisspixel/ModelPrepper/issues/107).

Native CI now requests tests, release builds and offline installer fixtures on all four intended OS/architecture combinations. This prepares release qualification; a job definition is not a passing run. The optional container is built and exercised on Linux x64 only, with no image publication. VM, independent-media, clean-cache inference, transfer approval/accounting and provenance gates remain open. A stable tag remains blocked until the canonical roadmap gates pass. Previews follow the rule above.
