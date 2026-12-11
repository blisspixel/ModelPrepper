# ModelPrepper

ModelPrepper is a native Rust command-line utility for personal preservation of open-weight AI models on disks the owner controls. It pins public Hugging Face commits, verifies file bytes and license evidence, stages and seals self-contained folders, maintains replicas, and rebuilds its catalog offline. Start with [README](README.md), [implementation status](docs/implementation-status.md), [contracts](docs/contracts.md), and the [roadmap](docs/roadmap.md). Do not describe a rank, a hub model search, a retired copy, a live installed timer, or a maintained collection as current behavior.

## Layout and seams

- Bounded publisher requests live in [src/http.rs](src/http.rs).
- Byte identities live in [src/integrity.rs](src/integrity.rs) and [src/verify.rs](src/verify.rs).
- Catalog ownership, the writer lock, adoption, persistence, and recovery live under [src/vault/](src/vault/).
- Staged transfer sessions and revision staging live in [src/transfer.rs](src/transfer.rs) and [src/transfer/](src/transfer/).
- The optional Omarchy presence projection lives in [plugins/omarchy-presence/Model.js](plugins/omarchy-presence/Model.js). The QML shell only displays it. Do not add a second status verdict or a background service.
- Sources of truth: [README](README.md), [implementation status](docs/implementation-status.md), [contracts](docs/contracts.md), and [roadmap](docs/roadmap.md). Source, tests, and lockfiles outrank prose.
- Agent scratch directory: `.agents/` (gitignored).

<!-- markdownlint-disable MD022 MD032 -->
<!-- agent-baseline v1. Shared across repositories. Edit the canonical copy, not this block. -->
## Working agreements

### Start tidy, stop tidy
Work here may come from several agent tools, and sessions can end partway through a task.
- **Check first.** Before new work, run `git fetch --prune`, then check `git worktree list`, local and remote branches, and open PRs. Finish, merge or park leftover work instead of starting a parallel attempt. Squash merges hide merged work from ancestry, so check PR state, not only `git branch --merged`.
- **Checkpoint and hand off.** Commit and push at meaningful checkpoints. Before stopping, leave a short handoff note in the PR or commit message saying what is done and what is next.
- **Keep the tree clean.** Fixtures, scratch scripts, logs and generated output go only in the designated test or temp locations or this repository's gitignored agent scratch directory. Remove scratch artifacts before finishing.
- **Leave no orphans.** Merge promptly, delete merged branches, and close finished PRs and issues. Remove a worktree or branch only once its work is merged or pushed, never with `--force`. Run `git worktree prune` for entries whose directories are gone.
- **Goal state.** One `main` with CI passing. Never leave `main` red or work stranded on a side branch.
- **Ask when unclear.** If it is unclear whether leftover work should be finished, kept or removed, stop and ask instead of guessing.

### Evidence over assertion
- Done means the repository's own checks pass on the exact revision and the evidence matches the claim: a test, a smoke run, a measurement. Say which commands ran and what they showed.
- The author of a change never certifies its own work. Tests you wrote or changed are judged by CI or an independent reviewer, not by your summary.
- Never weaken, skip or delete a check, test or lint rule to get green. Fix the root cause, or stop and report.

### Stay current
- Use the latest stable release of dependencies, toolchains, actions and base images. Pins and lockfiles exist for reproducibility and are bumped by automation; they are never a reason to stay on an old version.
- Never downgrade or pin back to make CI pass. A hold needs a reason, a linked upstream issue and an expiry date, and is tracked as debt.
- Fix security advisories by updating.

### Privacy, spend and CI
- Privacy first: no telemetry, analytics or phone-home code. Network calls only for the product's stated purpose.
- No paid service calls, cloud resources or new spend without the owner's explicit approval. Add a dependency only with a stated need.
- Private repositories run CI only on the self-hosted runners, with no hosted fallback. Public repositories never use self-hosted runners.
- Never cancel CI runs, and never set `cancel-in-progress: true`.

### Writing and attribution
- No AI or tool attribution anywhere: no `Co-authored-by` trailer naming a tool, model or bot, no "Generated with" lines, and no tool names as credit in commits, PRs, issues, release notes, comments or docs.
- No em dashes, en dashes or emoji in anything written to the repository or forge.
- Instruction files name no individuals. Say "the owner" or "the maintainer".
<!-- end agent-baseline v1 -->
<!-- markdownlint-enable MD022 MD032 -->

## Verify

Toolchain: pinned in [rust-toolchain.toml](rust-toolchain.toml). Do not restate the version here.

```text
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --locked --release
python scripts/test-installers.py --binary target/release/modelprepper.exe
ruff check scripts/package-native-release.py scripts/test-installers.py tests/fixtures/torrent-webseed.py scripts/check-service-units.py scripts/test-container.py
ruff format --check scripts/package-native-release.py scripts/test-installers.py tests/fixtures/torrent-webseed.py scripts/check-service-units.py scripts/test-container.py
npm ci --ignore-scripts
npm run check
cargo audit
cargo deny check
```

Use `target/release/modelprepper` for installer tests on Linux and macOS. When source under `src/`, `Cargo.toml`, `Cargo.lock`, or `resources/licenses/` changes, regenerate captures with `python scripts/capture-cli.py` and verify with `npm run check:captures`.

## Repository gates

- Keep these states distinct: an untrusted preview, a source review, transfer authorization, an upstream-verified local adoption, a downloaded seal, and demonstrated offline usability. Adoption provenance `upstream-verified (local source)` is not a downloaded seal and does not prove a model runs offline. `readiness` reports a local recipe; it does not run a model, and a drill note in that recipe is prior evidence, not a new demonstration.
- `decide --decision approve` records a grant bound to the review, measured connection bounds, volume and policy; `fetch` and `watch` transfer only inside it. `workspace_bytes` stays null. A seal hash does not follow a directory symlink. The schedule CI uses an injected host runner and does not enable a live timer.
- Keep the source directory outside the catalog and every vault volume. A changed source must not be deleted. Move and retry checks are documented in [contracts](docs/contracts.md); they are not an atomic multi-file transaction.
- `verify-local --repo` asks the publisher for the pinned inventory. `verify-local --config --plan` reads the saved review and stays offline. Only the frozen matched set is copied, recorded, retried, and removed.
- Use the existing tiny offline fixtures for ordinary checks. Do not run a live model resolution, download, adoption, or move just to validate documentation.
- Local results, hosted CI, and native platform qualification are different claims. When behavior changes, update the canonical document that states it.

## Deeper docs

- [Architecture](docs/architecture.md)
- [Contracts](docs/contracts.md)
- [Storage and recovery](docs/storage.md)
- [Quality and CI gates](docs/quality.md)
- [Contributing](CONTRIBUTING.md)
