//! OS timer that runs one `watch` pass hourly, every 6 hours, daily or weekly.
//! It does not approve a transfer.
mod health;
use crate::{Error, Result};
pub(crate) use health::require_data_mount;
pub use health::system_health;
use sha2::{Digest, Sha256};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

const SERVICE: &str = "modelprepper-watch.service";
const TIMER: &str = "modelprepper-watch.timer";
const PLIST: &str = "com.modelprepper.watch.plist";
const TASK_FILE: &str = "ModelPrepper-Watch.xml";
const TASK_NAME: &str = r"\ModelPrepper\Watch";
const LABEL: &str = "com.modelprepper.watch";
const CALENDAR: &str = "Monday 00:05";

/// How often the timer runs one watch pass. Daily is the default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Frequency {
    Hourly,
    #[serde(rename = "6h")]
    SixHours,
    #[default]
    Daily,
    Weekly,
}

impl Frequency {
    pub const NAMES: &'static str = "hourly, 6h, daily, weekly";

    pub fn parse(text: &str) -> Result<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "hourly" | "1h" | "every hour" => Ok(Self::Hourly),
            "6h" | "6-hourly" | "every 6 hours" => Ok(Self::SixHours),
            "daily" | "24h" | "every day" => Ok(Self::Daily),
            "weekly" | "every week" => Ok(Self::Weekly),
            _ => Err(Error::new(
                "invalid_frequency",
                format!("check frequency must be one of {}", Self::NAMES),
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hourly => "hourly",
            Self::SixHours => "6h",
            Self::Daily => "daily",
            Self::Weekly => "weekly",
        }
    }

    /// When it runs, in UTC.
    pub fn calendar(self) -> &'static str {
        match self {
            Self::Hourly => "every hour at :05",
            Self::SixHours => "every 6 hours from 00:05",
            Self::Daily => "daily 00:05",
            Self::Weekly => CALENDAR,
        }
    }

    fn on_calendar(self) -> &'static str {
        match self {
            Self::Hourly => "*-*-* *:05:00 UTC",
            Self::SixHours => "*-*-* 00/6:05:00 UTC",
            Self::Daily => "*-*-* 00:05:00 UTC",
            Self::Weekly => "Mon *-*-* 00:05:00 UTC",
        }
    }

    fn word(self) -> &'static str {
        match self {
            Self::Hourly => "hourly",
            Self::SixHours => "6-hourly",
            Self::Daily => "daily",
            Self::Weekly => "weekly",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Host {
    Systemd,
    Launchd,
    TaskScheduler,
}

#[derive(Debug, Clone)]
pub struct SchedulePlan {
    pub host: Host,
    pub binary: PathBuf,
    pub config: PathBuf,
    pub stage: PathBuf,
    pub working_directory: PathBuf,
    pub unit_dir: PathBuf,
    pub uid: u32,
    pub frequency: Frequency,
    pub download_window_utc: String,
    pub watch_count: usize,
    pub config_digest: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ScheduleFile {
    pub name: String,
    pub path: String,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ScheduleReport {
    pub schema_version: u32,
    pub action: String,
    pub host: Host,
    pub command: Vec<String>,
    pub config: String,
    pub stage: String,
    pub working_directory: String,
    pub timezone: String,
    pub frequency: Frequency,
    pub calendar: String,
    pub download_window_utc: String,
    pub watch_count: usize,
    pub window_advice: String,
    pub process_limit: String,
    pub preview: String,
    pub files: Vec<ScheduleFile>,
    pub enable: Vec<Vec<String>>,
    pub remove: Vec<Vec<String>>,
    pub transfer_authorized: bool,
    pub workspace_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryOutput {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ScheduleStatus {
    pub schema_version: u32,
    pub host: Host,
    /// One of: "active", "paused", "drifted", "absent", "unverified".
    pub state: &'static str,
    pub installed: bool,
    pub enabled: Option<bool>,
    pub matches_config: bool,
    pub unit_files_present: bool,
    pub frequency: Frequency,
    pub calendar: String,
    pub download_window_utc: String,
    pub watch_count: usize,
    pub next_run: Option<String>,
    pub last_run: Option<String>,
    /// On systemd, last_run is a compatibility alias for the trigger.
    pub last_trigger: Option<String>,
    pub missed_check_guidance: String,
    pub preview: String,
    pub query_command: Vec<String>,
    pub transfer_authorized: bool,
    pub workspace_bytes: Option<u64>,
}

pub trait HostRunner {
    fn run(&mut self, program: &str, args: &[String]) -> io::Result<()>;

    fn query(&mut self, program: &str, args: &[String]) -> io::Result<QueryOutput> {
        match self.run(program, args) {
            Ok(()) => Ok(QueryOutput {
                success: true,
                stdout: String::new(),
                stderr: String::new(),
            }),
            Err(error) => Ok(QueryOutput {
                success: false,
                stdout: String::new(),
                stderr: error.to_string(),
            }),
        }
    }
}

pub struct SystemRunner;

impl HostRunner for SystemRunner {
    fn run(&mut self, program: &str, args: &[String]) -> io::Result<()> {
        let executable = resolve_host_program(program);
        let status = std::process::Command::new(&executable)
            .args(args)
            .status()?;
        if status.success() {
            Ok(())
        } else {
            Err(io::Error::other(format!("{program} exited {status}")))
        }
    }

    fn query(&mut self, program: &str, args: &[String]) -> io::Result<QueryOutput> {
        let executable = resolve_host_program(program);
        let output = std::process::Command::new(&executable)
            .args(args)
            .output()?;
        Ok(QueryOutput {
            success: output.status.success(),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        })
    }
}

#[cfg(unix)]
fn first_existing(candidates: &[&str], fallback: &str) -> PathBuf {
    candidates
        .iter()
        .find(|path| Path::new(path).is_file())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(fallback))
}

fn resolve_host_program(program: &str) -> PathBuf {
    #[cfg(windows)]
    if program == "schtasks"
        && let Some(root) = std::env::var_os("SystemRoot")
    {
        let candidate = PathBuf::from(root).join("System32").join("schtasks.exe");
        if candidate.is_file() {
            return candidate;
        }
    }
    #[cfg(target_os = "macos")]
    if program == "launchctl" {
        return first_existing(&["/bin/launchctl"], program);
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    match program {
        "systemctl" | "/usr/bin/systemctl" => {
            return first_existing(&["/usr/bin/systemctl", "/bin/systemctl"], "systemctl");
        }
        "findmnt" | "/usr/bin/findmnt" => {
            return first_existing(&["/usr/bin/findmnt", "/bin/findmnt"], "findmnt");
        }
        "journalctl" | "/usr/bin/journalctl" => {
            return first_existing(&["/usr/bin/journalctl", "/bin/journalctl"], "journalctl");
        }
        _ => {}
    }
    PathBuf::from(program)
}

pub fn current_host() -> Host {
    if cfg!(windows) {
        Host::TaskScheduler
    } else if cfg!(target_os = "macos") {
        Host::Launchd
    } else {
        Host::Systemd
    }
}

pub fn unit_directory(
    host: Host,
    home: Option<&Path>,
    xdg_config_home: Option<&Path>,
    local_app_data: Option<&Path>,
) -> Result<PathBuf> {
    match host {
        Host::Systemd => {
            if let Some(xdg) = xdg_config_home.filter(|path| !path.as_os_str().is_empty()) {
                return absolute_dir(xdg).map(|path| path.join("systemd/user"));
            }
            absolute_dir(home.ok_or_else(missing_home)?)
                .map(|path| path.join(".config/systemd/user"))
        }
        Host::Launchd => absolute_dir(home.ok_or_else(missing_home)?)
            .map(|path| path.join("Library/LaunchAgents")),
        Host::TaskScheduler => {
            if let Some(local) = local_app_data.filter(|path| !path.as_os_str().is_empty()) {
                return absolute_dir(local).map(|path| path.join("ModelPrepper/schedule"));
            }
            absolute_dir(home.ok_or_else(missing_home)?)
                .map(|path| path.join("AppData/Local/ModelPrepper/schedule"))
        }
    }
}

pub fn preview(plan: &SchedulePlan) -> Result<ScheduleReport> {
    let mut report = render(plan)?;
    report.action = "preview".to_owned();
    report.preview = digest(&report, &plan.config_digest);
    Ok(report)
}

pub fn install(
    plan: &SchedulePlan,
    preview_hex: &str,
    runner: &mut dyn HostRunner,
) -> Result<ScheduleReport> {
    let mut report = preview(plan)?;
    if preview_hex != report.preview {
        return Err(Error::new(
            "schedule_preview_mismatch",
            "the preview digest does not match this timer",
        ));
    }
    let mut written = Vec::new();
    for file in &report.files {
        let path = Path::new(&file.path);
        let previous = previous_unit(path).and_then(|prior| {
            write_unit(path, &file.body)?;
            Ok(prior)
        });
        match previous {
            Ok(prior) => written.push((file, prior)),
            Err(error) => return Err(rollback(&written, error)),
        }
    }
    // launchd bootstrap fails when the label is already loaded. A missing
    // agent makes bootout fail, and that is not an install failure.
    let mut launchd_was_loaded = false;
    if plan.host == Host::Launchd
        && let Some(boot) = report.remove.first()
    {
        launchd_was_loaded = run_one(runner, boot).is_ok();
    }
    if let Err(error) = run_all(runner, &report.enable) {
        let had_prior = written.iter().any(|(_, prior)| prior.is_some());
        let rollback_err = rollback(&written, error);
        if plan.host == Host::Systemd {
            let reload = words(&["systemctl", "--user", "daemon-reload"]);
            let _ = run_one(runner, &reload);
        } else if plan.host == Host::Launchd
            && had_prior
            && launchd_was_loaded
            && let Some(enable) = report.enable.first()
        {
            let _ = run_one(runner, enable);
        }
        return Err(rollback_err);
    }
    report.action = "installed".to_owned();
    Ok(report)
}

/// Inspect the host scheduler state and compare on-disk unit files against the
/// desired preview without modifying any files or enabling any timer.
pub fn status(plan: &SchedulePlan, runner: &mut dyn HostRunner) -> Result<ScheduleStatus> {
    let desired = preview(plan)?;
    let mut present_count = 0usize;
    let mut matches_config = !desired.files.is_empty();
    for file in &desired.files {
        let path = Path::new(&file.path);
        match previous_unit(path) {
            Ok(Some(existing)) => {
                present_count += 1;
                if existing != file.body {
                    matches_config = false;
                }
            }
            Ok(None) => {
                matches_config = false;
            }
            Err(_) => {
                present_count += 1;
                matches_config = false;
            }
        }
    }
    let unit_files_present = present_count > 0;
    if present_count != desired.files.len() {
        matches_config = false;
    }

    let query_command = status_command(plan.host, plan.uid);
    let output = query_one(runner, &query_command)
        .map_err(|error| failed("schedule_status_failed", &error))?;

    let (installed, enabled, next_run, last_run, raw_active, query_verified) =
        parse_host_status(plan.host, &output, unit_files_present);

    let state = if !query_verified {
        "unverified"
    } else if !installed && !unit_files_present {
        "absent"
    } else if raw_active {
        if matches_config { "active" } else { "drifted" }
    } else if enabled == Some(false) {
        "paused"
    } else {
        "unverified"
    };

    let missed_check_guidance = match state {
        "absent" => "No host timer is installed. Run `modelprepper schedule preview` and `schedule install` to enable scheduled watch passes.".into(),
        "paused" => "Timer is paused. Run `modelprepper schedule resume` to re-enable it, or run `modelprepper watch` manually to catch up on missed checks.".into(),
        "drifted" => "Installed timer files differ from your current configuration. Run `modelprepper schedule preview` and reinstall with the new digest.".into(),
        "active" => {
            if last_run.is_none() {
                "No trigger was recorded. Check the host logs before running watch manually.".into()
            } else {
                "A timer event cannot confirm that watch started or succeeded. Check the host logs.".into()
            }
        }
        _ => "Host scheduler state could not be confirmed. Check the host scheduler directly before relying on unattended checks.".into(),
    };

    Ok(ScheduleStatus {
        schema_version: 1,
        host: plan.host,
        state,
        installed: installed || unit_files_present,
        enabled,
        matches_config,
        unit_files_present,
        frequency: desired.frequency,
        calendar: desired.calendar,
        download_window_utc: desired.download_window_utc,
        watch_count: desired.watch_count,
        next_run,
        last_trigger: if plan.host == Host::Systemd {
            last_run.clone()
        } else {
            None
        },
        last_run,
        missed_check_guidance,
        preview: desired.preview,
        query_command,
        transfer_authorized: false,
        workspace_bytes: None,
    })
}

/// Pause an installed timer without deleting its unit files.
pub fn pause(
    host: Host,
    unit_dir: &Path,
    uid: u32,
    runner: &mut dyn HostRunner,
) -> Result<ScheduleReport> {
    let unit_dir = absolute_dir(unit_dir)?;
    let names = file_names(host);
    let paths: Vec<PathBuf> = names.iter().map(|name| unit_dir.join(name)).collect();
    let mut any_unit = false;
    for path in &paths {
        if previous_unit(path)
            .map_err(|error| failed("schedule_pause_failed", &error))?
            .is_some()
        {
            any_unit = true;
        }
    }
    if !any_unit {
        return Err(Error::new(
            "schedule_not_installed",
            "no ModelPrepper timer files are installed to pause",
        ));
    }
    let commands = pause_commands(host, uid);
    run_all(runner, &commands).map_err(|error| failed("schedule_pause_failed", &error))?;
    Ok(blank_report(host, "paused", commands))
}

/// Resume a previously installed timer using its existing unit files on disk.
pub fn resume(
    host: Host,
    unit_dir: &Path,
    uid: u32,
    runner: &mut dyn HostRunner,
) -> Result<ScheduleReport> {
    let unit_dir = absolute_dir(unit_dir)?;
    let names = file_names(host);
    let paths: Vec<PathBuf> = names.iter().map(|name| unit_dir.join(name)).collect();
    for path in &paths {
        if previous_unit(path)
            .map_err(|error| failed("schedule_resume_failed", &error))?
            .is_none()
        {
            return Err(Error::new(
                "schedule_not_installed",
                "installed ModelPrepper timer files are missing; preview and install again",
            ));
        }
    }
    let commands = resume_commands(host, uid, &paths)?;
    if host == Host::Launchd {
        // launchd bootstrap fails if already loaded; query first so resume is idempotent.
        let check = status_command(host, uid);
        if query_one(runner, &check).is_ok_and(|out| out.success) {
            let mut report = blank_report(host, "resumed", Vec::new());
            report.enable = commands;
            return Ok(report);
        }
    }
    run_all(runner, &commands).map_err(|error| failed("schedule_resume_failed", &error))?;
    let mut report = blank_report(host, "resumed", Vec::new());
    report.enable = commands;
    Ok(report)
}

pub fn remove(
    host: Host,
    unit_dir: &Path,
    uid: u32,
    runner: &mut dyn HostRunner,
) -> Result<ScheduleReport> {
    let unit_dir = absolute_dir(unit_dir)?;
    let names = file_names(host);
    let paths: Vec<PathBuf> = names.iter().map(|name| unit_dir.join(name)).collect();
    let existed = paths.iter().any(|path| path.exists());
    let commands = remove_commands(host, uid, &paths);
    // Disable before deleting so a failed host command leaves existing files in place.
    // When no unit files exist on disk, a missing-timer exit from the host is treated as absent.
    // On launchd, a paused timer is already unloaded, so confirm via `launchctl print` before failing.
    if let Some(disable) = commands.first() {
        let result = run_one(runner, disable);
        if existed && let Err(error) = result {
            let already_unloaded = host == Host::Launchd
                && query_one(runner, &status_command(host, uid)).is_ok_and(|out| {
                    let err = out.stderr.to_ascii_lowercase();
                    !out.success
                        && (err.contains("could not find service")
                            || err.contains("not loaded")
                            || err.contains("no such"))
                });
            if !already_unloaded {
                return Err(failed("schedule_remove_failed", &error));
            }
        }
    }
    let mut deleted = false;
    for path in &paths {
        match fs::remove_file(path) {
            Ok(()) => deleted = true,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(failed("schedule_remove_failed", &error)),
        }
    }
    if (deleted || existed)
        && let Some(reload) = commands.get(1)
        && let Err(error) = run_one(runner, reload)
    {
        return Err(Error::new(
            "schedule_remove_failed",
            format!("unit files were removed; {error}"),
        ));
    }
    Ok(blank_report(
        host,
        if deleted || existed {
            "removed"
        } else {
            "absent"
        },
        commands,
    ))
}

// Compare nominal starts only. A host may wake late or skip a run entirely.
fn window_advice(plan: &SchedulePlan) -> Result<String> {
    let window = &plan.download_window_utc;
    crate::download_window::validate(window)?;
    if plan.watch_count == 0 {
        return Ok("No watches configured. Add a watch before scheduling checks.".into());
    }
    if crate::download_window::is_always(window) {
        return Ok("New download segments can start at any hour if approved.".into());
    }
    let mac = plan.host == Host::Launchd;
    let step = match plan.frequency {
        Frequency::Hourly | Frequency::SixHours if mac => {
            return Ok(
                "Interval timer. Start times vary and may miss your UTC download hours.".into(),
            );
        }
        Frequency::Hourly => 1,
        Frequency::SixHours => 6,
        Frequency::Daily | Frequency::Weekly => 24,
    };
    let start = if mac && plan.frequency == Frequency::Weekly {
        2
    } else {
        0
    };
    let mut overlap = false;
    for hour in (start..24u64).step_by(step) {
        overlap |= crate::download_window::allows(window, hour * 3600 + 300)?;
    }
    let mut message = if overlap {
        "At least one planned start falls inside download hours. Delays can still prevent a transfer."
    } else {
        "All planned starts fall outside download hours. Change the frequency or window to allow scheduled downloads."
    }.to_string();
    if mac {
        message.push_str(" Recheck after local clock offset changes.");
    }
    Ok(message)
}

fn render(plan: &SchedulePlan) -> Result<ScheduleReport> {
    let binary = absolute_text(&plan.binary)?;
    let config = absolute_text(&plan.config)?;
    let stage = absolute_text(&plan.stage)?;
    let working_directory = absolute_text(&plan.working_directory)?;
    let unit_dir = absolute_dir(&plan.unit_dir)?;
    let command = vec![
        binary.clone(),
        "watch".to_owned(),
        "--config".to_owned(),
        config.clone(),
        "--stage".to_owned(),
        stage.clone(),
    ];
    let (timezone, calendar, process_limit, files, enable, remove) = match plan.host {
        Host::Systemd => systemd(&command, &working_directory, &unit_dir, plan.frequency)?,
        Host::Launchd => launchd(
            &command,
            &working_directory,
            &unit_dir,
            plan.uid,
            local_utc_offset_minutes()?,
            plan.frequency,
        )?,
        Host::TaskScheduler => task(&command, &working_directory, &unit_dir, plan.frequency)?,
    };
    Ok(ScheduleReport {
        schema_version: 1,
        action: String::new(),
        host: plan.host,
        command,
        config,
        stage,
        working_directory,
        timezone,
        frequency: plan.frequency,
        download_window_utc: plan.download_window_utc.clone(),
        watch_count: plan.watch_count,
        window_advice: window_advice(plan)?,
        calendar,
        process_limit,
        preview: String::new(),
        files,
        enable,
        remove,
        transfer_authorized: false,
        workspace_bytes: None,
    })
}

fn systemd(
    command: &[String],
    working_directory: &str,
    unit_dir: &Path,
    frequency: Frequency,
) -> Result<Unit> {
    if working_directory.ends_with('\\')
        || working_directory
            .chars()
            .last()
            .is_some_and(char::is_whitespace)
    {
        return Err(Error::new(
            "schedule_unreadable",
            "systemd working directory cannot end with a backslash or whitespace",
        ));
    }
    let exec = command
        .iter()
        .map(|arg| systemd_arg(arg))
        .collect::<Vec<_>>()
        .join(" ");
    let service = format!(
        "[Unit]\nDescription=ModelPrepper {word} watch\n\n[Service]\nType=oneshot\nTimeoutStartSec=12h\nWorkingDirectory={workdir}\nExecStart={exec}\n# This timer runs watch once. It does not approve a transfer.\n",
        word = frequency.word(),
        workdir = systemd_workdir(working_directory),
    );
    // A oneshot service does not start again while a pass is still running.
    let timer = format!(
        "[Unit]\nDescription=ModelPrepper {word} watch\n\n[Timer]\nOnCalendar={calendar}\nPersistent=true\nUnit=modelprepper-watch.service\n\n[Install]\nWantedBy=timers.target\n",
        word = frequency.word(),
        calendar = frequency.on_calendar(),
    );
    let files = vec![
        file(unit_dir, SERVICE, service),
        file(unit_dir, TIMER, timer),
    ];
    let enable = vec![
        words(&["systemctl", "--user", "daemon-reload"]),
        words(&["systemctl", "--user", "enable", "--now", TIMER]),
    ];
    let remove = vec![
        words(&["systemctl", "--user", "disable", "--now", TIMER]),
        words(&["systemctl", "--user", "daemon-reload"]),
    ];
    Ok((
        "UTC".to_owned(),
        frequency.calendar().to_owned(),
        "12h".to_owned(),
        files,
        enable,
        remove,
    ))
}

/// Convert 00:05 UTC to local `(hour, minute)` for a daily launchd trigger.
fn launchd_local_daily(utc_offset_minutes: i32) -> (u8, u8) {
    let local = (5 + utc_offset_minutes).rem_euclid(1440);
    ((local / 60) as u8, (local % 60) as u8)
}

/// Convert Monday 02:05 UTC to `(weekday, hour, minute)` in local time for
/// launchd `StartCalendarInterval`, where `weekday` is 0=Sunday..6=Saturday.
/// Anchoring at 02:05 UTC keeps the trigger inside Monday UTC even across a
/// +-1 hour daylight-saving shift.
fn launchd_local_schedule(utc_offset_minutes: i32) -> (u8, u8, u8) {
    const MONDAY_02_05_UTC_MINUTE: i32 = 1440 + 2 * 60 + 5;
    const WEEK_MINUTES: i32 = 7 * 1440;
    let local = (MONDAY_02_05_UTC_MINUTE + utc_offset_minutes).rem_euclid(WEEK_MINUTES);
    let weekday = (local / 1440) as u8;
    let rem = local % 1440;
    let hour = (rem / 60) as u8;
    let minute = (rem % 60) as u8;
    (weekday, hour, minute)
}

fn weekday_name(weekday: u8) -> &'static str {
    match weekday {
        0 => "Sunday",
        1 => "Monday",
        2 => "Tuesday",
        3 => "Wednesday",
        4 => "Thursday",
        5 => "Friday",
        _ => "Saturday",
    }
}

fn local_utc_offset_minutes() -> Result<i32> {
    let conn = rusqlite::Connection::open_in_memory().map_err(|error| {
        Error::new(
            "invalid_clock",
            format!("could not read local timezone offset: {error}"),
        )
    })?;
    let seconds: i64 = conn
        .query_row(
            "SELECT CAST(strftime('%s', 'now', 'localtime') AS INTEGER) - CAST(strftime('%s', 'now') AS INTEGER)",
            [],
            |row| row.get(0),
        )
        .map_err(|error| {
            Error::new(
                "invalid_clock",
                format!("could not read local timezone offset: {error}"),
            )
        })?;
    i32::try_from(seconds / 60)
        .map_err(|_| Error::new("invalid_clock", "local timezone offset out of range"))
}

fn launchd(
    command: &[String],
    working_directory: &str,
    unit_dir: &Path,
    uid: u32,
    utc_offset_minutes: i32,
    frequency: Frequency,
) -> Result<Unit> {
    // launchd does not start a job again while it is still running.
    let (trigger, calendar) = match frequency {
        Frequency::Weekly => {
            let (weekday, hour, minute) = launchd_local_schedule(utc_offset_minutes);
            (
                format!(
                    "  <key>StartCalendarInterval</key>\n  <dict>\n    <key>Weekday</key>\n    <integer>{weekday}</integer>\n    <key>Hour</key>\n    <integer>{hour}</integer>\n    <key>Minute</key>\n    <integer>{minute}</integer>\n  </dict>\n"
                ),
                format!(
                    "{} {:02}:{:02} (Monday 02:05 UTC)",
                    weekday_name(weekday),
                    hour,
                    minute
                ),
            )
        }
        Frequency::Daily => {
            let (hour, minute) = launchd_local_daily(utc_offset_minutes);
            (
                format!(
                    "  <key>StartCalendarInterval</key>\n  <dict>\n    <key>Hour</key>\n    <integer>{hour}</integer>\n    <key>Minute</key>\n    <integer>{minute}</integer>\n  </dict>\n"
                ),
                format!("daily {hour:02}:{minute:02} local (00:05 UTC at the current offset)"),
            )
        }
        Frequency::Hourly | Frequency::SixHours => {
            let seconds = if frequency == Frequency::Hourly {
                3600
            } else {
                21600
            };
            (
                format!("  <key>StartInterval</key>\n  <integer>{seconds}</integer>\n"),
                frequency
                    .calendar()
                    .replace(" at :05", "")
                    .replace(" from 00:05", ""),
            )
        }
    };
    let args = command
        .iter()
        .map(|arg| format!("    <string>{}</string>\n", xml_text(arg)))
        .collect::<String>();
    let body = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n  <key>Label</key>\n  <string>{LABEL}</string>\n  <key>ProgramArguments</key>\n  <array>\n{args}  </array>\n  <key>WorkingDirectory</key>\n  <string>{}</string>\n  <key>RunAtLoad</key>\n  <false/>\n{trigger}</dict>\n</plist>\n<!-- This agent runs watch once. It does not approve a transfer. -->\n",
        xml_text(working_directory),
    );
    let plist_text = absolute_text(&unit_dir.join(PLIST))?;
    let domain = format!("gui/{uid}");
    let target = format!("{domain}/{LABEL}");
    let files = vec![file(unit_dir, PLIST, body)];
    let enable = vec![words(&["launchctl", "bootstrap", &domain, &plist_text])];
    let remove = vec![words(&["launchctl", "bootout", &target])];
    Ok((
        "local".to_owned(),
        calendar,
        "none".to_owned(),
        files,
        enable,
        remove,
    ))
}

fn task(
    command: &[String],
    working_directory: &str,
    unit_dir: &Path,
    frequency: Frequency,
) -> Result<Unit> {
    // IgnoreNew keeps a running pass from overlapping the next trigger.
    let trigger = match frequency {
        Frequency::Weekly => {
            "      <StartBoundary>2026-01-05T00:05:00Z</StartBoundary>\n      <Enabled>true</Enabled>\n      <ScheduleByWeek>\n        <DaysOfWeek><Monday/></DaysOfWeek>\n        <WeeksInterval>1</WeeksInterval>\n      </ScheduleByWeek>\n"
        }
        Frequency::Daily => {
            "      <StartBoundary>2026-01-05T00:05:00Z</StartBoundary>\n      <Enabled>true</Enabled>\n      <ScheduleByDay>\n        <DaysInterval>1</DaysInterval>\n      </ScheduleByDay>\n"
        }
        Frequency::SixHours => {
            "      <Repetition>\n        <Interval>PT6H</Interval>\n        <Duration>P1D</Duration>\n      </Repetition>\n      <StartBoundary>2026-01-05T00:05:00Z</StartBoundary>\n      <Enabled>true</Enabled>\n      <ScheduleByDay>\n        <DaysInterval>1</DaysInterval>\n      </ScheduleByDay>\n"
        }
        Frequency::Hourly => {
            "      <Repetition>\n        <Interval>PT1H</Interval>\n        <Duration>P1D</Duration>\n      </Repetition>\n      <StartBoundary>2026-01-05T00:05:00Z</StartBoundary>\n      <Enabled>true</Enabled>\n      <ScheduleByDay>\n        <DaysInterval>1</DaysInterval>\n      </ScheduleByDay>\n"
        }
    };
    let binary = windows_clean_path(&command[0]);
    let arguments = command[1..]
        .iter()
        .map(|arg| windows_arg(&windows_clean_path(arg)))
        .collect::<Vec<_>>()
        .join(" ");
    let clean_workdir = windows_clean_path(working_directory);
    let body = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Task version=\"1.2\" xmlns=\"http://schemas.microsoft.com/windows/2004/02/mit/task\">\n  <RegistrationInfo><URI>{TASK_NAME}</URI></RegistrationInfo>\n  <Triggers>\n    <CalendarTrigger>\n{trigger}    </CalendarTrigger>\n  </Triggers>\n  <Principals>\n    <Principal>\n      <LogonType>InteractiveToken</LogonType>\n      <RunLevel>LeastPrivilege</RunLevel>\n    </Principal>\n  </Principals>\n  <Settings>\n    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>\n    <StartWhenAvailable>true</StartWhenAvailable>\n    <ExecutionTimeLimit>PT12H</ExecutionTimeLimit>\n    <Enabled>true</Enabled>\n  </Settings>\n  <Actions Context=\"Author\">\n    <Exec>\n      <Command>{}</Command>\n      <Arguments>{}</Arguments>\n      <WorkingDirectory>{}</WorkingDirectory>\n    </Exec>\n  </Actions>\n</Task>\n<!-- This task runs watch once. It does not approve a transfer. -->\n",
        xml_text(&windows_arg(&binary)),
        xml_text(&arguments),
        xml_text(&clean_workdir),
    );
    let xml_path = windows_clean_path(&absolute_text(&unit_dir.join(TASK_FILE))?);
    let files = vec![file(unit_dir, TASK_FILE, body)];
    let enable = vec![words(&[
        "schtasks", "/Create", "/TN", TASK_NAME, "/XML", &xml_path, "/F",
    ])];
    let remove = vec![words(&["schtasks", "/Delete", "/TN", TASK_NAME, "/F"])];
    Ok((
        "UTC".to_owned(),
        frequency.calendar().to_owned(),
        "12h".to_owned(),
        files,
        enable,
        remove,
    ))
}

type Unit = (
    String,
    String,
    String,
    Vec<ScheduleFile>,
    Vec<Vec<String>>,
    Vec<Vec<String>>,
);

fn file(dir: &Path, name: &str, body: String) -> ScheduleFile {
    ScheduleFile {
        name: name.to_owned(),
        path: dir.join(name).to_string_lossy().into_owned(),
        body,
    }
}

fn blank_report(host: Host, action: &str, remove: Vec<Vec<String>>) -> ScheduleReport {
    ScheduleReport {
        schema_version: 1,
        action: action.to_owned(),
        host,
        command: Vec::new(),
        config: String::new(),
        stage: String::new(),
        working_directory: String::new(),
        timezone: String::new(),
        frequency: Frequency::default(),
        download_window_utc: String::new(),
        watch_count: 0,
        window_advice: String::new(),
        calendar: String::new(),
        process_limit: String::new(),
        preview: String::new(),
        files: Vec::new(),
        enable: Vec::new(),
        remove,
        transfer_authorized: false,
        workspace_bytes: None,
    }
}

fn digest(report: &ScheduleReport, config_digest: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"modelprepper.schedule.v2\0");
    hasher.update(config_digest.as_bytes());
    hasher.update(b"\0");
    hasher.update(report.download_window_utc.as_bytes());
    hasher.update(b"\0");
    hasher.update(host_name(report.host).as_bytes());
    hasher.update(b"\n");
    hasher.update(report.timezone.as_bytes());
    hasher.update(b"\n");
    hasher.update(report.calendar.as_bytes());
    hasher.update(b"\n");
    hasher.update(report.process_limit.as_bytes());
    hasher.update(b"\n");
    for arg in &report.command {
        hasher.update(arg.as_bytes());
        hasher.update(b"\0");
    }
    hasher.update(b"\n");
    for file in &report.files {
        hasher.update(file.name.as_bytes());
        hasher.update(b"\n");
        hasher.update(file.path.as_bytes());
        hasher.update(b"\n");
        hasher.update(file.body.as_bytes());
        hasher.update(b"\n");
    }
    for command in report.enable.iter().chain(&report.remove) {
        for arg in command {
            hasher.update(arg.as_bytes());
            hasher.update(b"\0");
        }
        hasher.update(b"\n");
    }
    crate::integrity::hex(&hasher.finalize())
}

fn systemd_workdir(dir: &str) -> String {
    dir.replace('%', "%%")
}

fn systemd_arg(arg: &str) -> String {
    let simple = !arg.is_empty()
        && arg.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '_' | '-' | ':' | '+' | '@')
        });
    if simple {
        return arg.to_owned();
    }
    let mut out = String::from("\"");
    for c in arg.chars() {
        match c {
            '%' => out.push_str("%%"),
            '$' => out.push_str("$$"),
            '\\' | '"' => {
                out.push('\\');
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

fn windows_clean_path(path: &str) -> String {
    if let Some(unc) = path.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else if let Some(stripped) = path.strip_prefix(r"\\?\") {
        stripped.to_owned()
    } else {
        path.to_owned()
    }
}

fn windows_arg(arg: &str) -> String {
    let simple = !arg.is_empty()
        && arg.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, '/' | '\\' | '.' | '_' | '-' | ':' | '+')
        });
    if simple {
        return arg.to_owned();
    }
    let mut out = String::from("\"");
    let mut backslashes = 0usize;
    for c in arg.chars() {
        if c == '\\' {
            backslashes += 1;
        } else if c == '"' {
            for _ in 0..(backslashes * 2 + 1) {
                out.push('\\');
            }
            out.push('"');
            backslashes = 0;
        } else {
            for _ in 0..backslashes {
                out.push('\\');
            }
            backslashes = 0;
            out.push(c);
        }
    }
    for _ in 0..(backslashes * 2) {
        out.push('\\');
    }
    out.push('"');
    out
}

fn xml_text(value: &str) -> String {
    let mut out = String::new();
    for c in value.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

fn absolute_text(path: &Path) -> Result<String> {
    let text = path
        .to_str()
        .ok_or_else(|| Error::new("schedule_unreadable", "the path is not valid Unicode"))?;
    if text.is_empty() || text.bytes().any(|byte| byte < 0x20 || byte == 0x7f) {
        return Err(Error::new(
            "schedule_unreadable",
            "the path is empty or contains a control character",
        ));
    }
    if !path.is_absolute()
        || path
            .components()
            .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        return Err(Error::new(
            "schedule_unreadable",
            "the binary, config, stage, and working directory must be absolute without parent segments",
        ));
    }
    Ok(text.to_owned())
}

fn absolute_dir(path: &Path) -> Result<PathBuf> {
    absolute_text(path)?;
    Ok(path.to_path_buf())
}

fn missing_home() -> Error {
    Error::new(
        "schedule_unreadable",
        "HOME or the platform config directory is not set",
    )
}

fn write_unit(path: &Path, body: &str) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("schedule unit path has no parent directory"))?;
    let mut probe = Some(parent);
    while let Some(dir) = probe {
        match fs::symlink_metadata(dir) {
            Ok(meta) => {
                if crate::vault::is_link_or_reparse(&meta) {
                    return Err(io::Error::other(
                        "schedule unit directory cannot traverse a symlink or reparse point",
                    ));
                }
                break;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => probe = dir.parent(),
            Err(error) => return Err(error),
        }
    }
    if let Ok(meta) = fs::symlink_metadata(path)
        && crate::vault::is_link_or_reparse(&meta)
    {
        return Err(io::Error::other(
            "schedule unit file cannot be a symlink or reparse point",
        ));
    }
    fs::create_dir_all(parent)?;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| io::Error::other("schedule unit file name is invalid"))?;
    let temp = parent.join(format!(".{name}.tmp-{}", uuid::Uuid::new_v4()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)?;
    if let Err(error) = file
        .write_all(body.as_bytes())
        .and_then(|()| file.sync_all())
    {
        drop(file);
        let _ = fs::remove_file(&temp);
        return Err(error);
    }
    drop(file);
    if let Err(error) = fs::rename(&temp, path) {
        let _ = fs::remove_file(&temp);
        return Err(error);
    }
    Ok(())
}

fn previous_unit(path: &Path) -> io::Result<Option<String>> {
    use io::Read;
    const LIMIT: u64 = 1024 * 1024;
    let meta = match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        result => result?,
    };
    if !meta.is_file() || crate::vault::is_link_or_reparse(&meta) || meta.len() > LIMIT {
        return Err(io::Error::other("unexpected existing timer file"));
    }
    let mut body = String::new();
    fs::File::open(path)?
        .take(LIMIT + 1)
        .read_to_string(&mut body)?;
    if body.len() as u64 > LIMIT {
        return Err(io::Error::other("timer file exceeds 1 MiB"));
    }
    Ok(Some(body))
}

// Recover file contents only. A scheduler may have applied part of the change.
fn rollback(written: &[(&ScheduleFile, Option<String>)], error: io::Error) -> Error {
    let mut incomplete = false;
    for (file, prior) in written.iter().rev() {
        let path = Path::new(&file.path);
        if previous_unit(path).ok().flatten().as_ref() != Some(&file.body) {
            incomplete = true;
            continue;
        }
        incomplete |= match prior {
            Some(body) => write_unit(path, body),
            None => fs::remove_file(path),
        }
        .is_err();
    }
    let status = if incomplete {
        "Timer file rollback incomplete."
    } else {
        "No pending timer file changes."
    };
    Error::new(
        "schedule_install_failed",
        format!("{error}. {status} Check the host scheduler before retrying."),
    )
}

fn run_all(runner: &mut dyn HostRunner, commands: &[Vec<String>]) -> io::Result<()> {
    for command in commands {
        run_one(runner, command)?;
    }
    Ok(())
}

fn run_one(runner: &mut dyn HostRunner, command: &[String]) -> io::Result<()> {
    let Some((program, args)) = command.split_first() else {
        return Err(io::Error::other("the host command is empty"));
    };
    runner.run(program, args)
}

fn remove_commands(host: Host, uid: u32, paths: &[PathBuf]) -> Vec<Vec<String>> {
    match host {
        Host::Systemd => vec![
            words(&["systemctl", "--user", "disable", "--now", TIMER]),
            words(&["systemctl", "--user", "daemon-reload"]),
        ],
        Host::Launchd => {
            let _ = paths;
            vec![words(&[
                "launchctl",
                "bootout",
                &format!("gui/{uid}/{LABEL}"),
            ])]
        }
        Host::TaskScheduler => vec![words(&["schtasks", "/Delete", "/TN", TASK_NAME, "/F"])],
    }
}

fn pause_commands(host: Host, uid: u32) -> Vec<Vec<String>> {
    match host {
        Host::Systemd => vec![words(&["systemctl", "--user", "disable", "--now", TIMER])],
        Host::Launchd => vec![words(&[
            "launchctl",
            "bootout",
            &format!("gui/{uid}/{LABEL}"),
        ])],
        Host::TaskScheduler => vec![words(&[
            "schtasks", "/Change", "/TN", TASK_NAME, "/DISABLE",
        ])],
    }
}

fn resume_commands(host: Host, uid: u32, paths: &[PathBuf]) -> Result<Vec<Vec<String>>> {
    match host {
        Host::Systemd => Ok(vec![words(&[
            "systemctl",
            "--user",
            "enable",
            "--now",
            TIMER,
        ])]),
        Host::Launchd => {
            let plist = paths
                .first()
                .ok_or_else(|| Error::new("schedule_not_installed", "missing launchd plist"))?;
            Ok(vec![words(&[
                "launchctl",
                "bootstrap",
                &format!("gui/{uid}"),
                &absolute_text(plist)?,
            ])])
        }
        Host::TaskScheduler => Ok(vec![words(&[
            "schtasks", "/Change", "/TN", TASK_NAME, "/ENABLE",
        ])]),
    }
}

fn status_command(host: Host, uid: u32) -> Vec<String> {
    match host {
        Host::Systemd => words(&[
            "systemctl",
            "--user",
            "show",
            TIMER,
            "--property=LoadState,UnitFileState,ActiveState,NextElapseUSecRealtime,LastTriggerUSec",
        ]),
        Host::Launchd => words(&["launchctl", "print", &format!("gui/{uid}/{LABEL}")]),
        Host::TaskScheduler => {
            words(&["schtasks", "/Query", "/TN", TASK_NAME, "/FO", "LIST", "/V"])
        }
    }
}

fn query_one(runner: &mut dyn HostRunner, command: &[String]) -> io::Result<QueryOutput> {
    let (program, args) = command
        .split_first()
        .ok_or_else(|| io::Error::other("empty schedule command"))?;
    runner.query(program, args)
}

fn non_empty_timestamp(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("n/a")
        || trimmed.eq_ignore_ascii_case("none")
        || trimmed.eq_ignore_ascii_case("not yet")
        || trimmed.starts_with("11/30/1999")
        || trimmed == "0"
    {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

fn parse_host_status(
    host: Host,
    output: &QueryOutput,
    unit_files_present: bool,
) -> (
    bool,
    Option<bool>,
    Option<String>,
    Option<String>,
    bool,
    bool,
) {
    match host {
        Host::Systemd => {
            if !output.success {
                return (false, None, None, None, false, false);
            }
            let mut load_state = "";
            let mut unit_file_state = "";
            let mut active_state = "";
            let mut next_run = None;
            let mut last_run = None;
            for line in output.stdout.lines() {
                if let Some((key, value)) = line.split_once('=') {
                    match key.trim() {
                        "LoadState" => load_state = value.trim(),
                        "UnitFileState" => unit_file_state = value.trim(),
                        "ActiveState" => active_state = value.trim(),
                        "NextElapseUSecRealtime" => next_run = non_empty_timestamp(value),
                        "LastTriggerUSec" => last_run = non_empty_timestamp(value),
                        _ => {}
                    }
                }
            }
            if load_state.is_empty() {
                return (false, None, None, None, false, false);
            }
            if load_state == "not-found" {
                let enabled = if unit_files_present {
                    Some(false)
                } else {
                    None
                };
                return (false, enabled, None, None, false, true);
            }
            let active = load_state == "loaded" && active_state == "active";
            let enabled = match unit_file_state {
                "enabled" | "enabled-runtime" => Some(true),
                "disabled" | "masked" | "static" => Some(false),
                _ => None,
            };
            (
                true,
                enabled,
                next_run,
                last_run,
                active && enabled == Some(true),
                enabled.is_some()
                    && matches!(load_state, "loaded" | "masked")
                    && !active_state.is_empty()
                    && !(active_state == "active" && enabled == Some(false)),
            )
        }
        Host::Launchd => {
            if output.success {
                (true, Some(true), None, None, true, true)
            } else {
                let err = output.stderr.to_ascii_lowercase();
                let not_found = err.contains("could not find service")
                    || err.contains("no such process")
                    || err.contains("cannot find")
                    || err.contains("not found");
                if !not_found {
                    return (false, None, None, None, false, false);
                }
                if unit_files_present {
                    (true, Some(false), None, None, false, true)
                } else {
                    (false, None, None, None, false, true)
                }
            }
        }
        Host::TaskScheduler => {
            if !output.success {
                let err = output.stderr.to_ascii_lowercase();
                let not_found = err.contains("cannot find")
                    || err.contains("does not exist")
                    || err.contains("not found");
                if !not_found {
                    return (false, None, None, None, false, false);
                }
                let enabled = if unit_files_present {
                    Some(false)
                } else {
                    None
                };
                return (false, enabled, None, None, false, true);
            }
            let mut status_text = "";
            let mut next_run = None;
            let mut last_run = None;
            for line in output.stdout.lines() {
                if let Some((key, value)) = line.split_once(':') {
                    match key.trim() {
                        "Status" => status_text = value.trim(),
                        "Next Run Time" => next_run = non_empty_timestamp(value),
                        "Last Run Time" => last_run = non_empty_timestamp(value),
                        _ => {}
                    }
                }
            }
            if status_text.is_empty() {
                // Non-English or unexpected schtasks output: stay unverified rather than guessing active.
                return (true, None, next_run, last_run, false, false);
            }
            let disabled = status_text.eq_ignore_ascii_case("Disabled");
            let active = !disabled
                && (status_text.eq_ignore_ascii_case("Ready")
                    || status_text.eq_ignore_ascii_case("Running"));
            (true, Some(!disabled), next_run, last_run, active, true)
        }
    }
}

fn file_names(host: Host) -> &'static [&'static str] {
    match host {
        Host::Systemd => &[SERVICE, TIMER],
        Host::Launchd => &[PLIST],
        Host::TaskScheduler => &[TASK_FILE],
    }
}

fn words(args: &[&str]) -> Vec<String> {
    args.iter().map(|arg| (*arg).to_owned()).collect()
}

fn host_name(host: Host) -> &'static str {
    match host {
        Host::Systemd => "systemd",
        Host::Launchd => "launchd",
        Host::TaskScheduler => "task_scheduler",
    }
}

fn failed(code: &'static str, error: &io::Error) -> Error {
    Error::new(code, error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Record {
        calls: Vec<Vec<String>>,
        fail_at: Option<usize>,
    }

    impl HostRunner for Record {
        fn run(&mut self, program: &str, args: &[String]) -> io::Result<()> {
            let mut line = vec![program.to_owned()];
            line.extend(args.iter().cloned());
            let index = self.calls.len();
            self.calls.push(line);
            if self.fail_at == Some(index) {
                return Err(io::Error::other("host refused"));
            }
            Ok(())
        }
    }

    /// A leading slash is absolute on Unix and relative on Windows.
    fn host_path(path: &str) -> PathBuf {
        #[cfg(windows)]
        {
            PathBuf::from(format!("C:{path}"))
        }
        #[cfg(not(windows))]
        {
            PathBuf::from(path)
        }
    }

    /// Join with `/` so the rendered spelling does not gain a backslash on Windows.
    fn slash(root: &Path, suffix: &str) -> PathBuf {
        let root = root.to_str().expect("test path is utf-8");
        let root = root.trim_end_matches(['/', '\\']);
        PathBuf::from(format!("{root}/{suffix}"))
    }

    fn plan(host: Host, root: &Path) -> SchedulePlan {
        SchedulePlan {
            host,
            binary: slash(root, "bin/model prepper"),
            config: slash(root, "my dir/config.toml"),
            stage: slash(root, "stage dir/stage"),
            working_directory: slash(root, "my dir"),
            unit_dir: slash(root, "units"),
            uid: 501,
            frequency: Frequency::Weekly,
            download_window_utc: "always".into(),
            watch_count: 0,
            config_digest: "test".into(),
        }
    }

    #[test]
    fn preview_distinguishes_empty_watches_utc_gaps_and_local_intervals() {
        let root = host_path("/tmp/modelprepper-schedule");
        let mut p = plan(Host::Systemd, &root);
        assert!(window_advice(&p).unwrap().contains("No watches"));
        p.watch_count = 1;
        assert!(window_advice(&p).unwrap().contains("any hour"));
        p.download_window_utc = "00:06-00:05".into();
        assert!(window_advice(&p).unwrap().contains("outside"));
        let old = preview(&p).unwrap().preview;
        p.config_digest = "changed".into();
        assert_ne!(preview(&p).unwrap().preview, old);
        p.host = Host::Launchd;
        assert!(window_advice(&p).unwrap().contains("inside"));
        p.frequency = Frequency::Daily;
        assert!(window_advice(&p).unwrap().contains("outside"));
        p.frequency = Frequency::SixHours;
        assert!(window_advice(&p).unwrap().contains("Interval"));
        p.host = Host::TaskScheduler;
        p.download_window_utc = "18:05-18:06".into();
        assert!(window_advice(&p).unwrap().contains("inside"));
        p.download_window_utc = "23:00-23:06".into();
        assert!(window_advice(&p).unwrap().contains("outside"));
        p.frequency = Frequency::Hourly;
        assert!(window_advice(&p).unwrap().contains("inside"));
        p.download_window_utc = "invalid".into();
        assert!(preview(&p).is_err());
    }

    #[test]
    fn every_frequency_renders_for_each_host_without_overlapping_runs() {
        let root = host_path("/tmp/modelprepper-schedule");
        let cases = [
            (
                Frequency::Hourly,
                "OnCalendar=*-*-* *:05:00 UTC",
                "<integer>3600</integer>",
                "<Interval>PT1H</Interval>",
            ),
            (
                Frequency::SixHours,
                "OnCalendar=*-*-* 00/6:05:00 UTC",
                "<integer>21600</integer>",
                "<Interval>PT6H</Interval>",
            ),
            (
                Frequency::Daily,
                "OnCalendar=*-*-* 00:05:00 UTC",
                "<key>Hour</key>",
                "<DaysInterval>1</DaysInterval>",
            ),
            (
                Frequency::Weekly,
                "OnCalendar=Mon *-*-* 00:05:00 UTC",
                "<key>Weekday</key>",
                "<Monday/>",
            ),
        ];
        for (frequency, systemd_line, plist_part, task_part) in cases {
            let systemd = preview(&SchedulePlan {
                frequency,
                ..plan(Host::Systemd, &root)
            })
            .unwrap();
            assert_eq!(systemd.frequency, frequency);
            assert!(
                systemd.files[1].body.contains(systemd_line),
                "{}",
                systemd.files[1].body
            );
            assert!(systemd.files[0].body.contains("Type=oneshot"));
            assert!(systemd.files[1].body.contains(frequency.word()));
            let launchd = preview(&SchedulePlan {
                frequency,
                ..plan(Host::Launchd, &root)
            })
            .unwrap();
            assert!(
                launchd.files[0].body.contains(plist_part),
                "{}",
                launchd.files[0].body
            );
            assert!(
                launchd.files[0]
                    .body
                    .contains("does not approve a transfer")
            );
            let task = preview(&SchedulePlan {
                frequency,
                ..plan(Host::TaskScheduler, &root)
            })
            .unwrap();
            assert!(
                task.files[0].body.contains(task_part),
                "{}",
                task.files[0].body
            );
            assert!(
                task.files[0]
                    .body
                    .contains("<MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>")
            );
            assert_eq!(Frequency::parse(frequency.as_str()).unwrap(), frequency);
        }
        assert_eq!(launchd_local_daily(0), (0, 5));
        assert_eq!(launchd_local_daily(-300), (19, 5));
        assert_eq!(launchd_local_daily(330), (5, 35));
        assert_eq!(Frequency::default(), Frequency::Daily);
        assert_eq!(
            Frequency::parse("monthly").unwrap_err().code,
            "invalid_frequency"
        );
    }

    fn assert_watch(report: &ScheduleReport) {
        assert_eq!(report.schema_version, 1);
        assert!(!report.transfer_authorized);
        assert!(report.workspace_bytes.is_none());
        assert_eq!(report.command[1], "watch");
        assert!(!report.command.iter().any(|arg| arg == "decide"));
        if report.host == Host::Launchd {
            assert!(
                report.calendar.contains("(Monday 02:05 UTC)"),
                "{}",
                report.calendar
            );
        } else {
            assert_eq!(report.calendar, "Monday 00:05");
        }
        let joined = report
            .files
            .iter()
            .map(|file| file.body.as_str())
            .collect::<String>();
        assert!(!joined.contains("/bin/sh"));
        assert!(!joined.contains("cmd.exe"));
        assert!(joined.contains("does not approve a transfer"));
    }

    #[test]
    fn three_hosts_quote_paths_and_keep_the_weekly_clock() {
        let root = host_path("/tmp/modelprepper-schedule");
        let planned = plan(Host::Systemd, &root);
        let systemd = preview(&planned).unwrap();
        assert_watch(&systemd);
        assert_eq!(systemd.timezone, "UTC");
        assert_eq!(systemd.process_limit, "12h");
        let service = &systemd.files[0].body;
        assert!(service.contains("TimeoutStartSec=12h"), "{service}");
        let binary = planned.binary.to_str().unwrap();
        let config = planned.config.to_str().unwrap();
        assert!(service.contains(&format!("\"{binary}\"")), "{service}");
        assert!(service.contains(&format!("\"{config}\"")), "{service}");
        assert!(
            service.contains("OnCalendar=Mon *-*-* 00:05:00 UTC")
                || systemd.files[1].body.contains("00:05:00 UTC")
        );
        assert!(systemd.enable[0][0] == "systemctl");
        assert!(
            !systemd
                .files
                .iter()
                .any(|file| file.body.contains("gui/501"))
        );

        let odd = SchedulePlan {
            binary: host_path("/tmp/100%done\"app$HOME"),
            working_directory: host_path("/tmp/my dir 100%"),
            ..plan(Host::Systemd, &root)
        };
        let quoted = preview(&odd).unwrap();
        assert!(
            quoted.files[0].body.contains("100%%done\\\"app$$HOME"),
            "{}",
            quoted.files[0].body
        );
        assert!(
            quoted.files[0].body.contains(&format!(
                "WorkingDirectory={}\n",
                systemd_workdir(odd.working_directory.to_str().unwrap())
            )),
            "{}",
            quoted.files[0].body
        );
        assert!(!quoted.files[0].body.contains("WorkingDirectory=\""));

        // Windows verbatim prefix stripping and Win32 CommandLineToArgvW trailing backslash escaping.
        assert_eq!(windows_clean_path(r"\\?\C:\Vault\bin"), r"C:\Vault\bin");
        assert_eq!(
            windows_clean_path(r"\\?\UNC\server\share\dir"),
            r"\\server\share\dir"
        );
        assert_eq!(windows_clean_path(r"C:\Vault\bin"), r"C:\Vault\bin");
        assert_eq!(
            windows_arg(r"C:\dir with space\"),
            r#""C:\dir with space\\""#
        );
        assert_eq!(windows_arg(r#"a \"b\"#), r#""a \\\"b\\""#);
        #[cfg(unix)]
        {
            assert_eq!(
                first_existing(&["/definitely/missing/bin"], "fallback"),
                PathBuf::from("fallback")
            );
            let _ = resolve_host_program("systemctl");
            let _ = resolve_host_program("launchctl");
        }

        let launchd = preview(&plan(Host::Launchd, &root)).unwrap();
        assert_watch(&launchd);
        assert_eq!(launchd.timezone, "local");
        assert_eq!(launchd.process_limit, "none");
        let (weekday, hour, minute) = launchd_local_schedule(local_utc_offset_minutes().unwrap());
        let plist = &launchd.files[0].body;
        assert!(
            plist.contains(&format!(
                "<key>Weekday</key>\n    <integer>{weekday}</integer>"
            )),
            "{plist}"
        );
        assert!(
            plist.contains(&format!("<key>Hour</key>\n    <integer>{hour}</integer>")),
            "{plist}"
        );
        assert!(
            plist.contains(&format!(
                "<key>Minute</key>\n    <integer>{minute}</integer>"
            )),
            "{plist}"
        );
        assert!(plist.contains("<false/>"), "{plist}");
        assert!(plist.contains("model prepper"), "{plist}");
        assert_eq!(launchd.enable[0][0], "launchctl");
        assert_eq!(launchd.enable[0][1], "bootstrap");
        assert_eq!(launchd.enable[0][2], "gui/501");

        // Verify local Monday 02:05 UTC mapping stays inside Monday UTC across offsets.
        assert_eq!(launchd_local_schedule(0), (1, 2, 5)); // UTC
        assert_eq!(launchd_local_schedule(60), (1, 3, 5)); // Berlin winter (UTC+1)
        assert_eq!(launchd_local_schedule(120), (1, 4, 5)); // Berlin summer (UTC+2)
        assert_eq!(launchd_local_schedule(330), (1, 7, 35)); // India (UTC+5:30)
        assert_eq!(launchd_local_schedule(-480), (0, 18, 5)); // Pacific (UTC-8)

        let marked = SchedulePlan {
            binary: host_path("/tmp/a&b<c"),
            ..plan(Host::Launchd, &root)
        };
        let escaped = preview(&marked).unwrap();
        assert!(
            escaped.files[0].body.contains("/tmp/a&amp;b&lt;c"),
            "{}",
            escaped.files[0].body
        );
        assert!(!escaped.files[0].body.contains("/tmp/a&b<c"));

        let task_plan = plan(Host::TaskScheduler, &root);
        let task = preview(&task_plan).unwrap();
        assert_watch(&task);
        assert_eq!(task.timezone, "UTC");
        assert!(
            task.files[0].body.contains("2026-01-05T00:05:00Z"),
            "{}",
            task.files[0].body
        );
        assert!(
            task.files[0].body.contains("<Monday/>"),
            "{}",
            task.files[0].body
        );
        assert!(
            task.files[0].body.contains("LeastPrivilege"),
            "{}",
            task.files[0].body
        );
        assert!(
            task.files[0].body.contains("PT12H"),
            "{}",
            task.files[0].body
        );
        let task_binary = task_plan.binary.to_str().unwrap();
        assert!(
            task.files[0].body.contains("&quot;") && task.files[0].body.contains(task_binary),
            "{}",
            task.files[0].body
        );
        assert_eq!(task.enable[0][0], "schtasks");
        assert!(task.enable[0].contains(&TASK_NAME.to_owned()));
        assert_ne!(systemd.preview, launchd.preview);
        assert_ne!(systemd.preview, task.preview);
        assert_eq!(systemd.preview.len(), 64);
    }

    #[test]
    fn digest_changes_when_the_config_changes() {
        let root = host_path("/var/prep");
        let first = preview(&plan(Host::Systemd, &root)).unwrap();
        let mut other = plan(Host::Systemd, &root);
        other.config = host_path("/var/prep/other.toml");
        let second = preview(&other).unwrap();
        assert_ne!(first.preview, second.preview);
        assert!(
            preview(&SchedulePlan {
                binary: PathBuf::from("relative"),
                ..plan(Host::Systemd, &root)
            })
            .is_err()
        );
    }

    #[test]
    fn failed_replacement_restores_prior_units_and_leaves_later_edits_alone() {
        let dir = tempfile::tempdir().unwrap();
        let p = plan(Host::Systemd, dir.path());
        let shown = preview(&p).unwrap();
        fs::create_dir_all(&p.unit_dir).unwrap();
        let mut runner = Record {
            calls: vec![],
            fail_at: Some(0),
        };
        for f in &shown.files {
            fs::write(&f.path, "old").unwrap();
        }
        install(&p, &shown.preview, &mut runner).unwrap_err();
        for f in &shown.files {
            assert_eq!(fs::read_to_string(&f.path).unwrap(), "old");
        }
        let file = &shown.files[0];
        fs::write(&file.path, "changed").unwrap();
        let result = rollback(&[(file, None)], io::Error::other("fixture"));
        assert!(result.message.contains("incomplete"));
        assert_eq!(fs::read_to_string(&file.path).unwrap(), "changed");
    }

    #[test]
    fn install_requires_the_digest_and_rolls_back_a_failed_host() {
        let dir = tempfile::tempdir().unwrap();
        let planned = plan(Host::Systemd, dir.path());
        let shown = preview(&planned).unwrap();
        let mut idle = Record {
            calls: Vec::new(),
            fail_at: None,
        };
        let mismatch = install(&planned, "nope", &mut idle).unwrap_err();
        assert_eq!(mismatch.code, "schedule_preview_mismatch");
        assert!(idle.calls.is_empty());
        assert!(!planned.unit_dir.exists());
        assert!(!planned.stage.exists());

        let mut runner = Record {
            calls: Vec::new(),
            fail_at: Some(1),
        };
        let failed = install(&planned, &shown.preview, &mut runner).unwrap_err();
        assert_eq!(failed.code, "schedule_install_failed");
        assert_eq!(runner.calls.len(), 3);
        assert_eq!(runner.calls[2][2], "daemon-reload");
        assert!(!planned.unit_dir.join(SERVICE).exists());
        assert!(!planned.unit_dir.join(TIMER).exists());

        let mut runner = Record {
            calls: Vec::new(),
            fail_at: None,
        };
        let installed = install(&planned, &shown.preview, &mut runner).unwrap();
        assert_eq!(installed.action, "installed");
        assert!(!installed.transfer_authorized);
        assert!(installed.workspace_bytes.is_none());
        assert_eq!(runner.calls[0][0], "systemctl");
        assert_eq!(runner.calls[1][2], "enable");
        assert!(planned.unit_dir.join(SERVICE).is_file());
        let sibling = planned.unit_dir.join("other.service");
        fs::write(&sibling, "keep\n").unwrap();
        let again = install(&planned, &shown.preview, &mut runner).unwrap();
        assert_eq!(again.action, "installed");
        assert_eq!(fs::read_to_string(&sibling).unwrap(), "keep\n");

        let mut remover = Record {
            calls: Vec::new(),
            fail_at: Some(0),
        };
        let refused = remove(Host::Systemd, &planned.unit_dir, 501, &mut remover).unwrap_err();
        assert_eq!(refused.code, "schedule_remove_failed");
        assert!(planned.unit_dir.join(SERVICE).is_file());

        let mut remover = Record {
            calls: Vec::new(),
            fail_at: None,
        };
        let removed = remove(Host::Systemd, &planned.unit_dir, 501, &mut remover).unwrap();
        assert_eq!(removed.action, "removed");
        assert!(!removed.transfer_authorized);
        assert!(removed.workspace_bytes.is_none());
        assert!(!planned.unit_dir.join(SERVICE).exists());
        assert!(!planned.unit_dir.join(TIMER).exists());
        assert_eq!(fs::read_to_string(&sibling).unwrap(), "keep\n");
        let absent = remove(Host::Systemd, &planned.unit_dir, 501, &mut remover).unwrap();
        assert_eq!(absent.action, "absent");
    }

    #[test]
    fn launchd_ignores_a_missing_agent_and_task_remove_is_named() {
        let dir = tempfile::tempdir().unwrap();
        let planned = plan(Host::Launchd, dir.path());
        let shown = preview(&planned).unwrap();
        let mut runner = Record {
            calls: Vec::new(),
            fail_at: Some(1),
        };
        assert!(install(&planned, &shown.preview, &mut runner).is_err());
        assert!(!planned.unit_dir.join(PLIST).exists());
        assert_eq!(runner.calls[0][1], "bootout");
        let mut runner = Record {
            calls: Vec::new(),
            fail_at: None,
        };
        assert_eq!(
            install(&planned, &shown.preview, &mut runner)
                .unwrap()
                .action,
            "installed"
        );
        let removed = remove(Host::Launchd, &planned.unit_dir, 501, &mut runner).unwrap();
        assert_eq!(removed.action, "removed");
        assert_eq!(removed.remove[0][2], "gui/501/com.modelprepper.watch");
        assert!(!planned.unit_dir.join(PLIST).exists());

        let task = plan(Host::TaskScheduler, dir.path());
        let shown = preview(&task).unwrap();
        let installed = install(&task, &shown.preview, &mut runner).unwrap();
        assert!(installed.enable[0].contains(&r"\ModelPrepper\Watch".to_owned()));
        let removed = remove(Host::TaskScheduler, &task.unit_dir, 0, &mut runner).unwrap();
        assert_eq!(removed.remove[0][0], "schtasks");
        assert!(!task.unit_dir.join(TASK_FILE).exists());
    }

    #[test]
    fn unit_directory_uses_the_platform_home_and_rejects_a_relative_one() {
        let home = host_path("/home/keeper");
        let xdg = host_path("/xdg");
        let local = host_path("/local");
        assert_eq!(
            unit_directory(Host::Systemd, Some(&home), Some(&xdg), None).unwrap(),
            xdg.join("systemd/user")
        );
        assert_eq!(
            unit_directory(Host::Systemd, Some(&home), None, None).unwrap(),
            home.join(".config/systemd/user")
        );
        assert_eq!(
            unit_directory(Host::Launchd, Some(&home), None, None).unwrap(),
            home.join("Library/LaunchAgents")
        );
        assert_eq!(
            unit_directory(Host::TaskScheduler, Some(&home), None, Some(&local)).unwrap(),
            local.join("ModelPrepper/schedule")
        );
        assert_eq!(
            unit_directory(Host::TaskScheduler, Some(&home), None, None).unwrap(),
            home.join("AppData/Local/ModelPrepper/schedule")
        );
        assert!(unit_directory(Host::Systemd, None, None, None).is_err());
        assert!(unit_directory(Host::Systemd, Some(Path::new("relative")), None, None).is_err());
        assert_eq!(
            unit_directory(Host::Systemd, Some(&home), Some(Path::new("")), None).unwrap(),
            home.join(".config/systemd/user")
        );
        assert!(
            preview(&SchedulePlan {
                config: host_path("/tmp/has\nnewline"),
                ..plan(Host::Systemd, &host_path("/tmp/prep"))
            })
            .is_err()
        );
        assert!(
            preview(&SchedulePlan {
                config: host_path("/tmp/a/../b"),
                ..plan(Host::Systemd, &host_path("/tmp/prep"))
            })
            .is_err()
        );
        assert!(
            preview(&SchedulePlan {
                working_directory: host_path("/tmp/trailing\\"),
                ..plan(Host::Systemd, &host_path("/tmp/prep"))
            })
            .is_err()
        );
        #[cfg(unix)]
        {
            let link_tmp = tempfile::tempdir().unwrap();
            let real_dir = link_tmp.path().join("real");
            fs::create_dir_all(&real_dir).unwrap();
            let link_dir = link_tmp.path().join("link-dir");
            std::os::unix::fs::symlink(&real_dir, &link_dir).unwrap();
            assert!(write_unit(&link_dir.join("unit.service"), "body").is_err());
            let target_file = real_dir.join("target");
            fs::write(&target_file, "x").unwrap();
            let link_file = real_dir.join("link.service");
            std::os::unix::fs::symlink(&target_file, &link_file).unwrap();
            assert!(write_unit(&link_file, "body").is_err());
        }
        assert_eq!(
            current_host(),
            if cfg!(windows) {
                Host::TaskScheduler
            } else if cfg!(target_os = "macos") {
                Host::Launchd
            } else {
                Host::Systemd
            }
        );
        assert!(unit_directory(Host::Launchd, None, None, None).is_err());
        assert!(unit_directory(Host::TaskScheduler, None, None, None).is_err());
    }

    #[test]
    fn system_runner_reports_the_process_status() {
        let mut runner = SystemRunner;
        #[cfg(unix)]
        {
            runner.run("true", &[]).unwrap();
            assert!(runner.run("false", &[]).is_err());
        }
        #[cfg(windows)]
        {
            runner
                .run("cmd", &["/c".to_owned(), "exit".to_owned(), "0".to_owned()])
                .unwrap();
            assert!(
                runner
                    .run("cmd", &["/c".to_owned(), "exit".to_owned(), "1".to_owned()])
                    .is_err()
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_non_utf8_path_is_refused() {
        use std::os::unix::ffi::OsStrExt;
        let path = PathBuf::from(std::ffi::OsStr::from_bytes(b"/tmp/bad\xff"));
        let error = absolute_text(&path).unwrap_err();
        assert_eq!(error.code, "schedule_unreadable");
    }

    #[test]
    fn reload_failure_after_delete_is_still_a_remove_error() {
        let dir = tempfile::tempdir().unwrap();
        let planned = plan(Host::Systemd, dir.path());
        let shown = preview(&planned).unwrap();
        let mut runner = Record {
            calls: Vec::new(),
            fail_at: None,
        };
        install(&planned, &shown.preview, &mut runner).unwrap();
        let mut runner = Record {
            calls: Vec::new(),
            fail_at: Some(1),
        };
        let error = remove(Host::Systemd, &planned.unit_dir, 0, &mut runner).unwrap_err();
        assert_eq!(error.code, "schedule_remove_failed");
        assert!(!planned.unit_dir.join(SERVICE).exists());
        assert!(error.message.contains("unit files were removed"));
    }

    #[test]
    fn text_preview_stays_within_the_terminal_width() {
        let report = preview(&plan(
            Host::Systemd,
            &host_path("/tmp/modelprepper-schedule"),
        ))
        .unwrap();
        let text = crate::present::render_schedule(&report, false, 80);
        assert!(
            text.lines().all(|line| line.chars().count() <= 80),
            "{text}"
        );
        assert!(text.contains("preview"), "{text}");
        assert!(text.contains(&report.preview), "{text}");
    }

    fn write_config(dir: &Path) -> (PathBuf, PathBuf) {
        // macOS temp directories sit under the /var symlink. Vault paths refuse that.
        let root = fs::canonicalize(dir).unwrap();
        let config = crate::Config::default_for(root.join("catalog"), root.join("models"));
        let text = toml::to_string_pretty(&config).unwrap();
        let path = root.join("config.toml");
        fs::write(&path, text).unwrap();
        fs::create_dir(root.join("stage-parent")).unwrap();
        (path, root.join("stage-parent").join("stage"))
    }

    #[test]
    fn the_command_previews_without_writing_and_installs_only_through_the_runner() {
        use clap::Parser;
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let (config_path, stage) = write_config(&root);
        let units = root.join("units");
        let config = config_path.to_str().unwrap();
        let stage_arg = stage.to_str().unwrap();
        let preview = crate::cli::Cli::try_parse_from([
            "modelprepper",
            "schedule",
            "preview",
            "--config",
            config,
            "--stage",
            stage_arg,
        ])
        .unwrap();
        let mut runner = Record {
            calls: Vec::new(),
            fail_at: None,
        };
        let output = crate::cli::execute_with(
            preview,
            crate::cli::View::piped(),
            &mut runner,
            Some(&units),
        )
        .unwrap();
        let crate::cli::CommandOutput::Json(value) = output else {
            panic!("preview is json when stdout is a pipe");
        };
        assert_eq!(value["action"], "preview");
        assert_eq!(value["transfer_authorized"], false);
        assert!(value["workspace_bytes"].is_null());
        assert!(
            value["command"]
                .as_array()
                .unwrap()
                .iter()
                .any(|arg| arg == "watch")
        );
        assert!(
            !value["command"]
                .as_array()
                .unwrap()
                .iter()
                .any(|arg| arg == "decide")
        );
        assert!(runner.calls.is_empty());
        assert!(!stage.exists());
        assert!(!units.exists());
        let digest = value["preview"].as_str().unwrap().to_owned();

        let refused = crate::cli::Cli::try_parse_from([
            "modelprepper",
            "schedule",
            "install",
            "--config",
            config,
            "--stage",
            stage_arg,
            "--preview",
            "nope",
        ])
        .unwrap();
        let error = crate::cli::execute_with(
            refused,
            crate::cli::View::piped(),
            &mut runner,
            Some(&units),
        )
        .unwrap_err();
        assert_eq!(error.code, "schedule_preview_mismatch");
        assert!(runner.calls.is_empty());

        let install = crate::cli::Cli::try_parse_from([
            "modelprepper",
            "schedule",
            "install",
            "--config",
            config,
            "--stage",
            stage_arg,
            "--preview",
            digest.as_str(),
        ])
        .unwrap();
        let text_view = crate::cli::View {
            text: true,
            ..crate::cli::View::piped()
        };
        let output =
            crate::cli::execute_with(install, text_view, &mut runner, Some(&units)).unwrap();
        let crate::cli::CommandOutput::Text { body, ok } = output else {
            panic!("text install");
        };
        assert!(ok);
        assert!(body.contains("installed"), "{body}");
        assert!(
            body.lines().all(|line| line.chars().count() <= 80),
            "{body}"
        );
        assert!(!stage.exists());
        assert!(!runner.calls.is_empty());
        assert_ne!(runner.calls[0][0], "modelprepper");
        let sibling = units.join("other.service");
        fs::write(&sibling, "keep\n").unwrap();

        let remove =
            crate::cli::Cli::try_parse_from(["modelprepper", "schedule", "remove"]).unwrap();
        let output =
            crate::cli::execute_with(remove, crate::cli::View::piped(), &mut runner, Some(&units))
                .unwrap();
        let crate::cli::CommandOutput::Json(value) = output else {
            panic!("remove json");
        };
        assert_eq!(value["action"], "removed");
        assert_eq!(value["transfer_authorized"], false);
        assert!(value["workspace_bytes"].is_null());
        assert_eq!(fs::read_to_string(&sibling).unwrap(), "keep\n");

        fs::create_dir_all(root.join("models")).unwrap();
        let inside = root.join("models").join("stage");
        let overlap = crate::cli::Cli::try_parse_from([
            "modelprepper",
            "schedule",
            "preview",
            "--config",
            config,
            "--stage",
            inside.to_str().unwrap(),
        ])
        .unwrap();
        let error = crate::cli::execute_with(
            overlap,
            crate::cli::View::piped(),
            &mut runner,
            Some(&units),
        )
        .unwrap_err();
        assert_eq!(error.code, "overlapping_vault_paths");
    }

    struct QueryMock {
        calls: Vec<Vec<String>>,
        query_output: QueryOutput,
        fail_run: bool,
    }

    impl HostRunner for QueryMock {
        fn run(&mut self, program: &str, args: &[String]) -> io::Result<()> {
            let mut line = vec![program.to_owned()];
            line.extend(args.iter().cloned());
            self.calls.push(line);
            if self.fail_run {
                Err(io::Error::other("host scheduler error"))
            } else {
                Ok(())
            }
        }

        fn query(&mut self, program: &str, args: &[String]) -> io::Result<QueryOutput> {
            let mut line = vec![program.to_owned()];
            line.extend(args.iter().cloned());
            self.calls.push(line);
            Ok(self.query_output.clone())
        }
    }

    #[test]
    fn status_distinguishes_absent_active_drifted_and_paused_across_hosts() {
        let dir = tempfile::tempdir().unwrap();
        let planned = plan(Host::Systemd, dir.path());

        // Absent when neither unit files nor host registration exist.
        let mut absent_mock = QueryMock {
            calls: Vec::new(),
            query_output: QueryOutput {
                success: true,
                stdout: "LoadState=not-found\nActiveState=inactive\n".into(),
                stderr: String::new(),
            },
            fail_run: false,
        };
        let absent = status(&planned, &mut absent_mock).unwrap();
        assert_eq!(absent.state, "absent");
        assert!(!absent.installed);
        assert!(!absent.matches_config);
        assert!(!absent.transfer_authorized);
        assert!(absent.workspace_bytes.is_none());

        // Host query failure stays unverified rather than falsely reporting absent or paused.
        let mut failed_mock = QueryMock {
            calls: Vec::new(),
            query_output: QueryOutput {
                success: false,
                stdout: String::new(),
                stderr: "Failed to connect to bus".into(),
            },
            fail_run: false,
        };
        assert_eq!(
            status(&planned, &mut failed_mock).unwrap().state,
            "unverified"
        );

        // Install, then check active with next/last run timestamps.
        let shown = preview(&planned).unwrap();
        let mut ok_runner = Record {
            calls: Vec::new(),
            fail_at: None,
        };
        install(&planned, &shown.preview, &mut ok_runner).unwrap();

        let mut active_mock = QueryMock {
            calls: Vec::new(),
            query_output: QueryOutput {
                success: true,
                stdout: "LoadState=loaded\nUnitFileState=enabled\nActiveState=active\nNextElapseUSecRealtime=Tue 2026-12-15 00:05:00 UTC\nLastTriggerUSec=Mon 2026-12-14 00:05:00 UTC\n".into(),
                stderr: String::new(),
            },
            fail_run: false,
        };
        let active = status(&planned, &mut active_mock).unwrap();
        assert_eq!(active.state, "active");
        assert!(active.installed);
        assert_eq!(active.enabled, Some(true));
        assert!(active.matches_config);
        assert_eq!(active.last_trigger, active.last_run);
        assert!(active.missed_check_guidance.contains("cannot confirm"));
        for state in ["disabled", "unexpected"] {
            let mut ambiguous = active_mock.query_output.clone();
            ambiguous.stdout = ambiguous
                .stdout
                .replace("UnitFileState=enabled", &format!("UnitFileState={state}"));
            assert!(!parse_host_status(Host::Systemd, &ambiguous, true).5);
        }
        assert_eq!(
            active.next_run.as_deref(),
            Some("Tue 2026-12-15 00:05:00 UTC")
        );
        assert_eq!(
            active.last_run.as_deref(),
            Some("Mon 2026-12-14 00:05:00 UTC")
        );

        // Changing desired frequency reports drifted while host is still active.
        let mut changed = planned.clone();
        changed.frequency = Frequency::Hourly;
        let drifted = status(&changed, &mut active_mock).unwrap();
        assert_eq!(drifted.state, "drifted");
        assert!(!drifted.matches_config);

        // Paused when unit files exist but host reports disabled/inactive.
        let mut paused_mock = QueryMock {
            calls: Vec::new(),
            query_output: QueryOutput {
                success: true,
                stdout: "LoadState=loaded\nUnitFileState=disabled\nActiveState=inactive\nNextElapseUSecRealtime=n/a\nLastTriggerUSecRealtime=\n".into(),
                stderr: String::new(),
            },
            fail_run: false,
        };
        let paused = status(&planned, &mut paused_mock).unwrap();
        assert_eq!(paused.state, "paused");
        assert_eq!(paused.enabled, Some(false));
        assert!(paused.next_run.is_none());
        assert!(paused.last_run.is_none());

        // TaskScheduler parsing: Ready -> active, Disabled -> paused.
        let win_dir = tempfile::tempdir().unwrap();
        let win_plan = plan(Host::TaskScheduler, win_dir.path());
        let win_shown = preview(&win_plan).unwrap();
        install(&win_plan, &win_shown.preview, &mut ok_runner).unwrap();
        let mut win_ready = QueryMock {
            calls: Vec::new(),
            query_output: QueryOutput {
                success: true,
                stdout:
                    "Status: Ready\nNext Run Time: 12/15/2026 12:05:00 AM\nLast Run Time: N/A\n"
                        .into(),
                stderr: String::new(),
            },
            fail_run: false,
        };
        let win_active = status(&win_plan, &mut win_ready).unwrap();
        assert_eq!(win_active.state, "active");
        assert_eq!(
            win_active.next_run.as_deref(),
            Some("12/15/2026 12:05:00 AM")
        );
        assert!(win_active.last_run.is_none());

        let mut win_disabled = QueryMock {
            calls: Vec::new(),
            query_output: QueryOutput {
                success: true,
                stdout: "Status: Disabled\nNext Run Time: N/A\n".into(),
                stderr: String::new(),
            },
            fail_run: false,
        };
        assert_eq!(
            status(&win_plan, &mut win_disabled).unwrap().state,
            "paused"
        );

        // Localized / unexpected schtasks output stays unverified.
        let mut win_localized = QueryMock {
            calls: Vec::new(),
            query_output: QueryOutput {
                success: true,
                stdout: "Statut: Desactive\n".into(),
                stderr: String::new(),
            },
            fail_run: false,
        };
        assert_eq!(
            status(&win_plan, &mut win_localized).unwrap().state,
            "unverified"
        );

        // Launchd status: absent, active (loaded), paused (unloaded with plist on disk).
        let mac_dir = tempfile::tempdir().unwrap();
        let mac_plan = plan(Host::Launchd, mac_dir.path());
        let mut mac_unloaded = QueryMock {
            calls: Vec::new(),
            query_output: QueryOutput {
                success: false,
                stdout: String::new(),
                stderr: "Could not find service".into(),
            },
            fail_run: false,
        };
        assert_eq!(
            status(&mac_plan, &mut mac_unloaded).unwrap().state,
            "absent"
        );
        let mac_shown = preview(&mac_plan).unwrap();
        install(&mac_plan, &mac_shown.preview, &mut ok_runner).unwrap();
        let mut mac_loaded = QueryMock {
            calls: Vec::new(),
            query_output: QueryOutput {
                success: true,
                stdout: "state = waiting\n".into(),
                stderr: String::new(),
            },
            fail_run: false,
        };
        assert_eq!(status(&mac_plan, &mut mac_loaded).unwrap().state, "active");
        assert_eq!(
            status(&mac_plan, &mut mac_unloaded).unwrap().state,
            "paused"
        );

        // Render every status state through present::render_schedule_status.
        for report in [&absent, &active, &drifted, &paused, &win_active] {
            let text = crate::present::render_schedule_status(report, false, 80);
            assert!(text.contains(report.state));
            assert!(text.contains(&report.preview));
        }
        let unverified = status(&win_plan, &mut win_localized).unwrap();
        assert!(
            crate::present::render_schedule_status(&unverified, true, 80).contains("unverified")
        );

        // Cover default HostRunner::query, Systemd empty LoadState / failed active state,
        // and partial unit files on disk.
        let mut default_query_ok = Record {
            calls: Vec::new(),
            fail_at: None,
        };
        assert!(
            default_query_ok
                .query("echo", &["ok".into()])
                .unwrap()
                .success
        );
        let mut default_query_err = Record {
            calls: Vec::new(),
            fail_at: Some(0),
        };
        assert!(
            !default_query_err
                .query("echo", &["err".into()])
                .unwrap()
                .success
        );

        let mut empty_load = QueryMock {
            calls: Vec::new(),
            query_output: QueryOutput {
                success: true,
                stdout: "ActiveState=inactive\n".into(),
                stderr: String::new(),
            },
            fail_run: false,
        };
        assert_eq!(
            status(&planned, &mut empty_load).unwrap().state,
            "unverified"
        );
        let mut enabled_failed = QueryMock {
            calls: Vec::new(),
            query_output: QueryOutput {
                success: true,
                stdout: "LoadState=loaded\nUnitFileState=enabled\nActiveState=failed\nNextElapseUSecRealtime=none\nLastTriggerUSec=0\n".into(),
                stderr: String::new(),
            },
            fail_run: false,
        };
        assert_eq!(
            status(&planned, &mut enabled_failed).unwrap().state,
            "unverified"
        );
        assert!(non_empty_timestamp("not yet").is_none());

        // Partial systemd files (missing timer) mark matches_config = false.
        fs::remove_file(planned.unit_dir.join(TIMER)).unwrap();
        let partial = status(&planned, &mut paused_mock).unwrap();
        assert!(!partial.matches_config);
        assert!(partial.unit_files_present);
    }

    #[test]
    fn pause_resume_and_remove_work_on_launchd_task_scheduler_and_cli() {
        let mut ok = Record {
            calls: Vec::new(),
            fail_at: None,
        };

        // Launchd: pause, idempotent resume when already loaded, and remove when paused.
        let mac_dir = tempfile::tempdir().unwrap();
        let mac_plan = plan(Host::Launchd, mac_dir.path());
        let mac_shown = preview(&mac_plan).unwrap();
        install(&mac_plan, &mac_shown.preview, &mut ok).unwrap();
        let paused_mac = pause(Host::Launchd, &mac_plan.unit_dir, 501, &mut ok).unwrap();
        assert_eq!(paused_mac.action, "paused");
        assert!(crate::present::render_schedule(&paused_mac, false, 80).contains("paused"));
        let mut already_loaded = QueryMock {
            calls: Vec::new(),
            query_output: QueryOutput {
                success: true,
                stdout: String::new(),
                stderr: String::new(),
            },
            fail_run: true,
        };
        let resumed = resume(Host::Launchd, &mac_plan.unit_dir, 501, &mut already_loaded).unwrap();
        assert_eq!(resumed.action, "resumed");
        assert_eq!(resumed.enable.len(), 1);
        assert!(crate::present::render_schedule(&resumed, false, 80).contains("resumed"));

        // Removing a paused launchd timer deletes the plist even when bootout fails.
        let mut paused_remove = QueryMock {
            calls: Vec::new(),
            query_output: QueryOutput {
                success: false,
                stdout: String::new(),
                stderr: "not loaded".into(),
            },
            fail_run: true,
        };
        let removed = remove(Host::Launchd, &mac_plan.unit_dir, 501, &mut paused_remove).unwrap();
        assert_eq!(removed.action, "removed");
        assert!(!mac_plan.unit_dir.join(PLIST).exists());

        // Unexpected launchd/TaskScheduler errors and 11/30/1999 sentinel are classified cleanly.
        assert!(non_empty_timestamp("11/30/1999 12:00:00 AM").is_none());
        let mut mac_denied = QueryMock {
            calls: Vec::new(),
            query_output: QueryOutput {
                success: false,
                stdout: String::new(),
                stderr: "Operation not permitted".into(),
            },
            fail_run: false,
        };
        assert_eq!(
            status(&mac_plan, &mut mac_denied).unwrap().state,
            "unverified"
        );
        let mut hourly_task = plan(Host::TaskScheduler, mac_dir.path());
        hourly_task.frequency = Frequency::Hourly;
        let hourly_xml = preview(&hourly_task).unwrap().files[0].body.clone();
        assert!(
            hourly_xml.contains("<Duration>P1D</Duration>"),
            "{hourly_xml}"
        );

        // TaskScheduler: pause and resume.
        let win_dir = tempfile::tempdir().unwrap();
        let win_plan = plan(Host::TaskScheduler, win_dir.path());
        let win_shown = preview(&win_plan).unwrap();
        install(&win_plan, &win_shown.preview, &mut ok).unwrap();
        assert_eq!(
            pause(Host::TaskScheduler, &win_plan.unit_dir, 501, &mut ok)
                .unwrap()
                .action,
            "paused"
        );
        assert_eq!(
            resume(Host::TaskScheduler, &win_plan.unit_dir, 501, &mut ok)
                .unwrap()
                .action,
            "resumed"
        );

        // CLI dispatch for schedule status, pause, and resume across current_host().
        use clap::Parser;
        let cli_dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(cli_dir.path()).unwrap();
        let cfg_path = root.join("config.toml");
        let cfg = cfg_path.to_str().unwrap();
        let units = root.join("units");
        let stage = root.join("stage");
        fs::write(
            &cfg_path,
            toml::to_string(&crate::Config::default_for(
                "catalog".into(),
                "models".into(),
            ))
            .unwrap(),
        )
        .unwrap();
        let absent_query = match current_host() {
            Host::Systemd => QueryOutput {
                success: true,
                stdout: "LoadState=not-found\nActiveState=inactive\n".into(),
                stderr: String::new(),
            },
            Host::Launchd | Host::TaskScheduler => QueryOutput {
                success: false,
                stdout: String::new(),
                stderr: "not found".into(),
            },
        };
        let mut mock = QueryMock {
            calls: Vec::new(),
            query_output: absent_query,
            fail_run: false,
        };
        let status_cmd = crate::cli::Cli::try_parse_from([
            "modelprepper",
            "schedule",
            "status",
            "--config",
            cfg,
            "--stage",
            stage.to_str().unwrap(),
        ])
        .unwrap();
        let crate::cli::CommandOutput::Json(val) = crate::cli::execute_with(
            status_cmd,
            crate::cli::View::piped(),
            &mut mock,
            Some(&units),
        )
        .unwrap() else {
            panic!("status json");
        };
        assert_eq!(val["state"], "absent");

        let preview_cmd = crate::cli::Cli::try_parse_from([
            "modelprepper",
            "schedule",
            "preview",
            "--config",
            cfg,
            "--stage",
            stage.to_str().unwrap(),
        ])
        .unwrap();
        let crate::cli::CommandOutput::Json(prev) = crate::cli::execute_with(
            preview_cmd,
            crate::cli::View::piped(),
            &mut mock,
            Some(&units),
        )
        .unwrap() else {
            panic!("preview json");
        };
        let install_cmd = crate::cli::Cli::try_parse_from([
            "modelprepper",
            "schedule",
            "install",
            "--config",
            cfg,
            "--stage",
            stage.to_str().unwrap(),
            "--preview",
            prev["preview"].as_str().unwrap(),
        ])
        .unwrap();
        crate::cli::execute_with(
            install_cmd,
            crate::cli::View::piped(),
            &mut mock,
            Some(&units),
        )
        .unwrap();

        let pause_cmd =
            crate::cli::Cli::try_parse_from(["modelprepper", "schedule", "pause"]).unwrap();
        let crate::cli::CommandOutput::Json(p) = crate::cli::execute_with(
            pause_cmd,
            crate::cli::View::piped(),
            &mut mock,
            Some(&units),
        )
        .unwrap() else {
            panic!("pause json");
        };
        assert_eq!(p["action"], "paused");

        let resume_cmd =
            crate::cli::Cli::try_parse_from(["modelprepper", "schedule", "resume"]).unwrap();
        let crate::cli::CommandOutput::Json(r) = crate::cli::execute_with(
            resume_cmd,
            crate::cli::View::piped(),
            &mut mock,
            Some(&units),
        )
        .unwrap() else {
            panic!("resume json");
        };
        assert_eq!(r["action"], "resumed");
    }

    #[test]
    fn pause_resume_and_absent_remove_handle_lifecycle_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let planned = plan(Host::Systemd, dir.path());

        // Pause and resume refuse when no unit files exist.
        let mut runner = Record {
            calls: Vec::new(),
            fail_at: None,
        };
        assert_eq!(
            pause(Host::Systemd, &planned.unit_dir, 501, &mut runner)
                .unwrap_err()
                .code,
            "schedule_not_installed"
        );
        assert_eq!(
            resume(Host::Systemd, &planned.unit_dir, 501, &mut runner)
                .unwrap_err()
                .code,
            "schedule_not_installed"
        );

        // Removing when absent succeeds cleanly even if the host command returns non-zero.
        let mut failing_remove = QueryMock {
            calls: Vec::new(),
            query_output: QueryOutput {
                success: false,
                stdout: String::new(),
                stderr: "not found".into(),
            },
            fail_run: true,
        };
        let absent = remove(Host::Systemd, &planned.unit_dir, 501, &mut failing_remove).unwrap();
        assert_eq!(absent.action, "absent");

        // Install, pause (unit files remain), then resume.
        let shown = preview(&planned).unwrap();
        install(&planned, &shown.preview, &mut runner).unwrap();
        let paused = pause(Host::Systemd, &planned.unit_dir, 501, &mut runner).unwrap();
        assert_eq!(paused.action, "paused");
        assert!(planned.unit_dir.join(SERVICE).is_file());
        assert!(planned.unit_dir.join(TIMER).is_file());

        let resumed = resume(Host::Systemd, &planned.unit_dir, 501, &mut runner).unwrap();
        assert_eq!(resumed.action, "resumed");
        assert_eq!(resumed.enable.len(), 1);
        assert!(resumed.remove.is_empty());
    }

    #[test]
    fn launchd_reinstall_rollback_rebootstraps_prior_plist() {
        let dir = tempfile::tempdir().unwrap();
        let planned = plan(Host::Launchd, dir.path());
        let shown = preview(&planned).unwrap();
        let mut ok = Record {
            calls: Vec::new(),
            fail_at: None,
        };
        install(&planned, &shown.preview, &mut ok).unwrap();
        let original = fs::read_to_string(planned.unit_dir.join(PLIST)).unwrap();

        let mut updated = planned.clone();
        updated.frequency = Frequency::Hourly;
        let updated_preview = preview(&updated).unwrap();

        // Call 0 is bootout (ok), call 1 is bootstrap of new plist (fails),
        // call 2 is rollback bootstrap of the restored prior plist.
        let mut fail_bootstrap = Record {
            calls: Vec::new(),
            fail_at: Some(1),
        };
        assert_eq!(
            install(&updated, &updated_preview.preview, &mut fail_bootstrap)
                .unwrap_err()
                .code,
            "schedule_install_failed"
        );
        assert_eq!(
            fs::read_to_string(planned.unit_dir.join(PLIST)).unwrap(),
            original
        );
        assert_eq!(fail_bootstrap.calls.len(), 3);
        assert_eq!(fail_bootstrap.calls[2][1], "bootstrap");
    }

    #[test]
    fn host_status_and_timestamp_guards_distinguish_absent_from_permission_errors() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();

        // Systemd working directory rejects trailing whitespace and trailing backslash.
        assert_eq!(
            systemd(&["/bin/true".into()], "/tmp/work ", &root, Frequency::Daily)
                .unwrap_err()
                .code,
            "schedule_unreadable"
        );
        assert_eq!(
            systemd(&["/bin/true".into()], r"C:\work\", &root, Frequency::Daily)
                .unwrap_err()
                .code,
            "schedule_unreadable"
        );

        // Task Scheduler Hourly and SixHours include P1D repetition duration.
        for freq in [Frequency::Hourly, Frequency::SixHours] {
            let mut planned = plan(Host::TaskScheduler, &root);
            planned.frequency = freq;
            let report = preview(&planned).unwrap();
            assert!(report.files[0].body.contains("<Duration>P1D</Duration>"));
        }

        // Launchd and TaskScheduler status classify permission errors as unverified and missing as absent/paused.
        let mut launchd_plan = plan(Host::Launchd, &root);
        let mut perm_mock = QueryMock {
            calls: Vec::new(),
            query_output: QueryOutput {
                success: false,
                stdout: String::new(),
                stderr: "Operation not permitted".into(),
            },
            fail_run: true,
        };
        assert_eq!(
            status(&launchd_plan, &mut perm_mock).unwrap().state,
            "unverified"
        );
        assert_eq!(
            remove(Host::Launchd, &launchd_plan.unit_dir, 501, &mut perm_mock)
                .unwrap()
                .action,
            "absent"
        );

        let shown = preview(&launchd_plan).unwrap();
        let mut ok = Record {
            calls: Vec::new(),
            fail_at: None,
        };
        install(&launchd_plan, &shown.preview, &mut ok).unwrap();
        assert_eq!(
            remove(Host::Launchd, &launchd_plan.unit_dir, 501, &mut perm_mock)
                .unwrap_err()
                .code,
            "schedule_remove_failed"
        );
        let mut launchd_unloaded = QueryMock {
            calls: Vec::new(),
            query_output: QueryOutput {
                success: false,
                stdout: String::new(),
                stderr: "Could not find service \"com.modelprepper.vault\"".into(),
            },
            fail_run: false,
        };
        assert_eq!(
            status(&launchd_plan, &mut launchd_unloaded).unwrap().state,
            "paused"
        );

        launchd_plan.unit_dir = root.join("empty-units");
        let mut win_plan = plan(Host::TaskScheduler, &root);
        win_plan.unit_dir = root.join("empty-win-units");
        assert_eq!(
            status(&win_plan, &mut perm_mock).unwrap().state,
            "unverified"
        );

        // Timestamp sanitization filters Task Scheduler sentinel and empty values.
        assert_eq!(non_empty_timestamp("11/30/1999 00:00:00"), None);
        assert_eq!(non_empty_timestamp("not yet"), None);
        assert_eq!(non_empty_timestamp("none"), None);
        assert_eq!(non_empty_timestamp("0"), None);
        assert_eq!(non_empty_timestamp("N/A"), None);
        assert_eq!(non_empty_timestamp(""), None);
        assert_eq!(
            non_empty_timestamp("2026-12-21T00:05:00Z").as_deref(),
            Some("2026-12-21T00:05:00Z")
        );
    }
}
