# Model source catalog and adapter plan

Reviewed December 29, 2026 against project documentation. The new publisher entries below expand the September 30 catalog. This review covered source descriptions and links. It did not test APIs, downloads, license eligibility or mirror availability. The transfer adapter still uses ranged HTTPS on official public, ungated Hugging Face repositories. See [transfer-spike.md](transfer-spike.md) and the [roadmap](roadmap.md).

The companion [data-only registry](../resources/model-sources.json) is what `discover` searches. It is not a trusted network allowlist, runtime plugin registry, or authority to download. Source changes require another documented review.

## Four separate roles

| Role | What it establishes |
| --- | --- |
| Publisher | Who released the artifact and supplied its original evidence. |
| Host | Where a particular revision's files can be obtained. |
| Mirror or recovery transport | Another route to bytes with an independently recorded identity. |
| Discovery or evaluation source | Why a candidate was suggested; it does not establish artifact identity. |

One service can play several roles. Several publisher accounts on Hugging Face are still one hosting dependency. A matching model name on two hubs does not establish matching bytes, precision, license, or required dependencies.

## Find publisher leads

In a source build, save these constraints as `publishers.toml` and run `modelprepper discover --file publishers.toml --json`.

```toml
schema_version = 1
role = "publisher"
status = "research_candidate"
```

The command searches the embedded catalog offline. Check `reviewed_at` for the catalog date and `matches[].references` for the original links. The command does not open those links. Add `id = "ibm-granite"` to narrow the result to one source. A source ID identifies a research lead. Follow its references to find a specific model and check the publisher, representation, revision and terms before starting a separate review.

| Source ID | Where to look | What to keep with the weights |
| --- | --- | --- |
| `ai2` | [Olmo](https://allenai.org/olmo) and the [Molmo 3 release](https://allenai.org/blog/molmo3) | Record the exact model and preprocessing requirements. Molmo 3 weights and fine-tuning code arrived on different dates. |
| `ibm-granite` | [IBM's GGUF conversion project](https://github.com/IBM/gguf) | Preserve the quantization, its source revision when known and any required vision files. The converted artifact has its own byte identity. |
| `microsoft-bitnet` | [BitNet models and CPU inference](https://github.com/microsoft/BitNet) | Distinguish embedding models from text generators. Record the runtime, quantization and target CPU requirements. |
| `mistral` | [Model catalog](https://docs.mistral.ai/models) and [Mistral 5 Nano card](https://docs.mistral.ai/models/model-cards/mistral-5-nano) | Identify the actual publisher in this mixed catalog. Check whether weights are offered and retain the specific release terms. |
| `openeurollm` | [Prelude](https://www.openeurollm.eu/prelude) and [32B checkpoint branches](https://huggingface.co/openeurollm/oellm-32b) | Save the branch name and full commit. Distinguish an intermediate checkpoint from a merge of multiple checkpoints. |
| `qwen` | [Qwen3](https://github.com/QwenLM/Qwen3) and [Qwen3.8](https://github.com/QwenLM/Qwen3.8) | Retain separate Hugging Face and ModelScope revisions. Compare file identities before counting a second location as a match. |
| `vosk` | [Offline speech recognition](https://alphacephei.com/vosk/) and [model index](https://alphacephei.com/vosk/models) | Record the language, intended device, author and per-model license. The list includes third-party models. |

These entries do not enable new transfer adapters, file profiles or runtimes. The catalog ships with each build. Repeating a query against the same build does not check publishers for new releases.

## Practical sources

| Source | Useful role | Archival identity and qualification needed | Reference |
| --- | --- | --- | --- |
| Hugging Face Hub | Broad publisher/community hosting; current inspection adapter. | Pin a full commit, retain complete inventory and original evidence, distinguish Git blob SHA-1 from LFS SHA-256. | [Download documentation](https://huggingface.co/docs/huggingface_hub/guides/download) |
| ModelScope, including modelscope.cn and modelscope.ai | Another model hub and a candidate for alternate-host recovery. | Its official SDK documents revision selection, resumable downloads, and SHA-256 checks. Prove exact revision/hash semantics and compare any claimed HF counterpart file by file. | [Official Hub client](https://github.com/modelscope/modelscope_hub) |
| NVIDIA NGC | Versioned models, resources, and GPU-oriented artifacts. | Bind organization/team/model/version plus files and evidence. Public guest downloads and entitled content have different access paths. Some models have signing support; verify the specific signature and trust basis rather than assuming every model is signed. | [NGC catalog guide](https://docs.nvidia.com/ngc/latest/ngc-catalog-user-guide.html) |
| Kaggle Models | Publisher/community models, framework-specific variations, and versions. | Bind owner/model/framework/variation/version. The documented download API can return an archive; exact inventory, extraction bounds, license consent, and hashes need qualification. | [Kaggle model documentation](https://www.kaggle.com/docs/models) |
| Civitai | Image-model checkpoints, LoRAs, variants, and related discovery. | Bind a model version and chosen file, retain licenses and base dependencies, and distinguish original checkpoints from derivatives. Historical API documentation includes file hashes; current endpoints need renewed verification. | [Current documentation pointer](https://github.com/civitai/civitai/wiki/REST-API-Reference), [historical API contract](https://github.com/civitai/civitai/wiki/REST-API-Reference/dff336bf9450cb11e80fb5a42327221ce3f09b45) |
| Official publisher downloads, including Meta Llama | Direct original releases independent of a hub download path. | Meta documents license acceptance and approved signed download URLs. Retain model identity and evidence, refresh expired links without changing identity, and never store signed URLs as durable provenance. This requires a future authorized-access profile. | [Meta model access](https://dev.meta.ai/llama/docs/getting-the-models/meta) |
| Official GitHub repositories and release assets | Research checkpoints, supporting assets, release manifests, and provenance. | A source-code tag is not a weight identity. Bind release/asset identifiers and actual digests; capture original license and inventory. GitHub documents asset download redirects and digest metadata. | [Release asset API](https://docs.github.com/en/rest/releases/assets) |
| Ollama library and existing local stores | Packaged runnable variants. `local list` reads manifests only. | Retain manifests, referenced blobs, templates, license, and actual format/quantization. The read-only inventory never calls the API or modifies blobs. Importing those blobs is still a later step. Do not call a GGUF derivative a publisher-original FP16 copy. | [Local model metadata](https://docs.ollama.com/api/tags), [blob/manifest API](https://github.com/ollama/ollama/blob/main/docs/api.md) |
| Zenodo | Research deposits, exact record versions, and scientific model artifacts. | Bind the specific record/version and files rather than a latest link. Its developer docs include MD5 file checksums; MD5 is not strong authenticity evidence. Add local SHA-256 and preserve the recorded trust basis. | [Developer documentation](https://developers.zenodo.org/), [example model-weight deposit](https://zenodo.org/records/19263943) |
| Internet Archive | Secondary archival copies and recovery research. | Item metadata and downloadable files do not automatically establish original publisher provenance. Compare against independently retained identities and evidence; distinguish original files from generated derivatives. | [Developer portal](https://archive.org/developers/) |
| PirateFace | HF-linked torrent discovery and potential recovery transport. | Its documentation describes pinned-source submissions and comparison with recorded HF SHA-256. Qualify actual manifests, metadata, peer availability, file completeness, and transport behavior before integration. | [How it works](https://pirateface.co/how-it-works), [site FAQ](https://pirateface.co/) |
| OpenFace | HF-linked catalog and copyable torrent metadata for offline recovery locator qualification (v0.3.4). | Distribution is via peers and WebSeeds, not a central weight store. Health counts, mirrors, witness signatures, and infohashes do not establish publisher provenance or independent availability; qualify manifests offline with `verify-locator` against a retained ModelPrepper review and verify donor bytes with `verify-local --config --plan`. | [OpenFace repository](https://github.com/openface-ai/openface), [v0.3.4 release](https://github.com/openface-ai/openface/releases/tag/v0.3.4) |

These are source families, not blanket endorsements or statements that every hosted artifact meets the current MIT/Apache-2.0 policy. A provider's terms, an artifact's license, and rights for dependent components are separate evidence.

TensorFlow Hub is not another independent modern host to count alongside Kaggle: its [official repository](https://github.com/tensorflow/hub) documents migration to Kaggle Models and deletion of unmigrated assets. Track legacy identifiers as aliases with recorded migration evidence.

Publisher indexes such as NVIDIA's Hugging Face organization are useful discovery entry points, but still rely on Hugging Face hosting. Similarly, an API-only inference endpoint is not a downloadable model archive. Confirm that weights are actually offered.

## PirateFace findings

Rechecked December 2, 2026. The site documents peer downloads, retained source SHA-256 values and pinned-revision submissions. The [current guide](https://pirateface.co/how-it-works) now advertises a Python drop-in and CLI with Hugging Face fallback; the earlier statement that the drop-in is only planned is stale. Direct publishing without an original Hugging Face repository remains planned. We did not install or qualify that client. Treat its completed output like any external intake, not as a replacement trusted endpoint.

The November 17 [CLI announcement](https://pirateface.co/articles/pirate-face-cli) also describes a locally synchronized magnet index for site-outage recovery. Its [provenance log](https://pirateface.co/provenance) describes hash-chained revision/checksum observations. Retaining a dated index and a separately trusted chain root are useful recovery patterns. Chain consistency alone cannot authenticate its original publisher or prevent a server from presenting a different complete history. The CLI article advertises direct submissions while the FAQ still calls models never hosted on Hugging Face planned; verify that capability before relying on it. These are research leads, not exercised integrations.

A magnet is a locator, not a permanence guarantee. An infohash or torrent piece hash does not establish the original publisher's identity or replace whole-file checks against independently recorded source evidence. A creator-account badge also does not verify every tensor file. These are preservation design conclusions, not results from auditing PirateFace's implementation.

Completed files from manual media or an external client can go through a saved publisher review, offline verification and copy adoption. Without independent upstream evidence, an explicit baseline import records local provenance. See the [headless Linux intake procedure](headless-linux.md#hand-off-completed-files).

## Out of scope: torrent transfer and sharing

ModelPrepper does not download over BitTorrent, seed, upload, or share files with peers, and does not plan to for now. This is a deliberate scope decision, not a missing feature: peer transfer exposes your IP address, can upload while it downloads, and puts redistribution and possession on different legal footing. Those choices belong to you and to a client you pick, not to a custody tool. Do not make aria2, a torrent daemon, or a Python SDK a runtime dependency of the archive utility.

What ModelPrepper does instead:

- Downloads from the publisher over HTTPS inside an approval you granted.
- Accepts files you obtained elsewhere only through review, offline verification and adoption, where every selected file must match the publisher identity recorded for that revision. A torrent, a mirror listing or a verification badge is never accepted in place of that check.
- Labels files without independent publisher evidence as a local baseline, never as upstream verified.

If this decision is revisited, any peer transport stays a separate, opt-in component with download-only defaults, explicit upload limits, and its own privacy design and fault tests.

## Known third-party sources

These projects list copies or locators for models. They are pointers for you to evaluate, not endorsements, and not integrations. Check each project's terms and the artifact's license, and verify everything you obtain through `adopt`.

| Source | What it lists | Notes |
| --- | --- | --- |
| [PirateFace](https://pirateface.co/) | Torrents linked to Hugging Face repositories, with recorded source SHA-256. | See the findings above. A magnet is a locator, not an identity. |
| [OpenFace](https://github.com/openface-ai/openface) | Catalog and torrent metadata for pinned public artifacts (reviewed against v0.3.4). | Use `verify-locator` to compare a bounded local manifest against a retained review offline; torrent piece roots and infohashes are kept distinct from raw SHA-256 and Git blob SHA-1. |
| [The Hugging Bay](https://thehuggingbay.io/api) | Infohashes, per-file SHA-256 manifests and upstream links. | Its webseed follows `main`, not a pinned commit. |
| [Internet Archive](https://archive.org/developers/) | Secondary archival copies. | Item metadata does not establish publisher provenance. |
| [ModelScope](https://www.modelscope.cn/) | A second model hub that mirrors many open-weight releases. | Not yet qualified as a ModelPrepper source. |
| [Software Heritage](https://www.softwareheritage.org/) | Archived source code for tools. | Useful for tool source, not model weights. |

Listings, domains and availability change. Similarly named sites are not aliases without evidence.

## December 2, 2026 source check

Hugging Face remains the requested primary source. Its [download guide](https://huggingface.co/docs/huggingface_hub/guides/download) documents explicit revisions and selected files. Its March 10 [Storage Buckets announcement](https://huggingface.co/blog/storage-buckets) introduces mutable working-artifact storage, distinct from versioned published repositories. Buckets need a separate identity contract before becoming a preservation source.

The [Xet release notes](https://github.com/huggingface/xet-core/releases/tag/v1.8.0) report an October 30 release with a fix for partial-file publication after write failure and another for reconstruction beyond known file size. These are upstream changes, not evidence that ModelPrepper's workspace or accounting gates pass. Keep the existing ranged HTTPS path and fault tests; adding Xet is not required for interoperability.

A similarly named torrent project, [The Hugging Bay](https://github.com/syndicalt/thehuggingbay), documents an infohash, per-file SHA-256 manifest and upstream links. Its [API page](https://thehuggingbay.io/api) describes JSON listings and verification tiers. These can inform a later candidate or recovery adapter. Its [creator source](https://github.com/syndicalt/thehuggingbay/blob/main/bay-cli.mjs) uses Node and the external `hf` CLI for downloads, and its documented webseed shim follows `main`. Do not add that toolchain to the core or equate the webseed branch with an immutable commit. Independently pin publisher identity and compare every selected file. A listing's verification tier is third-party evidence, not local verification.

The separate `huggingbay.xyz` site and its API were inaccessible through the research browser on this date. Do not treat similarly named domains as aliases without evidence. This was a documentation/source inspection, with no public torrent transfer, seeding, model download or service installation.

## Mirror admission and failover

Keep canonical artifact identity separate from retrieval locations. A bundle retains its original publisher/commit, evidence, selected representation, and hashes when recovered elsewhere. Record mirror endpoint, observation time, retrieval route, and independently verified file results separately.

Before admitting a mirror:

1. Match required paths, sizes, and recorded content identities for the exact archived representation.
2. Verify complete dependency closure and retained license/notice evidence; a mirror's license tag cannot replace originals.
3. Fetch only plan-selected files through a qualified redirect/credential policy. No arbitrary endpoint becomes trusted because it appears in a card.
4. Hash downloaded bytes independently and retain all-file local SHA-256. Do not silently upgrade unknown provenance.
5. If original evidence is unavailable and no independently retained identity exists, label the import as a local baseline or uncertain recovery, not upstream verified.

An original source failure creates a visible event and possible recovery proposal. It never switches to another similarly named model, an unapproved quantization, or a newer commit. Credentials remain source-scoped; URLs containing secrets stay out of catalogs and manifests.

## Adapter delivery order

This is an engineering recommendation based on documented fit, not a reliability benchmark:

1. Finish the existing HF preservation and recovery path, including manifests and offline import. Do that with ranged HTTPS. Do not open with a Xet client, a second hub, or a torrent transport.
2. Qualify ModelScope as a second hub, and a narrowly scoped official-release/HTTPS adapter with captured inventories and digests. Avoid a universal downloader that trusts arbitrary links.
3. Qualify Kaggle and NGC independently, especially archive extraction, licenses, entitlement, format dependencies, and signatures where offered.
4. Add Civitai alongside a supported image-model dependency profile; add other modality adapters only after their closure gates pass.
5. Add local Ollama/import adapters for explicitly selected runnable derivatives.
6. Research PirateFace/torrent and Internet Archive recovery without weakening provenance or introducing mandatory daemons.
7. Add research-deposit adapters such as Zenodo when exact record/version and hash trust limitations are handled.

Discovery entries can appear before a transfer adapter exists, but must say unsupported_source or unsupported_layout. Rankings remain the separate evidence pipeline in [archival policies](archive-policy.md); provider popularity cannot authorize a transfer.

Each adapter must prove stable identity, complete pagination, exact hash semantics, captured rights, bounded transfer/workspace, interruption recovery, credential isolation, portable paths, and independent restoration. Keep implementation compiled and reviewable rather than executing arbitrary source plugins. See [architecture](architecture.md) and [roadmap](roadmap.md).

## Decide what earns a local copy

Start with a task you cannot yet do offline. A smaller model that fills that gap may be more useful than another conversion of a model you already have.

1. Check a publisher announcement and its pinned repository. Compare chronological [Hub snapshots](contracts.md#bounded-paginated-hugging-face-discovery) with both creation and modification dates. A new conversion, an updated card and changed weights are different reasons to review a listing.
2. Look for independent task evidence. Try the [MTEB leaderboard](https://huggingface.co/spaces/mteb/leaderboard) for retrieval, the [Open ASR leaderboard](https://huggingface.co/spaces/hf-audio/open_asr_leaderboard) for speech recognition or [Artificial Analysis](https://artificialanalysis.ai/leaderboards/models) for general comparisons. Match languages and tasks. A score for the original model does not qualify a quantized copy.
3. Check runtime availability in the [Ollama library](https://ollama.com/library) or [llama.cpp releases](https://github.com/ggml-org/llama.cpp/releases). Record a compatible build, format, template and required companions. Look for a second route to the same bytes and compare digests before treating it as a fallback.
4. Read saved release feeds alongside independent reporting. For example, save the [Ollama Atom feed](https://github.com/ollama/ollama/releases.atom) and [LLM reporting feed](https://simonwillison.net/tags/llms.atom) as local files. Run `modelprepper news-check --feed ollama.xml --feed llms.xml --stale-days 14 --json`. A feed with update times alone can have unknown publication dates. Check its original release page.
5. Before each refresh, run `modelprepper discovery-refresh --baseline baseline --fail-on-empty`. Check spelling, capitalization and scan bounds. Compare a new run with the last good one. Investigate empty and partial windows separately. Neither is proof of a takedown.

Repeat weekly or when a runtime adds support for a task you need. These are manual checks. Keep the working copy until the replacement passes an [offline task](offline-tools.md) and you can recover from an independent disk.
