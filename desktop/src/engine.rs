//! Desktop requests reuse the same vault operations as the CLI.
use modelprepper::{
    Config, Error, cli,
    config::{FileChoice, SELECTED_GGUF_PROFILE},
    plan::digest,
    vault,
};
use std::{ops::Deref, path::Path};

pub enum Job {
    PreviewSetup {
        root: String,
        budget: String,
        reserve: String,
    },
    Create(vault::Setup),
    Open,
    Preview {
        source: String,
        revision: String,
        select: String,
    },
    Review(Box<Intent>),
    List(Option<String>),
    Show(String),
    Verify {
        plan: String,
        volume: String,
    },
}

pub enum Report {
    Setup(vault::Setup),
    Library(vault::Status),
    Preview(Box<Intent>),
    Review(Box<vault::Proposal>),
    List(vault::ProposalPage),
    Verified(vault::SealedVerification),
}

/// Only this module can construct the request used by the online review.
/// The UI gets the original, immutable, offline preview.
pub struct Intent {
    preview: vault::AddPreview,
    configuration: String,
    inherited_proxies: [Option<String>; 6],
    vault_id: String,
    volume_id: String,
}

impl Deref for Intent {
    type Target = vault::AddPreview;

    fn deref(&self) -> &Self::Target {
        &self.preview
    }
}

// The core chooses the route. Guard changes to its environment inputs too, as
// the public route label alone cannot distinguish two proxies of the same type.
// Keep only digests in memory. No proxy addresses go into the view or errors.
fn inherited_proxies(config: &Config) -> [Option<String>; 6] {
    if config.proxy().is_some() {
        return Default::default();
    }
    [
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
        "HTTP_PROXY",
        "http_proxy",
    ]
    .map(|name| std::env::var_os(name).map(|value| digest(value.as_encoded_bytes())))
}

fn changed() -> Error {
    Error::new(
        "preview_changed",
        "The configuration, route or destination changed. Preview again before contacting Hugging Face.",
    )
}

fn choice(select: Vec<String>) -> FileChoice {
    FileChoice {
        profile: (!select.is_empty()).then(|| SELECTED_GGUF_PROFILE.to_owned()),
        select,
    }
}

fn preview(
    config: &Config,
    configuration: String,
    source: &str,
    revision: &str,
    choice: &FileChoice,
) -> modelprepper::Result<Intent> {
    let preview = vault::preview_add(config, source, revision, choice)?;
    let status = vault::status(config)?;
    let volume = status
        .volumes
        .into_iter()
        .find(|v| {
            v.label == config.storage.default_volume
                && v.path == preview.destination
                && v.state == "mounted"
        })
        .ok_or_else(changed)?;
    Ok(Intent {
        preview,
        configuration,
        inherited_proxies: inherited_proxies(config),
        vault_id: status.vault_id,
        volume_id: volume.volume_id,
    })
}

fn checked_choice(
    config: &Config,
    configuration: String,
    intent: &Intent,
) -> modelprepper::Result<FileChoice> {
    if configuration != intent.configuration
        || inherited_proxies(config) != intent.inherited_proxies
    {
        return Err(changed());
    }
    let choice = choice(intent.select.clone());
    let now = preview(
        config,
        configuration,
        &intent.repo_id,
        &intent.requested_revision,
        &choice,
    )?;
    // Free space may fluctuate. The core measures it again when saving the review.
    if now.vault_id != intent.vault_id
        || now.volume_id != intent.volume_id
        || now.destination != intent.destination
        || now.staging != intent.staging
        || now.profile != intent.profile
        || now.network_route != intent.network_route
        || now.reserve_bytes != intent.reserve_bytes
        || now.storage_limit_bytes != intent.storage_limit_bytes
    {
        return Err(changed());
    }
    if now.network_route == "blocked" {
        return Err(Error::new(
            "invalid_proxy",
            "Check proxy settings before review.",
        ));
    }
    Ok(choice)
}

fn optional(value: &str) -> Option<&str> {
    let value = value.trim();
    (!value.is_empty()).then_some(value)
}

fn create(path: &Path, plan: &vault::Setup) -> modelprepper::Result<vault::Setup> {
    let root = plan.models.parent().ok_or_else(changed)?;
    let budget = plan.budget_bytes.to_string();
    let reserve = plan.reserve_bytes.to_string();
    let setup = |create| vault::setup(path, Some(root), Some(&budget), Some(&reserve), create);
    let current = setup(false)?;
    if plan.vault_id.is_some()
        || current.config != plan.config
        || current.catalog != plan.catalog
        || current.staging != plan.staging
        || current.models != plan.models
        || current.network_route != plan.network_route
        || current.weekly_limit_bytes != plan.weekly_limit_bytes
    {
        return Err(Error::new(
            "setup_changed",
            "Preview the vault again before creating it.",
        ));
    }
    setup(true)
}

pub fn run(config_path: &Path, job: Job) -> Result<Report, String> {
    execute(config_path, job).map_err(|error| error.to_string())
}

fn execute(path: &Path, job: Job) -> modelprepper::Result<Report> {
    let load = || {
        let text = cli::read_text(path)?;
        let config = vault::locate(&Config::parse(&text)?, path)?;
        Ok::<_, Error>((config, text))
    };
    match job {
        Job::PreviewSetup {
            root,
            budget,
            reserve,
        } => vault::setup(
            path,
            (!root.is_empty()).then(|| Path::new(&root)),
            optional(&budget),
            optional(&reserve),
            false,
        )
        .map(Report::Setup),
        Job::Create(plan) => create(path, &plan).map(Report::Setup),
        Job::Open => vault::status(&load()?.0).map(Report::Library),
        Job::Preview {
            source,
            revision,
            select,
        } => {
            let (config, text) = load()?;
            let files = choice(optional(&select).map(str::to_owned).into_iter().collect());
            let intent = preview(
                &config,
                digest(text.as_bytes()),
                source.trim(),
                optional(&revision).unwrap_or("main"),
                &files,
            )?;
            Ok(Report::Preview(Box::new(intent)))
        }
        Job::Review(intent) => {
            let (config, text) = load()?;
            let files = checked_choice(&config, digest(text.as_bytes()), &intent)?;
            let proposal =
                vault::propose(&config, &intent.repo_id, &intent.requested_revision, &files)?;
            Ok(Report::Review(Box::new(proposal)))
        }
        Job::List(after) => vault::proposals(&load()?.0, after.as_deref(), 50).map(Report::List),
        Job::Show(plan) => vault::show_proposal(&load()?.0, &plan)
            .map(Box::new)
            .map(Report::Review),
        Job::Verify { plan, volume } => {
            vault::verify_sealed_on_volume(&load()?.0, &plan, Some(&volume)).map(Report::Verified)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::PathBuf};

    fn setup(folder: &Path) -> (PathBuf, vault::Setup) {
        let folder = folder.canonicalize().unwrap();
        let path = folder.join("config.toml");
        let root = folder.join("vault");
        let job = Job::PreviewSetup {
            root: root.to_str().unwrap().into(),
            budget: String::new(),
            reserve: "1MB".into(),
        };
        let Report::Setup(plan) = run(&path, job).unwrap() else {
            panic!()
        };
        assert!(!root.exists() && !path.exists());
        assert_eq!(plan.budget_bytes, plan.suggested_budget_bytes);
        assert!(plan.vault_id.is_none());
        (path, plan)
    }

    fn preview_model(path: &Path, select: &str) -> Box<Intent> {
        let job = Job::Preview {
            source: "https://huggingface.co/example/model/".into(),
            revision: String::new(),
            select: select.into(),
        };
        let Report::Preview(intent) = run(path, job).unwrap() else {
            panic!()
        };
        assert_eq!(intent.repo_id, "example/model");
        assert_eq!(intent.requested_revision, "main");
        assert!(!intent.network_contact && !intent.transfer_authorized);
        assert!(intent.payload_bytes.is_none() && intent.workspace_bytes.is_none());
        intent
    }

    #[test]
    fn setup_then_preview_preserves_limits_and_creates_no_reviews() {
        let dir = tempfile::tempdir().unwrap();
        let (path, plan) = setup(dir.path());
        let budget = plan.budget_bytes;
        let Report::Setup(created) = run(&path, Job::Create(plan)).unwrap() else {
            panic!()
        };
        assert!(!created.transfer_authorized);
        let Report::Library(library) = run(&path, Job::Open).unwrap() else {
            panic!()
        };
        assert_eq!(library.state, "ready");
        assert_eq!(created.vault_id.as_ref(), Some(&library.vault_id));
        assert!(library.preserved.is_empty() && library.replicas.is_empty());
        let model = preview_model(&path, "folder/model.gguf");
        assert_eq!(model.storage_limit_bytes, budget);
        assert_eq!(model.reserve_bytes, 1_000_000);
        assert_eq!(model.destination, created.models);
        assert_eq!(model.profile, SELECTED_GGUF_PROFILE);
        assert_eq!(model.select, ["folder/model.gguf"]);
        let Report::List(page) = run(&path, Job::List(None)).unwrap() else {
            panic!()
        };
        assert!(page.proposals.is_empty());
        assert!(run(&path, Job::Show("0".repeat(64))).is_err());
        assert!(
            run(
                &path,
                Job::Verify {
                    plan: "0".repeat(64),
                    volume: library.volumes[0].label.clone()
                }
            )
            .is_err()
        );
    }

    #[test]
    fn create_refuses_a_different_config_path_before_writing() {
        let dir = tempfile::tempdir().unwrap();
        let (path, plan) = setup(dir.path());
        let other = path.with_file_name("other.toml");
        let root = plan.models.parent().unwrap().to_owned();
        assert!(run(&other, Job::Create(plan)).is_err());
        assert!(!root.exists() && !path.exists() && !other.exists());
    }

    #[test]
    fn review_rechecks_the_proxy_endpoint_and_quota_before_contact() {
        let dir = tempfile::tempdir().unwrap();
        let (path, plan) = setup(dir.path());
        run(&path, Job::Create(plan)).unwrap();
        let original = fs::read_to_string(&path).unwrap();
        let routed = format!("{original}\n[network]\nproxy = 'socks5h://127.0.0.1:1'\n");
        fs::write(&path, &routed).unwrap();
        let first = preview_model(&path, "");
        assert_eq!(first.network_route, "socks5h");
        let loaded = vault::locate(&Config::parse(&routed).unwrap(), &path).unwrap();
        assert_eq!(
            checked_choice(&loaded, digest(routed.as_bytes()), &first).unwrap(),
            FileChoice::default()
        );
        fs::write(&path, routed.replace(":1'", ":2'")).unwrap();
        let error = run(&path, Job::Review(first)).err().unwrap();
        assert!(error.starts_with("preview_changed"), "{error}");
        assert!(!error.contains("127.0.0.1"));
        let second = preview_model(&path, "small.gguf");
        modelprepper::settings::set(&path, "quota", "1234567").unwrap();
        assert!(
            run(&path, Job::Review(second))
                .err()
                .unwrap()
                .starts_with("preview_changed")
        );
    }
}
