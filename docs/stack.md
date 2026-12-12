# Stack and dependency policy

## Runtime requirement

Ship one native Rust binary for Linux, macOS, and Windows. No mandatory Python, Node, Java, Docker, external downloader, inference server, or GPU.

Rust is a deliberate implementation choice, not a claim that other languages cannot ship native utilities. Minimize dependencies without replacing mature TLS, SQLite, or transfer code with fragile custom implementations.

## Adopted components

The prototype locks thirteen cross-platform direct normal dependencies plus two target-specific platform dependencies (`rustix` on Unix and the workspace `volume-kind` crate on Windows). Each has an implemented purpose. Cargo.lock is the source of exact versions; disabled default features avoid optional stacks where practical.

| Component | Implemented purpose | Enabled scope |
| --- | --- | --- |
| clap | Native CLI parsing and help. | Derive, standard library, help, usage, error context. |
| serde, serde_json, toml | Strict configuration and JSON contracts. | TOML parse/display; no alternate config framework. |
| sha2 | Policy/preview identities, local file SHA-256, and CNSA 2.0 archival SHA-512. | SHA-256 and SHA-512 implementations (FIPS 180-4). |
| sha1 | Verify Git blob identities, including object headers. | Integrity compatibility, not new signatures or trust roots. |
| ureq | Bounded blocking source HTTP. | Rust TLS (`ring` provider); compression and automatic redirects disabled. Hybrid PQ TLS (`X25519MLKEM768`, FIPS 203) is not enabled in `ring` and stays tracked until a clean cross-target Rust provider satisfies `deny.toml` and static-CRT build gates. |
| url | Parse and constrain HTTP redirect origins. | Standard URL parser including its IDNA dependencies. |
| rusqlite | Local persistent vault/volume catalog. | Bundled SQLite; default extras disabled. |
| fs4 | Measure actual free bytes on matching volumes. | Default extras disabled; locking uses the Rust standard library. |
| uuid | Durable vault and disk identities. | OS-random version 4 identifiers. |
| socket2 | Sample kernel receive/send buffer sizes on a connected loopback socket for transfer bounds. | Minimal socket option inspection. |
| tempfile | Isolated temporary staging directory for user-run `update` archive download and verification. | Standard OS temp directory creation with automatic cleanup. |
| rustix (Unix) | Filesystem type and read-only mount detection (`statfs` / `mountinfo` helpers). | `fs` feature only. |
| volume-kind (Windows) | Native Win32 volume filesystem classification and read-only flag detection. | Small workspace crate wrapping `GetVolumeInformationW` / `GetDriveTypeW`. |

Direct package metadata permits MIT or Apache-2.0 for these libraries; rusqlite is MIT. Transitive dependencies also include permissive certificate/data licenses. [deny.toml](../deny.toml) checks dependencies across the four supported native targets. Ring and UUID require different getrandom APIs; this one documented duplicate-version exception avoids patching TLS internals for cosmetic deduplication. cargo-audit checks the full lockfile, including unsupported-target entries.

The Windows release was built and inspected locally after adding HTTP and SQLite. It is approximately 5.6 MB and imports only Windows operating-system DLLs. Neither an external database library nor a separately installed Visual C++ runtime appears in the import table. This is artifact evidence on the current machine, not a substitute for clean-machine qualification.

No async executor, Python, Node, OpenSSL installation, external downloader, or mandatory Xet runtime is included. Bundled SQLite and Rust TLS add build-time native compilation requirements for contributors; users receive the finished executable.

## Remaining candidates

| Need | Candidate | Constraint |
| --- | --- | --- |
| CLI | clap | Keep enabled features limited to actual usage. |
| Configuration and manifests | serde plus TOML/JSON parsers | Strict schema validation and bounded inputs. |
| Catalog | rusqlite with bundled SQLite | Avoid system SQLite installation; local database only. |
| HTTP/TLS | Official client stack, Rust TLS where feasible | Avoid two competing HTTP runtimes. |
| Transfer | ureq for the first seal. `hf-xet` only after one revision restores offline | Ranged HTTPS, including bytes stored in Xet and served by the LFS bridge. Do not add [hf-hub](https://github.com/huggingface/hf-hub) 1.0.0 beside ureq. Do not write a Xet client. See [transfer-spike.md](transfer-spike.md). |
| Integrity | Maintained SHA-256 implementation | Record algorithm semantics explicitly. |
| Async execution | None for the first seal | `hf-hub` and `hf-xet` pull an async runtime. That runtime waits with the later Xet wrapper. Do not add a second executor to reach them early. |
| Locking | OS-backed locking through a small maintained abstraction | Cross-platform ownership; no distributed-lock claim. |
| Optional MCP | Official [Rust SDK](https://github.com/modelcontextprotocol/rust-sdk) | Feature-gated after core reliability. |

The table describes future evaluation, not additional installed packages. Avoid adding a second HTTP/TLS stack merely to obtain an optional transfer optimization.

## Dependency admission

The December 2 dependency check found [RUSTSEC-2026-0592](https://rustsec.org/advisories/RUSTSEC-2026-0592) in `url` 2.5.8. The manifest now requires at least 2.5.9 and the lockfile selects that patched version. The existing HTTP trust policy still rejects blob URLs. The nested-origin operation is used for injected fixture origins; this dependency update does not establish production exploit reachability. No additional runtime package was introduced.

Record purpose, license, maintenance status, supported targets, features, native libraries, and replacement cost for each dependency.

Prefer a maintained library when it materially reduces protocol or integrity risk. Reject dependencies added only for minor convenience when the standard library is adequate.

Commit Cargo.lock and a pinned tested toolchain. Review updates with changelogs and fault tests. cargo-audit and cargo-deny check vulnerabilities, licenses, sources, and duplicate versions in development/CI. Avoid exact SDK version claims in prose that drift independently of the lockfile.

A bundled library is a build dependency, not a required separate user installation. OS APIs and documented platform libc requirements remain part of the support contract.

## Distribution

Required targets:

- Windows x86-64 MSVC.
- macOS ARM64 on Apple silicon (M1 or newer).
- Linux x86-64 and ARM64 with a documented libc baseline.

Build and smoke-test actual artifacts. Cross-compilation alone does not prove they run. A musl Linux build is evaluated for appliance compatibility; it is not universally promised.

No mandatory installer, administrator rights, service daemon, or container. Per-user OS scheduling is enough for the initial product.

Windows MSVC builds enable static CRT linkage through .cargo/config.toml so the intended executable does not require a separately installed Visual C++ runtime. Linux and macOS still use their documented operating-system libraries. Actual clean-machine qualification remains a release gate.

## Optional programs

A local ranking model and its server are entirely optional later additions. The utility remains useful without them.

Inference runtimes are tools for offline readiness drills, not linked requirements for preservation. Runtime kits are optional artifacts with their own rights and platform constraints.

## Development tools

Rust toolchain, formatting, lint, test, coverage, and documentation tools may be required for contributors and CI. They are not installed beside the shipped binary.

Documentation lint uses rumdl and the link and capture checks are Rust (`cargo xtask`). No tooling component belongs in the product runtime.

## Decisions that require evidence

- Exact Rust client and native transfer backend.
- Cross-platform Xet cache and workspace bounds.
- TLS implementation and system certificate-store behavior.
- SQLite build options and durability settings.
- Dependency feature flags and artifact size.
- Platform signing/provenance and offline verification instructions.

M1 resolves transfer feasibility before committing the whole application to an experimental API.
