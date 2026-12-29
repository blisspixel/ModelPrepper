//! Compare offline preflights without executing recipes or inferring disk topology.
use crate::{
    Error, Result,
    cli::read_text,
    present::sanitize_terminal,
    readiness::{self, Recipe, Retention},
};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    path::PathBuf,
};

#[derive(Debug, clap::Args)]
pub struct Inputs {
    /// Local recipe JSON. Repeat once per copy, up to 32 times.
    #[arg(long, required = true)]
    recipe: Vec<PathBuf>,
    /// Model root for each recipe, in the same order.
    #[arg(long, required = true)]
    path: Vec<PathBuf>,
    /// Optional separate runtime roots, one per recipe with a retained runtime.
    #[arg(long)]
    runtime_root: Vec<PathBuf>,
    /// Storage failure label per recipe. Use MODEL:RUNTIME for separate roots.
    #[arg(long)]
    domain: Vec<String>,
    /// Hash retained files larger than 2 MiB as well.
    #[arg(long)]
    full_hash: bool,
}

#[derive(Serialize)]
pub(crate) struct Report {
    schema_version: u32,
    full_hash: bool,
    network_contact: bool,
    executed: bool,
    transfer_authorized: bool,
    vault_mutated: bool,
    physical_independence_checked: bool,
    recipes: Vec<CopyReport>,
    capabilities: BTreeMap<String, Coverage>,
    runtime_gaps: Vec<Gap>,
    guidance: &'static str,
}

#[derive(Serialize)]
struct CopyReport {
    copy: usize,
    model_domain: Option<String>,
    runtime_domain: Option<String>,
    target_os: String,
    target_arch: String,
    preflight: readiness::Report,
}

#[derive(Default, Serialize)]
struct Coverage {
    complete_copies: Vec<usize>,
    prior_task_passes: Vec<usize>,
    blocked_copies: Vec<usize>,
    /// Only domains whose loss eliminates every complete alternative.
    single_points_of_failure: Option<BTreeSet<String>>,
}

#[derive(Serialize)]
struct Gap {
    sha256: String,
    size_bytes: u64,
    copies: Vec<usize>,
    matching_runtime_copies: Vec<usize>,
    affected_capabilities: BTreeSet<String>,
}

fn invalid(msg: &str) -> Error {
    Error::new("invalid_survival_input", msg.to_owned())
}

fn domain_pair(label: &str, separate: bool) -> Result<(String, String)> {
    let (model, runtime) = match (label.split_once(':'), separate) {
        (Some(pair), true) => pair,
        (None, false) => (label, label),
        _ => {
            return Err(invalid(
                "use MODEL:RUNTIME with a separate runtime root and one label otherwise",
            ));
        }
    };
    for part in [model, runtime] {
        if part.is_empty()
            || part.len() > 64
            || !part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
        {
            return Err(invalid(
                "use 1 to 64 ASCII letters, digits, dots, underscores or hyphens per storage label",
            ));
        }
    }
    Ok((model.into(), runtime.into()))
}

pub(crate) fn inspect(inputs: Inputs) -> Result<Report> {
    let count = inputs.recipe.len();
    if !(1..=32).contains(&count)
        || inputs.path.len() != count
        || ![0, count].contains(&inputs.domain.len())
    {
        return Err(invalid(
            "provide 1 to 32 recipe and path pairs, with a domain for every pair or none",
        ));
    }
    let mut recipes = Vec::new();
    let mut capabilities = BTreeMap::<String, Coverage>::new();
    let mut gaps = BTreeMap::new();
    let mut roots = inputs.runtime_root.iter();
    let mut labels = BTreeMap::new();
    let mut seen = BTreeSet::new();
    let mut retained = BTreeMap::<_, Vec<usize>>::new();
    let separate = !inputs.runtime_root.is_empty();
    for (index, path) in inputs.path.iter().enumerate() {
        let copy = index + 1;
        let recipe = Recipe::parse(&read_text(&inputs.recipe[index])?)?;
        let artifact = &recipe.runtime.artifact;
        let root = if separate && artifact.retention == Retention::Retained {
            Some(
                roots
                    .next()
                    .ok_or_else(|| invalid("missing runtime root for retained artifact"))?
                    .as_path(),
            )
        } else {
            None
        };
        let (model_domain, runtime_domain) = inputs
            .domain
            .get(index)
            .map(|s| domain_pair(s, root.is_some()))
            .transpose()?
            .unzip();
        // Only resolve caller-provided roots. Never follow recipe-supplied names.
        let model = path.canonicalize().unwrap_or_else(|_| path.clone());
        let runtime = root.map_or_else(
            || model.clone(),
            |r| r.canonicalize().unwrap_or_else(|_| r.into()),
        );
        if !seen.insert((model.clone(), runtime.clone(), recipe.digest())) {
            return Err(invalid("duplicate recipe and storage roots"));
        }
        if let (Some(m), Some(r)) = (&model_domain, &runtime_domain) {
            let mut register = |key, domain: &String| {
                if labels
                    .insert(key, domain.clone())
                    .is_some_and(|prior| prior != *domain)
                {
                    return Err(invalid(
                        "one storage root or retained path cannot have different failure labels",
                    ));
                }
                Ok(())
            };
            register(model.clone(), m)?;
            for file in &recipe.model.files {
                if file.retention == Retention::Retained {
                    register(model.join(&file.path), m)?;
                }
            }
            if artifact.retention == Retention::Retained {
                register(runtime.clone(), r)?;
                register(runtime.join(&artifact.locator), r)?;
            }
        }
        let preflight = readiness::preflight_with_policy(
            &recipe,
            path,
            root,
            inputs.full_hash,
            None,
            None,
            crate::vault::SignaturePolicy::AllowLegacy,
            None,
        )?;
        for cap in &preflight.capabilities {
            let entry = capabilities.entry(cap.id.clone()).or_default();
            if cap.closure != "complete"
                || cap.integrity != "matched"
                || preflight.environment != "compatible"
                || preflight.rights != "declared_matched"
                || preflight.runtime_retention != "retained"
            {
                entry.blocked_copies.push(copy);
                continue;
            }
            entry.complete_copies.push(copy);
            if preflight.offline_readiness == "task_passed"
                && preflight
                    .recorded_drill
                    .as_ref()
                    .is_some_and(|d| d.capability == cap.id)
            {
                entry.prior_task_passes.push(copy);
            }
            // Losing a domain breaks all alternatives iff each depends on it.
            if let (Some(m), Some(r)) = (&model_domain, &runtime_domain) {
                let domains = BTreeSet::from([m.clone(), r.clone()]);
                match &mut entry.single_points_of_failure {
                    None => entry.single_points_of_failure = Some(domains),
                    Some(common) => common.retain(|label| domains.contains(label)),
                }
            }
        }
        if preflight.runtime_retention == "retained"
            && let (Some(sha), Some(size)) = (&artifact.sha256, artifact.size_bytes)
        {
            retained.entry((sha.clone(), size)).or_default().push(copy);
        }
        if matches!(preflight.runtime_retention, "missing" | "damaged")
            && !preflight
                .diagnostics
                .iter()
                .any(|d| d.scope == "runtime" && d.reason == "git_lfs_pointer")
            && let (Some(sha), Some(size)) = (&artifact.sha256, artifact.size_bytes)
        {
            let gap = gaps.entry((sha.clone(), size)).or_insert_with(|| Gap {
                sha256: sha.clone(),
                size_bytes: size,
                copies: vec![],
                matching_runtime_copies: vec![],
                affected_capabilities: BTreeSet::new(),
            });
            gap.copies.push(copy);
            gap.affected_capabilities.extend(recipe.capabilities);
        }
        recipes.push(CopyReport {
            copy,
            model_domain,
            runtime_domain,
            target_os: recipe.runtime.os,
            target_arch: recipe.runtime.arch,
            preflight,
        });
    }
    if roots.next().is_some() {
        return Err(invalid("extra runtime root without a retained artifact"));
    }
    for (key, gap) in &mut gaps {
        gap.matching_runtime_copies = retained.remove(key).unwrap_or_default();
    }
    Ok(Report {
        schema_version: 1,
        full_hash: inputs.full_hash,
        network_contact: false,
        executed: false,
        transfer_authorized: false,
        vault_mutated: false,
        physical_independence_checked: false,
        recipes,
        capabilities,
        runtime_gaps: gaps.into_values().collect(),
        guidance: "Complete means required files and runtime matched for this host with declared rights. Labels are owner assumptions. Prior drills are historical. No model was run.",
    })
}

pub(crate) fn render(report: &Report) -> String {
    let mut out = String::from("Offline survival by capability\n");
    for (id, c) in &report.capabilities {
        let risk = match &c.single_points_of_failure {
            None if c.complete_copies.is_empty() => "no complete copy".into(),
            None => "unknown storage".into(),
            Some(set) if set.is_empty() => "none declared in common".into(),
            Some(set) => set.iter().cloned().collect::<Vec<_>>().join(", "),
        };
        let _ = writeln!(
            out,
            "  {}  complete {:?}  blocked {:?}  prior task passes {:?}\n    Single points of failure: {}",
            sanitize_terminal(id),
            c.complete_copies,
            c.blocked_copies,
            c.prior_task_passes,
            risk
        );
    }
    for row in &report.recipes {
        let p = &row.preflight;
        let _ = writeln!(
            out,
            "  #{} {}  runtime {} ({})  host {}  rights {}  prior drill {}",
            row.copy,
            sanitize_terminal(&p.repo_id),
            sanitize_terminal(&p.runtime_name),
            p.runtime_retention,
            p.environment,
            p.rights,
            p.offline_readiness
        );
        for cap in &p.capabilities {
            let _ = writeln!(
                out,
                "    {}  {}  integrity {}",
                sanitize_terminal(&cap.id),
                cap.closure,
                cap.integrity
            );
            for reason in &cap.blocked_by {
                let _ = writeln!(
                    out,
                    "    {}  {}",
                    sanitize_terminal(&cap.id),
                    sanitize_terminal(reason)
                );
            }
        }
        for d in &p.diagnostics {
            let _ = writeln!(
                out,
                "    {}  {}  {}",
                sanitize_terminal(&d.path),
                d.reason,
                d.action
            );
        }
    }
    for gap in &report.runtime_gaps {
        let _ = writeln!(
            out,
            "  Runtime repair {}  {} bytes  copies {:?}  matching runtime in {:?}",
            gap.sha256, gap.size_bytes, gap.copies, gap.matching_runtime_copies
        );
    }
    out.push_str(report.guidance);
    out
}
