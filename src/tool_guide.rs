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

pub fn report(topic: Option<&str>) -> crate::Result<GuideReport> {
    let guides = match topic {
        None => GUIDES,
        Some(id) => std::slice::from_ref(GUIDES.iter().find(|g| g.id == id).ok_or_else(|| {
            crate::Error::new(
                "unknown_tool_guide",
                "Choose run, agent, coding, modify or recover.",
            )
        })?),
    };
    Ok(GuideReport {
        schema_version: 1,
        network_contact: false,
        guides,
    })
}
