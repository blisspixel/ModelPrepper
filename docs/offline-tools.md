# Six months with unreliable internet

Pick a job you would miss tomorrow. Start with one small local model and one task you can repeat. Save a working version before upgrading. Keep the original model in Library, the tools in a separate set and private data in its own protected location.

Open **Keep tools offline** and expand **What should I save?** or use `modelprepper tool-guide` without a vault. Choose one topic with `modelprepper tool-guide agent`. The checklists ship inside the clients. Source addresses are for manual review when online. ModelPrepper never retrieves software from these lists.

In source builds after v0.28.0, use `modelprepper tool-guide documents`, `modelprepper tool-guide transcribe` or `modelprepper tool-guide vision` to prepare a task-specific drill. The `tool_guides` field in `modelprepper add --packs --json` also provides topic IDs for each hardware tier.

## Optional security research record

In source builds after v0.28.0, `modelprepper tool-guide security-research --json` displays a data-only reference for Decepticon v2.2.2. It works offline without a vault. It is separate from the eight default checklists, desktop, hardware packs and MCP. The command contains no software from the project and makes no acquisition, installation or execution request.

The [annotated tag record](https://api.github.com/repos/BitterSecurity/Decepticon/git/tags/0776f78ef2f01f8bdff5574b28061fd0a6ac346f) identifies the commit but lacks a signature. The pinned [root license](https://github.com/BitterSecurity/Decepticon/blob/d839e0ab97f554c7b8ad0b16173def499bd24d5f/LICENSE) matches the [Apache 2.0 text](https://www.apache.org/licenses/LICENSE-2.0.txt) after whitespace normalization and filling the copyright example. Its digest covers that file alone.

Keep reference records separate from archive receipts. A receipt needs the exact archive byte count, SHA-256 and SHA-512, origin, version, commit and license. Confirm custody only after verifying the seal and comparing a separate readback with the original. Never infer runtime readiness, service availability or model compatibility from a source record.

## Check for missing links

Run `modelprepper tool-links --json` with your vault configuration. Source builds after v0.28.0 list `unlinked_models` and `unlinked_tool_sets` even when no pairs exist. A standalone recovery tool may need no link. For each model without tools, identify the runtime you would restore and check its exact plan ID before linking. Use `--plan PLAN_ID` to focus on either side. `--verify` hashes linked files only. A link alone says nothing about whether a task will work offline.

## Choose a working combination

These are examples to investigate. Compatibility depends on the exact release, model, hardware and license. Start with the tools you already use. Test each combination locally before counting on it.

| Job | What to collect | What to demonstrate |
| --- | --- | --- |
| Ask questions | A supported GGUF with [llama.cpp](https://github.com/ggml-org/llama.cpp/releases), a local [Ollama distribution](https://docs.ollama.com/linux) and imported model, or a compatible [Transformers environment](https://huggingface.co/docs/transformers/installation) for original weights. [LM Studio engines](https://lmstudio.ai/docs/app/offline) can require a separate download. | Open a local path after clearing disposable caches. Try a prompt in the language you need. Record memory use, working context and time to first answer. |
| Run a local agent | A client such as [Hermes Agent](https://hermes-agent.nousresearch.com/docs/user-guide/configuration/), its dependencies, a compatible server, [tool-call template and parser](https://github.com/ggml-org/llama.cpp/blob/master/docs/function-calling.md), skills, local tool servers and sanitized settings. | With only loopback available, use a read-only tool to find a fresh random value in a test file. Check the call log and answer. Refuse a second tool and verify the agent cannot use it. A chat response alone proves little here. |
| Work on software | A client such as [Aider](https://aider.chat/docs/llms/ollama.html), local Git history, submodules, large files, toolchain, SDK, test data, docs and actual packages such as [vendored Rust crates](https://doc.rust-lang.org/cargo/commands/cargo-vendor.html). | Make a small change in a disposable project. Review the diff and build and test with registries and remote runners unreachable. |
| Search local documents | Source files, reader, [OCR language data](https://tesseract-ocr.github.io/tessdoc/Data-Files.html), [embedding settings](https://www.sbert.net/examples/sentence_transformer/applications/semantic-search/README.html), any reranker and a rebuild procedure. Check [separate model roles](https://docs.continue.dev/customize/models). | Rebuild a tiny index from a two-page scan offline. Check a citation against the page and try a question with no answer in the scan. |
| Read an image | A compatible runtime and image decoder, the exact [llama.cpp projector](https://github.com/ggml-org/llama.cpp/blob/master/docs/multimodal.md) for a split model or a matching [Transformers processor and template](https://huggingface.co/docs/transformers/chat_templating_multimodal). | Swap the positions of two shapes in a second image. Ask the same question about each in fresh chats. Repeat without an image to check for guessing. |
| Change a model | Original checkpoint, tokenizer, configuration, compatible editor, environment, data and evaluation examples. See [editing and conversion](#editing-and-conversion). | Produce a separate small derivative, reopen it, repeat a task and compare the result with the unchanged base. |
| Transcribe audio | A compatible [whisper.cpp](https://github.com/ggml-org/whisper.cpp) build, its expected model format, an [audio converter](https://ffmpeg.org/ffmpeg.html), a public sample and expected transcript. | Convert a recording from your usual device and check dates and numbers in the transcript. Keep the converted file for testing if the decoder fails. |

### Editing and conversion

Decide whether you need an inference copy, a conversion, an adapter, or changed weights. Keep the original upstream revision even when you prefer a smaller derivative for daily use. Keep its shard index, every required shard, tokenizer, processor and template. For an adapter, retain the matching base and loading configuration. Check terms for the base, derivative, data and tools separately.

For an editing workflow such as abliteration, check model architecture support in the specific [Heretic release](https://github.com/p-e-w/heretic) you plan to keep. Review its [configuration](https://github.com/p-e-w/heretic/blob/master/config.default.toml) for dataset references and [package requirements](https://github.com/p-e-w/heretic/blob/master/pyproject.toml). Save that release's own files. A future default branch can change. Preserve permitted local data, splits, settings and evaluation inputs. Record the exact model revision, seed, measured memory, workspace and output digest. A quantized inference copy may not be a supported input. Treat edits as experimental. Recheck task quality, failures and unintended behavior before giving a derivative access to tools.

For Python, keep the interpreter installer and a tested set of [locally installable packages](https://pip.pypa.io/en/stable/cli/pip_download/) for the right OS, architecture, interpreter, ABI and accelerator. A dependency list cannot supply missing bytes. Include build tools if a package must compile. Test installation from an empty environment with package indexes unavailable. If using containers, retain the engine, [image archives for the target platform](https://docs.docker.com/reference/cli/docker/image/save/), deployment files and any external data required at startup.

## Rehearse partial outages

| Disconnect one dependency | Check the result |
| --- | --- |
| Publisher or model hub | Start from the saved revision. Keep it when remote access fails. Record when access was last observed. |
| Hosted model or login service | Route the client and any helper models to local engines. Disable paid fallback. Test startup after logout in a disposable profile. |
| Public internet, LAN still up | Run the server on a trusted private network. Check authentication, local addressing and client configuration without public DNS or identity providers. |
| LAN or NAS | Run one small model and an essential task from a directly attached disk. Record what becomes unavailable. |
| Search, news or package registry | Mark the last successful refresh date. Retain source documents and tool dependencies. Do not present old evidence as current news. |
| GPU or driver | Repeat a smaller task on CPU. Keep drivers and the runtime libraries for the actual system, including any required [Windows redistributables](https://learn.microsoft.com/en-us/cpp/windows/latest-supported-vc-redist/). |

Keep a separate path back into the vault. Save the ModelPrepper archive, checksum files, verification tools, offline instructions, an extractor, the configuration and a catalog snapshot somewhere accessible before installing ModelPrepper. Store recovery keys separately. A bootable installer can still have [online requirements](https://support.apple.com/en-us/101578). Check starts after reboot, expiring credentials, storage and power. Repeat the important tests after each update and periodically during a long outage.

## Write a short recovery note

Include a plain text file in each set. Keep credentials, private prompts, access tokens and personal documents out of the folder. Check licenses before copying.

```text
Task and minimum useful result
Machine, OS, CPU, RAM, GPU, driver and free space
Model plan, revision, representation and companions
Tool versions, source addresses, licenses and verified digests
Offline install order, local paths, launch command and allowed tools
Which services can fail and which functions stop working
Test input, expected result, date, actual result and remaining gaps
```

[Save and restore the folder](getting-started.md#keep-tools-offline). A successful copy verifies file contents. Run the [separate offline task](validation-drills.md#offline-task-and-restore) to test usability.
