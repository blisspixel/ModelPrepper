# OCI ModelPack / KitOps ModelKit Qualification Spike

Status: architecture qualification spike only. No OCI registry client or ModelKit transfer adapter is implemented in `v0.25.0`.

## Context

CNCF OCI ModelPack and KitOps ModelKit package weights, configs, and metadata as OCI artifacts stored in container registries, addressed by immutable manifest digests (`sha256:<64-hex>`). This spike evaluates how an OCI source could eventually fit ModelPrepper's preservation contract without weakening self-contained ordinary-file custody.

## Contract Mapping

| ModelPrepper requirement | OCI ModelPack / ModelKit status |
| --- | --- |
| Immutable revision pin | Matches OCI manifest digest (`@sha256:...`); mutable tags (`:latest`) must be resolved before review. |
| Complete file inventory | Requires parsing the OCI manifest and config layers completely before proposing; reject unknown or truncated media types. |
| License evidence | Not standardized across all registries; missing or unverified license layers must block approval rather than defaulting to permissive. |
| Plain-file bundle output | Registry layers are often tar/gzip archives; extraction into `preserved/` must reject symlinks, hardlinks, device nodes, absolute paths, and `..` segments before hashing raw SHA-256 and SHA-512. |
| Zero ranking / manual approval | Registry search/tags never rank models or trigger transfers automatically; `decide --decision approve` remains mandatory. |

## Recommended Path Before Implementation

1. Implement an offline OCI layout snapshot parser (mirroring `verify-locator` and `runtime-release inspect --snapshot`) that validates `index.json`, manifest digests, and layer media types without contacting a registry.
2. Qualify one read-only registry host at a time through `Http::routed(proxy)` with strict byte caps and no silent redirects or credential leaks.
3. Require extracted files to seal into ordinary `modelprepper-bundle.json` folders so recovery never depends on an OCI runtime or registry staying online.
