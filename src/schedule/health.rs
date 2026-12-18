//! Read the prepared system units independently of the per-user timer and vault.
use super::{HostRunner, QueryOutput, non_empty_timestamp};
use crate::{Error, Result};
use serde::Serialize;

#[derive(Serialize)]
pub struct SystemHealth {
    pub schema_version: u32,
    pub storage: &'static str,
    pub timer: &'static str,
    pub last_trigger: Option<String>,
    pub next_trigger: Option<String>,
    pub last_attempt_utc: Option<String>,
    pub last_success_utc: Option<String>,
    pub last_outcome: &'static str,
    pub journal_visible: bool,
    pub transfer_authorized: bool,
}

impl SystemHealth {
    pub fn inspected(&self) -> bool {
        self.storage == "matched" && matches!(self.timer, "active" | "disabled")
    }
    pub fn render(&self) -> String {
        let show = |s: &Option<String>| s.as_deref().unwrap_or("unknown").to_owned();
        let next = match self.storage {
            "missing" | "wrong_uuid" => "Restore the expected data mount before starting watch.",
            "matched" if self.timer == "active" => {
                "Check the next timer event. No catch-up was requested."
            }
            "matched" => "Check the system timer before relying on unattended checks.",
            _ => "Check the data mount and host permissions.",
        };
        format!(
            "System watch  {}\nData mount  {}\nLast trigger  {}\nLast observed watch attempt  {} ({})\nLast observed successful check  {}\nNext trigger  {}\n{next}",
            self.timer,
            self.storage,
            show(&self.last_trigger),
            show(&self.last_attempt_utc),
            self.last_outcome,
            show(&self.last_success_utc),
            show(&self.next_trigger)
        )
    }
}

fn query(runner: &mut dyn HostRunner, program: &str, args: &[&str]) -> Option<QueryOutput> {
    runner.query(program, &super::words(args)).ok()
}

fn property<'a>(s: &'a str, key: &str) -> Option<&'a str> {
    let mut fields = s
        .lines()
        .filter_map(|line| line.split_once('='))
        .filter(|(k, _)| *k == key);
    let value = fields.next()?.1;
    (fields.next().is_none()
        && value.len() <= 100
        && value.bytes().all(|b| b.is_ascii_graphic() || b == b' '))
    .then_some(value)
}

#[cfg(target_os = "linux")]
fn visible_mount() -> std::io::Result<u64> {
    use std::os::fd::AsRawFd;
    let directory = std::fs::File::open("/srv/model-data")?;
    let info = std::fs::read_to_string(format!("/proc/self/fdinfo/{}", directory.as_raw_fd()))?;
    info.lines()
        .find_map(|line| line.strip_prefix("mnt_id:")?.trim().parse().ok())
        .ok_or_else(|| std::io::Error::other("mount identity unavailable"))
}
#[cfg(not(target_os = "linux"))]
fn visible_mount() -> std::io::Result<u64> {
    Err(std::io::Error::other("Linux mount identity required"))
}

pub(crate) fn require_data_mount(uuid: &str, runner: &mut dyn HostRunner) -> Result<()> {
    if inspect_mount(uuid, runner, visible_mount())? != "matched" {
        return Err(Error::new(
            "data_mount_unavailable",
            "Restore the expected filesystem at /srv/model-data before running watch.",
        ));
    }
    Ok(())
}

fn inspect_mount(
    uuid: &str,
    runner: &mut dyn HostRunner,
    visible: std::io::Result<u64>,
) -> Result<&'static str> {
    if uuid.len() != 36
        || !uuid.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
    {
        return Err(Error::new(
            "invalid_data_uuid",
            "Use the full filesystem UUID recorded when preparing the data disk.",
        ));
    }
    let mount = query(
        runner,
        "/usr/bin/findmnt",
        &[
            "--raw",
            "--noheadings",
            "--mountpoint",
            "/srv/model-data",
            "--output",
            "TARGET,ID,UUID",
        ],
    );
    // A hidden mount may still be listed, even for an exact mountpoint query.
    let visible = match visible {
        Ok(id) => id,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok("missing"),
        Err(_) => return Ok("unverified"),
    };
    let Some(m) = mount else {
        return Ok("unverified");
    };
    if !m.success {
        return Ok(
            if m.stderr.trim().is_empty() && m.stdout.trim().is_empty() {
                "missing"
            } else {
                "unverified"
            },
        );
    }
    let mut result = "missing";
    for row in m.stdout.lines() {
        let mut fields = row.split_whitespace();
        if fields.next() != Some("/srv/model-data") {
            return Ok("unverified");
        }
        let Some(id) = fields.next().and_then(|s| s.parse::<u64>().ok()) else {
            return Ok("unverified");
        };
        if id != visible {
            continue;
        }
        if result != "missing" {
            return Ok("unverified");
        }
        result = match fields.next() {
            Some(id) if fields.next().is_none() => {
                if id.eq_ignore_ascii_case(uuid) {
                    "matched"
                } else {
                    "wrong_uuid"
                }
            }
            _ => "unverified",
        };
    }
    Ok(result)
}

pub fn system_health(uuid: &str, runner: &mut dyn HostRunner) -> Result<SystemHealth> {
    inspect(uuid, runner, visible_mount())
}
fn inspect(
    uuid: &str,
    runner: &mut dyn HostRunner,
    visible: std::io::Result<u64>,
) -> Result<SystemHealth> {
    let storage = inspect_mount(uuid, runner, visible)?;
    let timer = query(
        runner,
        "/usr/bin/systemctl",
        &[
            "show",
            "modelprepper-vault.timer",
            "--property=LoadState,UnitFileState,ActiveState,NextElapseUSecRealtime,LastTriggerUSec",
        ],
    )
    .filter(|r| r.success)
    .map(|r| r.stdout)
    .unwrap_or_default();
    let field = |k| property(&timer, k);
    let state = match (
        field("LoadState"),
        field("UnitFileState"),
        field("ActiveState"),
    ) {
        (Some("loaded"), Some("enabled"), Some("active")) => "active",
        (Some("loaded"), Some("disabled"), Some("inactive")) => "disabled",
        (Some("not-found"), _, _) => "absent",
        (_, _, Some("failed")) => "failed",
        _ => "unverified",
    };
    let mut report = SystemHealth {
        schema_version: 1,
        storage,
        timer: state,
        last_trigger: field("LastTriggerUSec").and_then(non_empty_timestamp),
        next_trigger: if state == "active" {
            field("NextElapseUSecRealtime").and_then(non_empty_timestamp)
        } else {
            None
        },
        last_attempt_utc: None,
        last_success_utc: None,
        last_outcome: "unknown",
        journal_visible: false,
        transfer_authorized: false,
    };
    // Restrict both the source and exact marker text. Never return journal bodies.
    if let Some(log) = query(
        runner,
        "/usr/bin/journalctl",
        &[
            "--no-pager",
            "--reverse",
            "--quiet",
            "--lines=128",
            "--output=json",
            "--output-fields=MESSAGE,_SYSTEMD_INVOCATION_ID",
            "--grep=^modelprepper-watch-v1 (started|succeeded|failed|empty)$",
            "_SYSTEMD_UNIT=modelprepper-vault.service",
            "_TRANSPORT=stdout",
        ],
    )
    .filter(|r| r.success)
    {
        read_events(&log.stdout, &mut report);
    }
    Ok(report)
}

fn read_events(log: &str, report: &mut SystemHealth) {
    let mut started = None;
    // journalctl --reverse lists the newest records first.
    for line in log.lines().rev() {
        let Ok(entry) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let Some(id) = entry["_SYSTEMD_INVOCATION_ID"]
            .as_str()
            .filter(|id| crate::validation::validate_hex(id, 32).is_ok())
        else {
            continue;
        };
        let Some(time) = entry["__REALTIME_TIMESTAMP"]
            .as_str()
            .and_then(|s| s.parse::<u64>().ok())
            .filter(|t| *t > 0)
        else {
            continue;
        };
        let timestamp = crate::hub_discovery::utc_timestamp((time / 1_000_000) as i64);
        match entry["MESSAGE"].as_str() {
            Some("modelprepper-watch-v1 started") => {
                report.journal_visible = true;
                report.last_attempt_utc = Some(timestamp);
                report.last_outcome = "started";
                started = Some((id.to_owned(), time));
            }
            Some(message)
                if started
                    .as_ref()
                    .is_some_and(|(key, t)| key == id && *t <= time) =>
            {
                report.last_outcome = match message {
                    "modelprepper-watch-v1 succeeded" => {
                        report.last_success_utc = Some(timestamp);
                        "succeeded"
                    }
                    "modelprepper-watch-v1 failed" => "failed",
                    "modelprepper-watch-v1 empty" => "empty",
                    _ => continue,
                };
                started = None;
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;
    const ID: &str = "12345678-abcd-abcd-abcd-123456789abc";
    struct Host<'a> {
        mount: &'a str,
        timer: &'a str,
        events: &'a str,
    }
    impl HostRunner for Host<'_> {
        fn run(&mut self, _: &str, _: &[String]) -> io::Result<()> {
            panic!("unexpected mutation")
        }
        fn query(&mut self, program: &str, args: &[String]) -> io::Result<QueryOutput> {
            let text = match program {
                "/usr/bin/findmnt" => {
                    assert!(args.iter().any(|s| s == "/srv/model-data"));
                    self.mount
                }
                "/usr/bin/systemctl" => {
                    assert_eq!(args[0], "show");
                    self.timer
                }
                "/usr/bin/journalctl" => {
                    assert!(args.iter().any(|s| s == "--reverse"));
                    self.events
                }
                _ => panic!("unexpected host command"),
            };
            Ok(QueryOutput {
                success: !text.is_empty(),
                stdout: text.into(),
                stderr: String::new(),
            })
        }
    }
    fn event(id: &str, time: u32, outcome: &str) -> String {
        serde_json::json!({"_SYSTEMD_INVOCATION_ID":id.repeat(32),"__REALTIME_TIMESTAMP":format!("{time}000000"),"MESSAGE":format!("modelprepper-watch-v1 {outcome}")}).to_string()
    }
    #[test]
    fn a_later_trigger_with_no_watch_keeps_previous_success() {
        let log = [event("a", 2, "succeeded"), event("a", 1, "started")].join("\n");
        let timer = "LoadState=loaded\nActiveState=active\nUnitFileState=enabled\nLastTriggerUSec=00:05\nNextElapseUSecRealtime=06:05";
        let mut host = Host {
            mount: "",
            timer,
            events: &log,
        };
        for (mount, expected) in [
            ("", "missing"),
            (
                "/srv/model-data 7 12345678-abcd-abcd-abcd-123456789abc",
                "missing",
            ),
            (
                "/srv/model-data 7 12345678-abcd-abcd-abcd-123456789abc\n/srv/model-data 8 02345678-abcd-abcd-abcd-123456789abc",
                "wrong_uuid",
            ),
            (
                "/srv/model-data 8 02345678-abcd-abcd-abcd-123456789abc",
                "wrong_uuid",
            ),
            ("/srv/model-data", "unverified"),
            (
                "/srv/model-data 8 12345678-abcd-abcd-abcd-123456789abc",
                "matched",
            ),
        ] {
            host.mount = mount;
            let r = inspect(ID, &mut host, Ok(8)).unwrap();
            assert_eq!(r.storage, expected);
            assert_eq!(r.last_trigger.as_deref(), Some("00:05"));
            assert_eq!(r.next_trigger.as_deref(), Some("06:05"));
            assert_eq!(r.last_attempt_utc.as_deref(), Some("1970-01-01T00:00:01Z"));
            assert_eq!(r.last_success_utc.as_deref(), Some("1970-01-01T00:00:02Z"));
            assert_eq!(r.inspected(), expected == "matched");
            assert!(!r.transfer_authorized);
            assert!(r.render().contains("Last trigger"));
        }
    }
    #[test]
    fn interrupted_or_unrelated_events_do_not_invent_success() {
        let mut host = Host {
            mount: "",
            timer: "",
            events: "",
        };
        assert!(system_health("--help", &mut host).is_err());
        let no_log = system_health(ID, &mut host).unwrap();
        assert!(!no_log.journal_visible);
        assert_eq!(no_log.timer, "unverified");
        assert!(no_log.last_success_utc.is_none());
        for outcome in ["failed", "empty", "succeeded"] {
            let log = [
                event(if outcome == "succeeded" { "b" } else { "a" }, 4, outcome),
                event("a", 3, "started"),
                event("c", 2, "succeeded"),
                event("c", 1, "started"),
            ]
            .join("\n");
            let r = system_health(
                ID,
                &mut Host {
                    events: &log,
                    ..host
                },
            )
            .unwrap();
            assert_eq!(
                r.last_outcome,
                if outcome == "succeeded" {
                    "started"
                } else {
                    outcome
                }
            );
            assert_eq!(r.last_success_utc.as_deref(), Some("1970-01-01T00:00:02Z"));
        }
    }
    #[test]
    fn contradictory_or_incomplete_host_evidence_stays_unknown() {
        let mut host = Host {
            mount: "/srv/model-data 8 12345678-abcd-abcd-abcd-123456789abc",
            timer: "",
            events: "",
        };
        for (timer, expected) in [
            (
                "LoadState=loaded\nUnitFileState=disabled\nActiveState=inactive\nNextElapseUSecRealtime=old",
                "disabled",
            ),
            ("LoadState=not-found", "absent"),
            ("LoadState=loaded\nActiveState=failed", "failed"),
            (
                "LoadState=loaded\nLoadState=loaded\nUnitFileState=enabled\nActiveState=active",
                "unverified",
            ),
        ] {
            host.timer = timer;
            let r = inspect(ID, &mut host, Ok(8)).unwrap();
            assert_eq!(r.timer, expected);
            assert_eq!(r.inspected(), expected == "disabled");
            assert!(r.next_trigger.is_none());
            assert!(r.render().contains("Check the system timer"));
        }
        for mount in [
            "/wrong 8 ID",
            "/srv/model-data x ID",
            "/srv/model-data 8",
            "/srv/model-data 8 ID extra",
            "/srv/model-data 8 ID\n/srv/model-data 8 ID",
        ] {
            host.mount = mount;
            assert_eq!(inspect_mount(ID, &mut host, Ok(8)).unwrap(), "unverified");
        }
        for id in [
            "12345678-abcd-abcd-abcd-123456789abg",
            "12345678_abcd-abcd-abcd-123456789abc",
        ] {
            assert!(inspect_mount(id, &mut host, Ok(8)).is_err());
        }
        assert_eq!(
            inspect_mount(ID, &mut host, Err(io::ErrorKind::NotFound.into())).unwrap(),
            "missing"
        );
        assert_eq!(
            inspect_mount(ID, &mut host, Err(io::ErrorKind::PermissionDenied.into())).unwrap(),
            "unverified"
        );
        assert_eq!(property("key=untrusted\u{1b}", "key"), None);
        assert!(property(&format!("key={}", "x".repeat(101)), "key").is_none());
        let events = [
            event("a", 3, "unknown"),
            event("a", 1, "succeeded"),
            event("a", 2, "started"),
            event("z", 1, "started"),
            event("a", 0, "started"),
            "malformed".into(),
        ]
        .join("\n");
        host.events = &events;
        let report = inspect(ID, &mut host, Ok(8)).unwrap();
        assert_eq!(report.last_outcome, "started");
        assert!(report.last_success_utc.is_none());
    }
}
