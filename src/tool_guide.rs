//! Task checklists embedded in both clients. Links are references only.
use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct Guide {
    pub id: &'static str,
    pub title: &'static str,
    pub files: &'static [&'static str],
    pub test: &'static str,
    pub fallback: &'static str,
    pub sources: &'static [&'static str],
}

pub const GUIDES: &[Guide] = &[
    Guide {
        id: "run",
        title: "Run a model locally",
        files: &[
            "Examples include llama.cpp for supported GGUF files, Ollama with a local model, or a compatible Transformers stack for original weights.",
            "Keep the exact runtime build for your OS, CPU and accelerator. Include shared libraries, drivers, a CPU build and an archive extractor. Test a full installer, including any separately downloaded engine.",
            "Keep weights separately in Library. Record the revision, format, tokenizer, chat template, context size and launch settings. Include required adapters and vision or audio processors.",
            "Save a short example with the expected result and measured memory use. Choose one small model that fits without a GPU.",
        ],
        test: "Start with empty caches and no network. Load from local files and answer the example after a reboot.",
        fallback: "If the GPU or a provider is unavailable, repeat on CPU with the smaller model and a shorter context.",
        sources: &[
            "https://github.com/ggml-org/llama.cpp/releases",
            "https://docs.ollama.com/linux",
            "https://lmstudio.ai/docs/app/offline",
        ],
    },
    Guide {
        id: "agent",
        title: "Run an agent with local tools",
        files: &[
            "Choose a client such as Hermes Agent and a server that supports the same tool-call format. Check local operation with no provider login.",
            "Save the agent installer, runtime, local model server, tool-call template and parser. Record a tested local endpoint and context limit in a configuration with no keys.",
            "Include skill files, local tool servers and their packages. Keep a list of allowed actions. Check secondary calls for planning, summaries, embeddings and reranking.",
            "For document search, save source documents, embedding model, indexer and rebuild instructions. Keep private data and credentials out of the tool folder.",
        ],
        test: "Allow only loopback. Give a read-only tool a random fact in a test file. Confirm the agent calls it and quotes that fact. Deny another call and verify the refusal.",
        fallback: "Disable web tools, remote memory and hosted fallback. If local search fails, open the source document directly. Report unavailable sources.",
        sources: &[
            "https://github.com/ggml-org/llama.cpp/blob/master/docs/function-calling.md",
            "https://hermes-agent.nousresearch.com/docs/user-guide/configuration/",
            "https://docs.continue.dev/customize/models",
        ],
    },
    Guide {
        id: "coding",
        title: "Edit and test code",
        files: &[
            "Keep a local coding client such as Aider, Git, compiler, SDK, build tools, test runner and reference manuals. Include a small test project with no secrets.",
            "Archive the exact source revision with submodules and large files. Keep lockfiles and the actual dependency packages for the target platform.",
            "For containers, save the engine installer, platform-specific image archives, compose files and a separate plan for persistent data.",
        ],
        test: "Fix a failing test in a disposable checkout. Inspect the diff and run a clean offline build with empty package caches.",
        fallback: "If the forge, package registry or remote runner fails, use the local checkout, retained packages and local tests.",
        sources: &[
            "https://aider.chat/docs/llms/ollama.html",
            "https://docs.docker.com/reference/cli/docker/image/save/",
            "https://doc.rust-lang.org/cargo/commands/cargo-vendor.html",
        ],
    },
    Guide {
        id: "documents",
        title: "Search local documents and check citations",
        files: &[
            "Save a document reader, page renderer, OCR engine and language data for your scans. Keep private documents and derived indexes outside the tool folder.",
            "Keep the embedding model and tokenizer, any reranker and the index software. Record page mapping, chunk boundaries, query and document settings, and how to rebuild from scratch.",
            "Include a harmless two-page scan with a different code on each page and a plain text answer key outside the index.",
        ],
        test: "Disconnect and rebuild an empty index from the scan. Ask for the second code, open the cited page and compare it with the answer. Check that an unrelated query produces no invented citation.",
        fallback: "If embeddings fail, search locally extracted text by keyword and verify the page by eye. Keep the original pages available when OCR fails.",
        sources: &[
            "https://tesseract-ocr.github.io/tessdoc/Data-Files.html",
            "https://www.sbert.net/examples/sentence_transformer/applications/semantic-search/README.html",
        ],
    },
    Guide {
        id: "transcribe",
        title: "Transcribe a recording offline",
        files: &[
            "Keep a CPU build of whisper.cpp, its libraries and a compatible model for the language you need. Include any separate voice activity detector model your settings require.",
            "Save FFmpeg with a decoder for your recorder's format. For whisper-cli, test conversion to mono 16 kHz, 16-bit PCM WAV.",
            "Keep a short nonprivate recording in the original format, a converted copy and an expected transcript with a date and several numbers.",
        ],
        test: "Disconnect and start with empty caches. Convert the original recording, transcribe with an explicit local model and compare dates and numbers with the reference. Record elapsed time and memory use.",
        fallback: "Try the saved WAV to isolate decoder failures. On a slow CPU, test a smaller model in the same language and check critical words against the audio.",
        sources: &[
            "https://github.com/ggml-org/whisper.cpp",
            "https://ffmpeg.org/ffmpeg.html",
        ],
    },
    Guide {
        id: "vision",
        title: "Check that a model can see an image",
        files: &[
            "Save a vision-capable runtime and image decoder. For a split llama.cpp model, record the exact GGUF and matching multimodal projector files, their digests and local launch paths.",
            "For Transformers, keep the processor configuration, tokenizer and multimodal chat template with the pinned checkpoint. Record image size limits and preprocessing settings.",
            "Include two small local images with the same shapes in opposite positions. Use neutral filenames and keep the answers separate.",
        ],
        test: "Disconnect and start a new chat for each image. Ask which shape is on the left with the same prompt. Check both answers against the images. Repeat without an image to catch guesses.",
        fallback: "If text works but images fail, check the projector, processor and decoder first. Record the failure and retry with a smaller image. Note the resolution that worked.",
        sources: &[
            "https://github.com/ggml-org/llama.cpp/blob/master/docs/multimodal.md",
            "https://huggingface.co/docs/transformers/chat_templating_multimodal",
        ],
    },
    Guide {
        id: "modify",
        title: "Modify weights or convert a model",
        files: &[
            "For fine-tuning, abliteration or conversion, keep a supported original checkpoint separately, including every shard, index, configuration and tokenizer. A GGUF alone may be insufficient.",
            "For example, check Heretic support for your architecture and save the matching configuration and local datasets. For adapters, retain the precise base they require.",
            "Retain the exact editor or converter, Python installer, offline wheels for the target GPU stack, and tested settings. Record RAM, VRAM, temporary space and output size.",
            "Save permitted calibration and evaluation data locally, including splits, licenses and hashes. Record the base revision, adapter or edits, seed and evaluation criteria.",
        ],
        test: "On a small compatible copy, load local inputs with empty caches. Save a separate derivative, reload it and compare against the original on the same tasks.",
        fallback: "If a dataset, kernel or package is missing, stop and identify it. Keep the unchanged original and a tested inference copy available.",
        sources: &[
            "https://github.com/p-e-w/heretic",
            "https://huggingface.co/docs/transformers/installation",
            "https://pip.pypa.io/en/stable/cli/pip_download/",
        ],
    },
    Guide {
        id: "recover",
        title: "Rebuild after a disk or system failure",
        files: &[
            "Keep ModelPrepper, its verification tools, checksums, provenance and instructions outside the vault too. Store the private catalog snapshot, configuration and recovery keys separately.",
            "Prepare boot and repair media, storage and network drivers, offline system packages and readable setup notes. Check activation, account and certificate requirements.",
            "For each archive record the publisher, version, target platform, license, source URL and trusted digest. Keep the last tested version while checking a replacement.",
        ],
        test: "Start from a spare machine or isolated guest. Restore one tool set and complete a real task without retrieving anything from a publisher.",
        fallback: "If a fresh OS install needs a vendor service, keep an already working second system. Rehearse loss of internet and loss of the local network separately.",
        sources: &[
            "https://support.apple.com/en-us/101578",
            "https://learn.microsoft.com/en-us/cpp/windows/latest-supported-vc-redist/",
            "https://github.com/blisspixel/ModelPrepper/releases",
        ],
    },
];

#[derive(Serialize)]
pub struct GuideReport {
    pub schema_version: u32,
    pub network_contact: bool,
    pub guides: &'static [Guide],
}

// This bibliographic record is deliberately outside GUIDES. Only an explicit
// CLI request can select it, including when a client bypasses the MCP schema.
const SECURITY_RESEARCH: Guide = Guide {
    id: "security-research",
    title: "Optional security research record: Decepticon v2.2.2 (data only)",
    files: &[
        "BitterSecurity/Decepticon v2.2.2. Unsigned annotated tag 0776f78ef2f01f8bdff5574b28061fd0a6ac346f points to commit d839e0ab97f554c7b8ad0b16173def499bd24d5f.",
        "Root LICENSE: Apache-2.0. SHA-256 of LICENSE only: 74a1b4f3a7a3eaf7d284275c223cfc7d16a08a03e0775351daf0a246a6a4791d.",
        "For a separate custody receipt record the source URL, tag, commit, license, byte count, SHA-256 and SHA-512 of the exact archive. Keep the original bytes inert and outside automatic discovery paths.",
        "This reference contains no software and proves no custody. External services, containers, model routes and platform compatibility remain untested.",
    ],
    test: "Verify the sealed copy and compare a separate readback with the receipt without extracting or executing anything.",
    fallback: "If identity, permission, space or readback is uncertain, leave custody unconfirmed and retain any existing copy.",
    sources: &[
        "https://api.github.com/repos/BitterSecurity/Decepticon/git/tags/0776f78ef2f01f8bdff5574b28061fd0a6ac346f",
        "https://github.com/BitterSecurity/Decepticon/blob/d839e0ab97f554c7b8ad0b16173def499bd24d5f/LICENSE",
    ],
};

pub(crate) fn cli_report(topic: Option<&str>) -> crate::Result<GuideReport> {
    if topic == Some(SECURITY_RESEARCH.id) {
        return Ok(GuideReport {
            schema_version: 1,
            network_contact: false,
            guides: std::slice::from_ref(&SECURITY_RESEARCH),
        });
    }
    report(topic)
}

pub fn report(topic: Option<&str>) -> crate::Result<GuideReport> {
    let guides = match topic {
        None => GUIDES,
        Some(id) => std::slice::from_ref(GUIDES.iter().find(|g| g.id == id).ok_or_else(|| {
            crate::Error::new(
                "unknown_tool_guide",
                "Choose run, agent, coding, documents, transcribe, vision, modify or recover.",
            )
        })?),
    };
    Ok(GuideReport {
        schema_version: 1,
        network_contact: false,
        guides,
    })
}
