//! Offline hardware fit probe and dated starter list for first-copy onboarding.
//! Never contacts a publisher, never approves a transfer, and never discloses
//! private paths or proxy credentials. The CLI can subsequently bind its
//! caller-supplied --config argument to local review suggestions.
use crate::{Config, Result};
use serde::Serialize;

pub const STARTER_LIST_DATE: &str = "2026-12-14";
pub const PUBLISHER_HOST: &str = "huggingface.co";

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct HardwareProbe {
    pub os: &'static str,
    pub arch: &'static str,
    pub cpu_threads: Option<usize>,
    pub total_memory_bytes: Option<u64>,
    pub available_memory_bytes: Option<u64>,
    pub memory_status: &'static str,
    pub gpu_vram_bytes: Option<u64>,
    pub gpu_status: &'static str,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct StarterModel {
    pub id: &'static str,
    pub repo_id: &'static str,
    pub role: &'static str,
    pub rush_stage: &'static str,
    pub suggested_profile: &'static str,
    pub approx_disk_bytes: u64,
    pub min_ram_bytes: u64,
    pub summary: &'static str,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct StarterAssessment {
    pub id: &'static str,
    pub repo_id: &'static str,
    pub role: &'static str,
    pub rush_stage: &'static str,
    pub suggested_profile: &'static str,
    pub approx_disk_bytes: u64,
    pub min_ram_bytes: u64,
    pub summary: &'static str,
    pub disk_fit: &'static str,
    pub memory_fit: &'static str,
    pub custody_status: &'static str,
    pub offline_task: &'static str,
    pub review_command: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_args: Option<Vec<String>>,
    pub license_checked: bool,
    pub availability_checked: bool,
    pub transfer_authorized: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct StarterReport {
    pub schema_version: u32,
    pub status: &'static str,
    pub starter_list_date: &'static str,
    pub publisher_host: &'static str,
    pub network_route: &'static str,
    pub hardware: HardwareProbe,
    pub available_disk_bytes: Option<u64>,
    pub reserve_bytes: Option<u64>,
    pub storage_limit_bytes: Option<u64>,
    pub remaining_storage_bytes: Option<u64>,
    pub device_summary: String,
    pub entries: Vec<StarterAssessment>,
    pub local_folder_guidance: &'static str,
    pub network_contact: bool,
    pub transfer_authorized: bool,
}

pub const STARTER_MODELS: &[StarterModel] = &[
    StarterModel {
        id: "tiny-cpu",
        repo_id: "HuggingFaceTB/SmolLM2-135M-Instruct",
        role: "text",
        rush_stage: "first_minutes",
        suggested_profile: "publisher-safetensors-v1",
        approx_disk_bytes: 350_000_000,
        min_ram_bytes: 1_000_000_000,
        summary: "Tiny text model for verifying an offline workflow on CPU-only or constrained hosts.",
    },
    StarterModel {
        id: "small-text",
        repo_id: "Qwen/Qwen2.5-0.5B-Instruct",
        role: "text",
        rush_stage: "first_minutes",
        suggested_profile: "publisher-safetensors-v1",
        approx_disk_bytes: 1_100_000_000,
        min_ram_bytes: 2_000_000_000,
        summary: "Small instruction-following text model with a modest disk and memory footprint.",
    },
    StarterModel {
        id: "general-text",
        repo_id: "Qwen/Qwen2.5-3B-Instruct",
        role: "text",
        rush_stage: "first_hours",
        suggested_profile: "publisher-safetensors-v1",
        approx_disk_bytes: 6_500_000_000,
        min_ram_bytes: 8_000_000_000,
        summary: "Compact general-purpose text model suited to laptops and small servers with 8 GB+ RAM.",
    },
];

/// Parse `MemTotal` and `MemAvailable` (in KiB) from `/proc/meminfo` text.
pub fn parse_proc_meminfo(text: &str) -> (Option<u64>, Option<u64>) {
    let mut total = None;
    let mut available = None;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            total = parse_kib_field(rest);
        } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
            available = parse_kib_field(rest);
        }
    }
    (total, available)
}

fn parse_kib_field(rest: &str) -> Option<u64> {
    let mut parts = rest.split_whitespace();
    let count: u64 = parts.next()?.parse().ok()?;
    let unit = parts.next().unwrap_or("kB");
    if unit.eq_ignore_ascii_case("kB") {
        count.checked_mul(1024)
    } else {
        None
    }
}

/// Parse a non-negative integer byte count from a Linux sysfs file.
pub fn parse_sysfs_u64(text: &str) -> Option<u64> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    trimmed.parse::<u64>().ok().filter(|&v| v > 0)
}

#[cfg(target_os = "linux")]
fn read_host_gpu_vram_from(drm_dir: &std::path::Path) -> Option<u64> {
    use std::io::Read;
    let Ok(entries) = std::fs::read_dir(drm_dir) else {
        return None;
    };
    let mut best: Option<u64> = None;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if !name_str.starts_with("card") || name_str.contains('-') {
            continue;
        }
        let vram_path = entry.path().join("device/mem_info_vram_total");
        let Ok(file) = std::fs::File::open(vram_path) else {
            continue;
        };
        let mut buf = String::new();
        if file.take(64).read_to_string(&mut buf).is_err() {
            continue;
        }
        if let Some(bytes) = parse_sysfs_u64(&buf) {
            best = Some(best.map_or(bytes, |prev| prev.max(bytes)));
        }
    }
    best
}

#[cfg(target_os = "linux")]
fn read_host_gpu_vram() -> Option<u64> {
    read_host_gpu_vram_from(std::path::Path::new("/sys/class/drm"))
}

#[cfg(not(target_os = "linux"))]
fn read_host_gpu_vram() -> Option<u64> {
    None
}

/// Probe local hardware offline without failing if memory or GPU VRAM is unreadable.
pub fn probe_hardware() -> HardwareProbe {
    let cpu_threads = std::thread::available_parallelism()
        .ok()
        .map(std::num::NonZeroUsize::get);
    let (total_memory_bytes, available_memory_bytes) = read_host_memory();
    let memory_status = if total_memory_bytes.is_some() {
        "measured"
    } else {
        "unknown"
    };
    let gpu_vram_bytes = read_host_gpu_vram();
    let gpu_status = if gpu_vram_bytes.is_some() {
        "measured"
    } else {
        "unknown"
    };
    HardwareProbe {
        os: std::env::consts::OS,
        arch: std::env::consts::ARCH,
        cpu_threads,
        total_memory_bytes,
        available_memory_bytes,
        memory_status,
        gpu_vram_bytes,
        gpu_status,
    }
}

#[cfg(target_os = "linux")]
fn read_host_memory() -> (Option<u64>, Option<u64>) {
    use std::io::Read;
    let Ok(file) = std::fs::File::open("/proc/meminfo") else {
        return (None, None);
    };
    let mut buf = String::new();
    if file.take(16 * 1024).read_to_string(&mut buf).is_err() {
        return (None, None);
    }
    parse_proc_meminfo(&buf)
}

#[cfg(not(target_os = "linux"))]
fn read_host_memory() -> (Option<u64>, Option<u64>) {
    (None, None)
}

pub fn assess_entry(
    entry: &StarterModel,
    hardware: &HardwareProbe,
    available_disk_bytes: Option<u64>,
    reserve_bytes: Option<u64>,
    storage_limit_bytes: Option<u64>,
) -> StarterAssessment {
    let disk_fit = if storage_limit_bytes.is_some_and(|limit| entry.approx_disk_bytes > limit) {
        "exceeds_limit"
    } else if let (Some(free), Some(reserve)) = (available_disk_bytes, reserve_bytes) {
        let usable = free.saturating_sub(reserve);
        if usable < entry.approx_disk_bytes {
            "exceeds_free"
        } else if storage_limit_bytes.is_none() {
            "unknown"
        } else if usable < entry.approx_disk_bytes.saturating_mul(2) {
            "tight"
        } else {
            "fits"
        }
    } else {
        "unknown"
    };

    let memory_fit = match hardware.total_memory_bytes {
        None => "unknown",
        Some(total) if total >= entry.min_ram_bytes => "likely_fits",
        Some(total) if total >= entry.min_ram_bytes / 2 => "tight",
        Some(_) => "insufficient",
    };

    StarterAssessment {
        id: entry.id,
        repo_id: entry.repo_id,
        role: entry.role,
        rush_stage: entry.rush_stage,
        suggested_profile: entry.suggested_profile,
        approx_disk_bytes: entry.approx_disk_bytes,
        min_ram_bytes: entry.min_ram_bytes,
        summary: entry.summary,
        disk_fit,
        memory_fit,
        custody_status: "vault_not_checked",
        offline_task: "untested",
        review_command: format!("modelprepper add {} --review", entry.repo_id),
        review_args: None,
        license_checked: false,
        availability_checked: false,
        transfer_authorized: false,
    }
}

/// Build an offline starter report using optional vault limits and route.
pub fn starter_report(config: Option<&Config>) -> Result<StarterReport> {
    let hardware = probe_hardware();
    let (route, available, reserve, limit, preserved_repos) = match config {
        Some(cfg) => {
            let route = crate::network::label(cfg.proxy());
            let mut view = cfg.clone();
            view.inspect_only = true;
            let status = crate::vault::overview(&view).ok();
            let preserved_repos = status.as_ref().map(|s| {
                s.preserved
                    .iter()
                    .map(|p| p.repo_id.to_ascii_lowercase())
                    .collect::<std::collections::BTreeSet<_>>()
            });
            let remaining = status
                .as_ref()
                .and_then(|s| s.summary.recorded_bytes)
                .map(|used| cfg.storage.max_stored_bytes.saturating_sub(used));
            let free = status.and_then(|st| {
                st.status
                    .volumes
                    .into_iter()
                    .find(|v| {
                        v.label == cfg.storage.default_volume
                            && !v.read_only
                            && v.state == "mounted"
                    })
                    .and_then(|v| v.available_bytes)
            });
            (
                route,
                free,
                Some(cfg.storage.min_free_bytes),
                remaining,
                preserved_repos,
            )
        }
        None => (crate::network::label(None), None, None, None, None),
    };
    let mut report = starter_report_with(hardware, route, available, reserve, limit);
    if let Some(repos) = preserved_repos {
        for entry in &mut report.entries {
            entry.custody_status = if repos.contains(&entry.repo_id.to_ascii_lowercase()) {
                "recorded_in_vault"
            } else {
                "not_in_vault"
            };
        }
    }
    report.storage_limit_bytes = config.map(|cfg| cfg.storage.max_stored_bytes);
    Ok(report)
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct CapabilityPack {
    pub id: &'static str,
    pub label: &'static str,
    pub target_min_ram_bytes: u64,
    pub approx_disk_bytes: u64,
    pub models: Vec<&'static str>,
    pub tool_guides: Vec<&'static str>,
    pub disk_fit: &'static str,
    pub memory_fit: &'static str,
    pub recommended_for_hardware: bool,
    pub review_commands: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_args: Option<Vec<Vec<String>>>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct CapabilityPackReport {
    pub schema_version: u32,
    pub status: &'static str,
    pub dated: &'static str,
    pub network_route: &'static str,
    pub hardware: HardwareProbe,
    pub recommended_pack_id: Option<&'static str>,
    pub packs: Vec<CapabilityPack>,
    pub ranked: bool,
    pub network_contact: bool,
    pub transfer_authorized: bool,
}

struct PackDef {
    id: &'static str,
    label: &'static str,
    min_ram: u64,
    disk: u64,
    models: &'static [&'static str],
    guides: &'static [&'static str],
}

const CAPABILITY_PACKS: &[PackDef] = &[
    PackDef {
        id: "minimal-cpu",
        label: "Minimal CPU verification pack",
        min_ram: 1_000_000_000,
        disk: 1_500_000_000,
        models: &[
            "HuggingFaceTB/SmolLM2-135M-Instruct",
            "Qwen/Qwen2.5-0.5B-Instruct",
        ],
        guides: &["run", "recover"],
    },
    PackDef {
        id: "laptop-8gb",
        label: "Laptop offline text and small-coding pack",
        min_ram: 8_000_000_000,
        disk: 8_000_000_000,
        models: &["Qwen/Qwen2.5-0.5B-Instruct", "Qwen/Qwen2.5-3B-Instruct"],
        guides: &["run", "coding", "recover"],
    },
    PackDef {
        id: "workstation-16gb",
        label: "Workstation full starter trio",
        min_ram: 16_000_000_000,
        disk: 10_000_000_000,
        models: &[
            "HuggingFaceTB/SmolLM2-135M-Instruct",
            "Qwen/Qwen2.5-0.5B-Instruct",
            "Qwen/Qwen2.5-3B-Instruct",
        ],
        guides: &["run", "agent", "coding", "recover"],
    },
];

/// Match dated hardware-tiered offline capability packs without ranking or
/// authorizing any download.
pub fn capability_packs(config: Option<&Config>) -> Result<CapabilityPackReport> {
    let starter = starter_report(config)?;
    Ok(capability_packs_with(
        starter.hardware,
        starter.network_route,
        starter.available_disk_bytes,
        starter.reserve_bytes,
        starter.remaining_storage_bytes,
    ))
}

pub fn capability_packs_with(
    hardware: HardwareProbe,
    network_route: &'static str,
    available_disk_bytes: Option<u64>,
    reserve_bytes: Option<u64>,
    remaining_storage_bytes: Option<u64>,
) -> CapabilityPackReport {
    let recommended_pack_id = hardware.total_memory_bytes.map(|ram| {
        if ram >= 16_000_000_000 {
            "workstation-16gb"
        } else if ram >= 8_000_000_000 {
            "laptop-8gb"
        } else {
            "minimal-cpu"
        }
    });
    let packs = CAPABILITY_PACKS
        .iter()
        .map(|def| {
            let dummy = StarterModel {
                id: def.id,
                repo_id: def.models[0],
                role: "pack",
                rush_stage: "first_hours",
                suggested_profile: "publisher-safetensors-v1",
                approx_disk_bytes: def.disk,
                min_ram_bytes: def.min_ram,
                summary: def.label,
            };
            let assessed = assess_entry(
                &dummy,
                &hardware,
                available_disk_bytes,
                reserve_bytes,
                remaining_storage_bytes,
            );
            CapabilityPack {
                id: def.id,
                label: def.label,
                target_min_ram_bytes: def.min_ram,
                approx_disk_bytes: def.disk,
                models: def.models.to_vec(),
                tool_guides: def.guides.to_vec(),
                disk_fit: assessed.disk_fit,
                memory_fit: assessed.memory_fit,
                recommended_for_hardware: recommended_pack_id == Some(def.id),
                review_args: None,
                review_commands: def
                    .models
                    .iter()
                    .map(|repo| format!("modelprepper add {repo} --review"))
                    .collect(),
            }
        })
        .collect();
    CapabilityPackReport {
        schema_version: 1,
        status: "capability_packs",
        dated: STARTER_LIST_DATE,
        network_route,
        hardware,
        recommended_pack_id,
        packs,
        ranked: false,
        network_contact: false,
        transfer_authorized: false,
    }
}

pub fn starter_report_with(
    hardware: HardwareProbe,
    network_route: &'static str,
    available_disk_bytes: Option<u64>,
    reserve_bytes: Option<u64>,
    storage_limit_bytes: Option<u64>,
) -> StarterReport {
    let entries: Vec<StarterAssessment> = STARTER_MODELS
        .iter()
        .map(|entry| {
            assess_entry(
                entry,
                &hardware,
                available_disk_bytes,
                reserve_bytes,
                storage_limit_bytes,
            )
        })
        .collect();
    let likely_fit_count = entries
        .iter()
        .filter(|e| e.memory_fit == "likely_fits")
        .count();
    let device_summary = if hardware.total_memory_bytes.is_none() {
        "Host memory is unknown; archive eligibility is set by your budget and never restricted by local hardware.".into()
    } else if likely_fit_count == 0 {
        "This host appears storage-only for the starter list; archive eligibility is never limited by local hardware so you can still save copies for other devices.".into()
    } else {
        format!(
            "{likely_fit_count} of {} starter entries likely fit host memory; archive eligibility stays governed by your budget so copies for larger devices can still be preserved.",
            entries.len()
        )
    };
    StarterReport {
        schema_version: 1,
        status: "starter_preview",
        starter_list_date: STARTER_LIST_DATE,
        publisher_host: PUBLISHER_HOST,
        network_route,
        hardware,
        available_disk_bytes,
        reserve_bytes,
        storage_limit_bytes,
        remaining_storage_bytes: storage_limit_bytes,
        device_summary,
        entries,
        local_folder_guidance: "Already have model files locally? Run `modelprepper add <repo> --review`, then `modelprepper verify-local --config <file> --plan <id> --path <dir>` and `modelprepper adopt --config <file> --plan <id> --path <dir> --copy`.",
        network_contact: false,
        transfer_authorized: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_proc_meminfo_and_sysfs_handle_valid_and_malformed_inputs() {
        let sample = "MemTotal:       16384000 kB\nMemFree:         2048000 kB\nMemAvailable:    8192000 kB\n";
        let (total, avail) = parse_proc_meminfo(sample);
        assert_eq!(total, Some(16_384_000 * 1024));
        assert_eq!(avail, Some(8_192_000 * 1024));

        assert_eq!(parse_proc_meminfo("MemTotal: bad kB\n"), (None, None));
        assert_eq!(parse_proc_meminfo("MemTotal: 100 MB\n"), (None, None));
        assert_eq!(parse_proc_meminfo(""), (None, None));

        assert_eq!(parse_sysfs_u64("17179869184\n"), Some(17_179_869_184));
        assert_eq!(parse_sysfs_u64("0\n"), None);
        assert_eq!(parse_sysfs_u64(""), None);
        assert_eq!(parse_sysfs_u64("not-a-number"), None);
    }

    #[test]
    fn starter_report_separates_known_and_unknown_memory_and_disk_fit() {
        let unknown_hw = HardwareProbe {
            os: "macos",
            arch: "aarch64",
            cpu_threads: Some(8),
            total_memory_bytes: None,
            available_memory_bytes: None,
            memory_status: "unknown",
            gpu_vram_bytes: None,
            gpu_status: "unknown",
        };
        let unknown = starter_report_with(unknown_hw, "direct", None, None, None);
        assert!(!unknown.network_contact);
        assert!(!unknown.transfer_authorized);
        assert_eq!(unknown.publisher_host, "huggingface.co");
        assert!(unknown.device_summary.contains("unknown"));
        assert!(unknown.entries.iter().all(|e| e.memory_fit == "unknown"));
        assert!(unknown.entries.iter().all(|e| e.disk_fit == "unknown"));
        assert!(unknown.entries.iter().all(|e| !e.license_checked));

        let constrained_hw = HardwareProbe {
            os: "linux",
            arch: "x86_64",
            cpu_threads: Some(4),
            total_memory_bytes: Some(4_000_000_000),
            available_memory_bytes: Some(2_000_000_000),
            memory_status: "measured",
            gpu_vram_bytes: Some(8_000_000_000),
            gpu_status: "measured",
        };
        // 3 GB free with 1 GB reserve -> 2 GB usable; 5 GB storage limit.
        let report = starter_report_with(
            constrained_hw,
            "socks5h",
            Some(3_000_000_000),
            Some(1_000_000_000),
            Some(5_000_000_000),
        );
        assert_eq!(report.network_route, "socks5h");
        assert!(report.device_summary.contains("2 of 3"));
        assert_eq!(report.entries[0].disk_fit, "fits");
        assert_eq!(report.entries[0].memory_fit, "likely_fits");
        assert_eq!(report.entries[1].disk_fit, "tight");
        assert_eq!(report.entries[1].memory_fit, "likely_fits");
        assert_eq!(report.entries[2].disk_fit, "exceeds_limit");
        assert_eq!(report.entries[2].memory_fit, "tight");

        // Tiny RAM (512 MB) and tiny free space (500 MB free, 400 MB reserve) -> insufficient + exceeds_free.
        let tiny_hw = HardwareProbe {
            os: "linux",
            arch: "x86_64",
            cpu_threads: Some(2),
            total_memory_bytes: Some(500_000_000),
            available_memory_bytes: Some(250_000_000),
            memory_status: "measured",
            gpu_vram_bytes: None,
            gpu_status: "unknown",
        };
        let tiny = starter_report_with(
            tiny_hw,
            "blocked",
            Some(500_000_000),
            Some(400_000_000),
            Some(10_000_000_000),
        );
        assert!(tiny.device_summary.contains("storage-only"));
        assert_eq!(tiny.entries[0].disk_fit, "exceeds_free");
        assert_eq!(tiny.entries[0].memory_fit, "tight");
        assert_eq!(tiny.entries[1].memory_fit, "insufficient");

        // Free space failure is reported even when remaining quota limit is unknown.
        let unknown_limit = starter_report_with(
            HardwareProbe {
                os: "linux",
                arch: "x86_64",
                cpu_threads: Some(4),
                total_memory_bytes: None,
                available_memory_bytes: None,
                memory_status: "unknown",
                gpu_vram_bytes: None,
                gpu_status: "unknown",
            },
            "direct",
            Some(500_000_000),
            Some(400_000_000),
            None,
        );
        assert_eq!(unknown_limit.entries[0].disk_fit, "exceeds_free");
    }

    #[test]
    fn probe_hardware_runs_offline_without_error() {
        let hw = probe_hardware();
        assert!(!hw.os.is_empty());
        assert!(!hw.arch.is_empty());
        assert!(matches!(hw.memory_status, "measured" | "unknown"));
        assert!(matches!(hw.gpu_status, "measured" | "unknown"));

        let no_vault = starter_report(None).unwrap();
        assert_eq!(no_vault.status, "starter_preview");
        assert!(no_vault.available_disk_bytes.is_none());
        let text_unknown = crate::present::render_starter(&no_vault, false, 80);
        assert!(text_unknown.contains("starter list"));
        assert!(text_unknown.contains("huggingface.co"));

        let known = starter_report_with(
            HardwareProbe {
                os: "linux",
                arch: "x86_64",
                cpu_threads: Some(4),
                total_memory_bytes: Some(8_000_000_000),
                available_memory_bytes: Some(4_000_000_000),
                memory_status: "measured",
                gpu_vram_bytes: Some(12_000_000_000),
                gpu_status: "measured",
            },
            "direct",
            Some(20_000_000_000),
            Some(1_000_000_000),
            Some(50_000_000_000),
        );
        let text_known = crate::present::render_starter(&known, true, 80);
        assert!(text_known.contains("disk free"));
        assert!(text_known.contains("gpu vram"));
        assert!(text_known.contains("verify-local"));
    }

    #[test]
    fn capability_packs_match_hardware_and_keep_manual_approval() {
        let low = capability_packs_with(
            HardwareProbe {
                os: "linux",
                arch: "x86_64",
                cpu_threads: Some(2),
                total_memory_bytes: Some(4_000_000_000),
                available_memory_bytes: Some(2_000_000_000),
                memory_status: "measured",
                gpu_vram_bytes: None,
                gpu_status: "unknown",
            },
            "direct",
            Some(10_000_000_000),
            Some(1_000_000_000),
            Some(20_000_000_000),
        );
        assert_eq!(low.recommended_pack_id, Some("minimal-cpu"));
        for pack in &low.packs {
            assert!(!pack.tool_guides.is_empty());
            for &id in &pack.tool_guides {
                let guide = crate::tool_guide::report(Some(id)).unwrap();
                assert_eq!(guide.guides[0].id, id);
            }
        }
        assert!(!low.ranked);
        assert!(!low.transfer_authorized);
        assert!(crate::present::render_capability_packs(&low, 80).contains("minimal-cpu"));

        let mid = capability_packs_with(
            HardwareProbe {
                os: "linux",
                arch: "x86_64",
                cpu_threads: Some(8),
                total_memory_bytes: Some(12_000_000_000),
                available_memory_bytes: Some(8_000_000_000),
                memory_status: "measured",
                gpu_vram_bytes: None,
                gpu_status: "unknown",
            },
            "direct",
            Some(40_000_000_000),
            Some(2_000_000_000),
            Some(50_000_000_000),
        );
        assert_eq!(mid.recommended_pack_id, Some("laptop-8gb"));

        let high = capability_packs_with(
            HardwareProbe {
                os: "linux",
                arch: "x86_64",
                cpu_threads: Some(16),
                total_memory_bytes: Some(32_000_000_000),
                available_memory_bytes: Some(24_000_000_000),
                memory_status: "measured",
                gpu_vram_bytes: None,
                gpu_status: "unknown",
            },
            "direct",
            Some(100_000_000_000),
            Some(10_000_000_000),
            Some(200_000_000_000),
        );
        assert_eq!(high.recommended_pack_id, Some("workstation-16gb"));

        let unknown = capability_packs(None).unwrap();
        assert_eq!(unknown.status, "capability_packs");
        assert!(!unknown.network_contact);
    }

    #[test]
    fn assess_entry_covers_disk_and_memory_fit_boundaries() {
        let entry = &STARTER_MODELS[0];
        let probe = |mem| HardwareProbe {
            os: "linux",
            arch: "x86_64",
            cpu_threads: Some(4),
            total_memory_bytes: mem,
            available_memory_bytes: mem,
            memory_status: if mem.is_some() { "measured" } else { "unknown" },
            gpu_vram_bytes: None,
            gpu_status: "unknown",
        };
        let d = entry.approx_disk_bytes;
        let m = entry.min_ram_bytes;

        let exceeds_limit = assess_entry(entry, &probe(None), Some(d * 4), Some(0), Some(d - 1));
        assert_eq!(exceeds_limit.disk_fit, "exceeds_limit");
        assert_eq!(exceeds_limit.memory_fit, "unknown");

        let exceeds_free = assess_entry(entry, &probe(Some(m / 4)), Some(d), Some(10), Some(d * 4));
        assert_eq!(exceeds_free.disk_fit, "exceeds_free");
        assert_eq!(exceeds_free.memory_fit, "insufficient");

        let no_limit = assess_entry(entry, &probe(Some(m / 2)), Some(d * 4), Some(0), None);
        assert_eq!(no_limit.disk_fit, "unknown");
        assert_eq!(no_limit.memory_fit, "tight");

        let tight = assess_entry(entry, &probe(Some(m)), Some(d + 10), Some(0), Some(d * 4));
        assert_eq!(tight.disk_fit, "tight");
        assert_eq!(tight.memory_fit, "likely_fits");

        let fits = assess_entry(entry, &probe(Some(m)), Some(d * 3), Some(0), Some(d * 4));
        assert_eq!(fits.disk_fit, "fits");

        let no_disk = assess_entry(entry, &probe(None), None, None, Some(d * 4));
        assert_eq!(no_disk.disk_fit, "unknown");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn read_host_gpu_vram_from_handles_sysfs_layouts() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert_eq!(read_host_gpu_vram_from(&root.join("missing")), None);

        let drm = root.join("drm");
        std::fs::create_dir_all(drm.join("renderD128/device")).unwrap();
        std::fs::write(drm.join("renderD128/device/mem_info_vram_total"), "99999").unwrap();
        std::fs::create_dir_all(drm.join("card0-DP-1/device")).unwrap();
        std::fs::write(drm.join("card0-DP-1/device/mem_info_vram_total"), "88888").unwrap();
        std::fs::create_dir_all(drm.join("card0/device")).unwrap();
        std::fs::write(drm.join("card0/device/mem_info_vram_total"), "not-a-num\n").unwrap();
        std::fs::create_dir_all(drm.join("card1")).unwrap();
        std::fs::create_dir_all(drm.join("card2/device")).unwrap();
        std::fs::write(drm.join("card2/device/mem_info_vram_total"), "0\n").unwrap();
        assert_eq!(read_host_gpu_vram_from(&drm), None);

        std::fs::create_dir_all(drm.join("card3/device")).unwrap();
        std::fs::write(drm.join("card3/device/mem_info_vram_total"), "4294967296\n").unwrap();
        std::fs::create_dir_all(drm.join("card4/device")).unwrap();
        std::fs::write(
            drm.join("card4/device/mem_info_vram_total"),
            "17179869184\n",
        )
        .unwrap();
        assert_eq!(read_host_gpu_vram_from(&drm), Some(17_179_869_184));
    }

    #[test]
    fn starter_report_separates_rush_stage_custody_and_untested_task() {
        let no_vault = starter_report(None).unwrap();
        assert_eq!(no_vault.entries[0].rush_stage, "first_minutes");
        assert_eq!(no_vault.entries[1].rush_stage, "first_minutes");
        assert_eq!(no_vault.entries[2].rush_stage, "first_hours");
        assert!(
            no_vault
                .entries
                .iter()
                .all(|e| e.custody_status == "vault_not_checked" && e.offline_task == "untested")
        );

        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let mut cfg = Config::default_for(root.join("catalog"), root.join("primary"));
        cfg.storage.min_free_bytes = 0;
        crate::vault::initialize(&cfg).unwrap();
        let src = root.join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("model.safetensors"), b"weights").unwrap();
        crate::vault::import_baseline(
            &cfg,
            &src,
            "Qwen/Qwen2.5-0.5B-Instruct",
            "0123456789abcdef0123456789abcdef01234567",
            "primary",
        )
        .unwrap();

        let with_vault = starter_report(Some(&cfg)).unwrap();
        assert_eq!(with_vault.entries[0].custody_status, "not_in_vault");
        assert_eq!(with_vault.entries[1].custody_status, "recorded_in_vault");
        assert_eq!(with_vault.entries[1].offline_task, "untested");
        assert_eq!(with_vault.entries[2].custody_status, "not_in_vault");
        let rendered = crate::present::render_starter(&with_vault, false, 100);
        assert!(rendered.contains("stage: first_minutes"));
        assert!(rendered.contains("custody: recorded_in_vault"));
        assert!(rendered.contains("offline task: untested"));
    }
}
