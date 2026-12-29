# Quality and release gates

## Current repository

See [implementation status](implementation-status.md) for feature coverage and [contracts](contracts.md) for the exact command boundaries. The test suites cover these decisions.

- **Discovery and review.** Bounded publisher requests, pinned inventories, file identity comparisons and collection previews cannot approve transfers. Tests cover partial scans, pagination, duplicate pins, unavailable hashes and license evidence.
- **Custody.** Vault ownership, schema migrations, approval grants, ranged transfers, shard closure, local adoption, interrupted publication and disk substitution have separate fixtures. Tests exercise offline verification, replica repair and catalog rebuild. Hashing a bundle alone cannot demonstrate an offline task.
- **Collections.** Schema 1 input is distinct from the catalog schema. Stored lists survive failed replacements. Removing a list leaves custody intact. Catalog counts and measured totals stay separate from rehashing bytes, ranking or deleting models. See [collection preview](contracts.md#collection-preview).
- **Automation.** Tests run a bounded watch pass and use an injected host runner for schedule preview, installation and removal. Linux CI checks service units without installing them and exercises network-disabled container intake and replica-only recovery. No live timer, physical media or VM deployment is qualified by these checks.

Repository tooling is Rust, in the [xtask](../xtask/) crate. None of it ships in the product. Run the documentation checks with:

```text
rumdl check .
cargo xtask check-links
cargo xtask check-errors
cargo xtask check-captures
node --test tests/omarchy-presence.test.mjs
```

rumdl 0.4.2 is the Markdown linter. Node 24 or newer is needed only for the optional Omarchy widget, which is JavaScript because Omarchy plugins are.

The single CI workflow runs native checks on Linux x64/ARM64, macOS on Apple silicon, and Windows x64, and documentation checks on Linux, macOS and Windows, with separate coverage and dependency jobs. Its aggregate Main checks job passes only when every required job succeeds. `cargo test --workspace` covers the xtask link checker, coverage gate, checksum and tag rules, archive writers, release assembly, and process deadlines. The link checker and the coverage gate each need 80% line and branch coverage on their own. Packaging itself is exercised by the installer run. Capture fingerprints and image/output hashes are checked without regenerating screenshots. External URLs and Markdown anchors are excluded from automatic link checking; reference-style links are not currently parsed. Online research links are reviewed during research rather than fetched on every CI run.

Linux x64 and ARM64 CI use Ubuntu 24.04 for the glibc 2.39 compatibility ceiling. Apple silicon uses `macos-latest`. The isolated handoff fixture requires user, network and mount namespaces and dropped capabilities. The [CI workflow](../.github/workflows/ci.yml) configures namespace access on the disposable Linux runners for this drill. The native application does not require Bubblewrap. See [Ubuntu namespace mediation](https://ubuntu.com/blog/ubuntu-23-10-restricted-unprivileged-user-namespaces).

CI caches pinned tool binaries for coverage, dependency and Markdown checks, plus registry archives for native builds. Only trusted main pushes populate these caches. A cold run and its warm rerun took 1,121 and 793 aggregate job seconds at the same revision, with all three native installer jobs and both coverage gates exercised on each run. [Timing and cache-size measurements](https://github.com/blisspixel/ModelPrepper/issues/82#issuecomment-6965006105)

Rust checks:

```text
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
cargo build --locked --release
cargo audit
cargo deny --locked check -D unmatched-skip -D unnecessary-skip
```

Line and branch coverage use a separate pinned nightly toolchain because cargo-llvm-cov branch instrumentation is currently unstable. Release code is pinned in rust-toolchain.toml.

```text
cargo +nightly-2026-11-09 llvm-cov --locked --branch --json --output-path target/coverage.json --ignore-filename-regex 'tests[\\/]' --fail-under-lines 80
cargo xtask check-coverage target/coverage.json
cargo +nightly-2026-11-09 llvm-cov --locked --branch --json --package xtask --output-path target/xtask-coverage.json
cargo xtask check-coverage --file xtask/src/links.rs --file xtask/src/coverage.rs target/xtask-coverage.json
```

Install cargo-llvm-cov 0.9.1 and the nightly llvm-tools-preview component for that development-only check. The gate requires real line and branch measurements of at least 80%; it rejects an empty branch report. Tests are excluded from the coverage denominator, while the entire owned src tree, including the CLI, remains included.

Dependency checks use cargo-audit 0.23.0 and cargo-deny 0.22.3 as development tools. [deny.toml](../deny.toml) gates permissive dependency licenses, registry sources, advisories, and duplicate versions. These tools and their advisory database are not runtime dependencies.

CI rejects unmatched or unnecessary duplicate-version exceptions in both workspaces. Run `cargo deny --locked check -D unmatched-skip -D unnecessary-skip` in each workspace after changing a lockfile.

Loopback tests cover proxy selection, refusal of a CONNECT request and redirect privacy. Live proxy routing still needs separate qualification.

## Desktop and client checks

Native CI launches and closes the desktop window with a disposable config path on Linux, Windows and macOS. The keyboard tests exercise narrow windows at 125%, 150% and 200% scaling. Hardware scaling, screen readers and fresh installations still need separate testing.

The [plugin tests](../tests/agent_plugin.rs) compare manifest identities and versions, check both skill names and run the documented offline summary commands on a temporary vault. Host discovery and permissions depend on the client.

## Linux desktop accessibility

The desktop is a separate workspace. Run the Rust checks above from `desktop/` as well as from the repository root. Run `cargo deny --locked check` there to apply the [desktop policy](../desktop/deny.toml). To inspect the Linux accessibility dependency path, run `cargo tree --locked -i zbus` from `desktop/`.

The [desktop CI job](../.github/workflows/ci.yml) starts a fresh virtual display, session bus and accessibility registry with no saved vault. It identifies the running window by process ID and reads `org.a11y.atspi.Cache.GetItems` until both **Vault folder** and **Preview storage** are present. A missing label, unavailable bus or early application exit fails the check. This covers the native bridge in addition to the in-process AccessKit tree tests. A screen-reader walkthrough, focus order and scaled layouts still require platform qualification.

## Required Rust CI

M0 establishes these checks on every change:

- cargo fmt --check.
- cargo clippy --all-targets with warnings denied for supported feature combinations.
- Unit and integration tests on Windows, macOS, and Linux.
- Measured line and branch coverage of at least 80% for owned application code.
- Critical invariant and failure tests regardless of aggregate coverage.
- Dependency/license review and reproducible offline fixture tests.
- Versioned config, plan, manifest, and output compatibility checks.
- Documentation lint and local-link validation.

Select a coverage tool that measures both metrics accurately. Generated bindings and vendored upstream code may be excluded with explicit documented reasons. Do not exclude difficult transfer or recovery logic to reach the threshold.

A green aggregate percentage does not substitute for fault coverage. Recorded [validation drills](validation-drills.md) document actual process termination, installer regressions, and live-vault checks with their limits. Release CI builds and smoke-tests every labeled architecture. No weights or private credentials are required by ordinary CI.

## Fault and behavior matrix

| Area | Required cases |
| --- | --- |
| Source | Pagination, 429/Retry-After, timeout, auth failure, expired URLs, changed pinned metadata. |
| Rights | Missing files, mismatched tag, modified text, multiple licenses, unknown terms. |
| Files | Missing shard, LFS pointer instead of body, wrong hash algorithm, truncated content. |
| Resume | Range ignored, changed ETag/identity, corrupted partial, process termination. |
| Storage | Full disk mid-write, competing external writes, read-only volume, changed mount id. |
| Paths | Traversal, drive paths, symlinks/reparse points, reserved names, case collisions. |
| Accounting | Retries, period rollover, cancellation, orphan reservations, replica bytes. |
| Publication | Crash before/after each durable boundary, existing conflicting destination. |
| Recovery | Lost catalog, invalid manifest, unknown schema, offline replica, corrupt replica. |
| User control | No automatic pruning, unchanged older revisions, bounded auto-approval. |
| Privacy | Secret redaction, no status network call, credential-safe exports. |
| Optional interfaces | Same policy decisions as CLI; chat disconnect does not lose job state. |

Use a local deterministic HTTP server and tiny generated artifacts. Real models are unnecessary for automated failure coverage.

## Performance targets

Measure before publishing claims. Establish bounded memory, transfer workspace, concurrency, and bandwidth overrun in M1.

Status should depend on catalog size rather than reading every tensor. Full verification supports a byte/time budget and reports remaining work.

Benchmark SSD, HDD, and supported mounted NAS volumes. Correctness remains a release gate when throughput optimizations change the write path.

## Offline release drill

On each supported OS, install the release artifact on a clean machine, preserve a supported model, verify, replicate, simulate catalog loss, reconstruct, restore, and load offline with an empty external cache.

Record versions, filesystem, runtime, hardware, failure evidence, and results. These manual/live drills are separate from hermetic CI.

## CI truthfulness

Local checks establish that the workflow's commands pass locally. Hosted CI can only be reported passing after observing an actual remote run.

A design-only checkout without a Git remote cannot produce a hosted run. Document that limitation rather than invent a CI result.
