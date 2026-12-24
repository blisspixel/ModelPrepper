//! One foreground explanation. No tool calls, model pulls or vault handles.
use crate::{Error, Result, vault::Brief};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::Instant;

const PROMPT: &str = "Explain this ModelPrepper vault snapshot in one or two short plain English sentences. Describe what needs attention and why. Above reserve does not guarantee space for a download. Recorded originals do not prove backups or integrity. Pending reviews are undecided. Do not recommend decisions, give commands or invent facts. Return JSON with only a single-line printable ASCII summary string.";
const UNAVAILABLE: &str = "Could not reach local Ollama. Check the server or tunnel and port.";
const INVALID: &str =
    "Ollama returned an unexpected or incomplete response. Check the model and server.";
const NOT_LOCAL: &str = "Choose an installed local GGUF tag. No briefing was sent.";

#[derive(Serialize)]
pub(crate) struct Explanation {
    schema_version: u32,
    pub brief: Brief,
    pub endpoint: String,
    pub model: String,
    pub observed_digest: Option<String>,
    pub request: Value,
    pub requests_attempted: u8,
    pub summary_untrusted: Option<String>,
    pub failure: Option<&'static str>,
    elapsed_ms: u128,
    transfer_authorized: bool,
}

fn valid_model(model: &str) -> bool {
    let Some((name, tag)) = model.split_once(':') else {
        return false;
    };
    let valid = |s: &str| {
        s.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    };
    model.len() <= 128
        && name.split('/').all(valid)
        && !name
            .split_once('/')
            .is_some_and(|(prefix, rest)| prefix.contains('.') || rest.contains('/'))
        && valid(tag)
        && !model.to_ascii_lowercase().contains("cloud")
}

// Deliberate allowlist. Never serialize Brief into the message. New fields stay private.
fn request(brief: &Brief, model: &str) -> Value {
    let facts = json!({
        "recorded_originals":brief.recorded_originals,
        "configured_watches":brief.configured_watches,
        "pending_reviews":brief.pending_reviews,
        "open_alerts":brief.open_alerts,
        "history_gaps":brief.history_gaps,
        "unavailable_volumes":brief.unavailable_volumes,
        "default_disk":brief.default_disk,
        "catalog_ready":brief.catalog_ready,
    });
    json!({
        "model":model, "stream":false, "think":false, "keep_alive":0,
        "options":{"temperature":0,"num_ctx":2048,"num_predict":128},
        "messages":[{"role":"system","content":PROMPT},{"role":"user","content":facts.to_string()}],
        "format":{"type":"object","properties":{"summary":{"type":"string"}},
            "required":["summary"],"additionalProperties":false}
    })
}

type ProviderResult<T> = std::result::Result<T, &'static str>;

fn response(
    result: std::result::Result<ureq::http::Response<ureq::Body>, ureq::Error>,
    limit: u64,
) -> ProviderResult<Value> {
    let mut reply = result.map_err(|_| UNAVAILABLE)?;
    if reply.status() != 200 {
        return Err(INVALID);
    }
    let body = reply
        .body_mut()
        .with_config()
        .limit(limit)
        .read_to_vec()
        .map_err(|_| INVALID)?;
    serde_json::from_slice(&body).map_err(|_| INVALID)
}

fn digest(tags: &Value, model: &str) -> ProviderResult<String> {
    let mut matches = tags["models"]
        .as_array()
        .ok_or(INVALID)?
        .iter()
        .filter(|m| m["name"] == model);
    let entry = matches.next().ok_or(NOT_LOCAL)?;
    if matches.next().is_some()
        || entry["model"] != model
        || entry["details"]["format"] != "gguf"
        || entry["size"].as_u64().unwrap_or(0) == 0
        || entry.get("remote_host").is_some()
        || entry.get("remote_model").is_some()
    {
        return Err(NOT_LOCAL);
    }
    let hash = entry["digest"].as_str().ok_or(NOT_LOCAL)?;
    crate::validation::validate_hex(hash, 64).map_err(|_| NOT_LOCAL)?;
    Ok(hash.to_owned())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    summary: String,
}

fn summary(reply: &Value, model: &str) -> ProviderResult<String> {
    let message = &reply["message"];
    if reply["model"] != model
        || reply["done"] != true
        || reply["done_reason"] != "stop"
        || message["role"] != "assistant"
        || message.get("tool_calls").is_some()
        || reply.get("error").is_some()
    {
        return Err(INVALID);
    }
    let Reply { summary } =
        serde_json::from_str(message["content"].as_str().ok_or(INVALID)?).map_err(|_| INVALID)?;
    if summary.trim().is_empty()
        || summary.len() > 480
        || !summary.bytes().all(|c| (b' '..=b'~').contains(&c))
    {
        return Err(INVALID);
    }
    Ok(summary)
}

impl Explanation {
    fn send(&mut self) -> ProviderResult<String> {
        // Pin transport to numeric loopback, ignoring proxy variables and publisher settings.
        self.requests_attempted = 1;
        let tags = response(
            crate::network::agent(None, 5)
                .get(format!("{}/api/tags", self.endpoint))
                .call(),
            1048576,
        )?;
        self.observed_digest = Some(digest(&tags, &self.model)?);
        self.requests_attempted = 2;
        let reply = response(
            crate::network::agent(None, 180)
                .post(format!("{}/api/chat", self.endpoint))
                .header("Content-Type", "application/json")
                .send(self.request.to_string().as_bytes()),
            16384,
        )?;
        summary(&reply, &self.model)
    }
}

pub(crate) fn explain(brief: Brief, model: String, port: u16, send: bool) -> Result<Explanation> {
    if !valid_model(&model) {
        return Err(Error::new(
            "invalid_ollama_model",
            "Specify an installed local name:tag without a host or cloud alias.",
        ));
    }
    let mut report = Explanation {
        schema_version: 1,
        endpoint: format!("http://127.0.0.1:{port}"),
        request: request(&brief, &model),
        brief,
        model,
        observed_digest: None,
        requests_attempted: 0,
        summary_untrusted: None,
        failure: None,
        elapsed_ms: 0,
        transfer_authorized: false,
    };
    if send {
        let start = Instant::now();
        match report.send() {
            Ok(text) => report.summary_untrusted = Some(text),
            Err(reason) => report.failure = Some(reason),
        }
        report.elapsed_ms = start.elapsed().as_millis();
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::{Server, response as http};

    const MODEL: &str = "example:small";
    fn brief() -> Brief {
        Brief {
            schema_version: 1,
            network_contact: false,
            catalog_ready: true,
            recorded_originals: 7,
            configured_watches: 3,
            pending_reviews: 2,
            open_alerts: 1,
            latest_open_observation_utc: Some("private-time".into()),
            history_gaps: 0,
            unavailable_volumes: 1,
            default_disk: "unavailable",
            default_free_bytes: Some(1337123456),
            reserve_bytes: 987654321,
            originals_without_backup: 0,
            unverified_copies: 0,
            damaged_copies: 0,
            next: "private-next",
        }
    }
    fn entry() -> Value {
        json!({"name":MODEL,"model":MODEL,"size":123,"digest":"a".repeat(64),"details":{"format":"gguf"}})
    }
    fn reply() -> Value {
        json!({"model":MODEL,"done":true,"done_reason":"stop","message":{"role":"assistant","content":r#"{"summary":"Check your disconnected disk."}"#}})
    }
    fn port(server: &Server) -> u16 {
        server.origin.rsplit_once(':').unwrap().1.parse().unwrap()
    }

    #[test]
    fn preview_and_post_have_the_same_allowlisted_payload() {
        let server = Server::new(vec![
            http(200, "", json!({"models":[entry()]}).to_string().as_bytes()),
            http(200, "", reply().to_string().as_bytes()),
        ]);
        let preview = explain(brief(), MODEL.into(), port(&server), false).unwrap();
        assert_eq!(preview.requests_attempted, 0);
        let result = explain(brief(), MODEL.into(), port(&server), true).unwrap();
        assert_eq!(result.failure, None);
        assert_eq!(result.observed_digest, Some("a".repeat(64)));
        assert_eq!(
            result.summary_untrusted.as_deref(),
            Some("Check your disconnected disk.")
        );
        let sent = server.finish();
        assert!(sent[0].starts_with("GET /api/tags "));
        assert!(sent[1].starts_with("POST /api/chat "));
        let payload: Value =
            serde_json::from_str(sent[1].split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!(payload, preview.request);
        let facts: Value =
            serde_json::from_str(payload["messages"][1]["content"].as_str().unwrap()).unwrap();
        assert_eq!(
            facts,
            json!({"recorded_originals":7,"configured_watches":3,"pending_reviews":2,"open_alerts":1,"history_gaps":0,"unavailable_volumes":1,"default_disk":"unavailable","catalog_ready":true})
        );
        for secret in [
            "private-time",
            "private-next",
            "1337123456",
            "987654321",
            "authorization:",
        ] {
            assert!(!sent.join("").to_ascii_lowercase().contains(secret));
        }
        assert!(
            crate::present::render_explanation(&result, false, 60)
                .contains("Untrusted explanation")
        );
    }

    #[test]
    fn refuse_missing_ambiguous_remote_and_malformed_models_before_chat() {
        for model in [
            "model",
            "m:cloud",
            "m:7b-CLOUD",
            "../x:y",
            "x:y:z",
            "m:1\n",
            "https://example.org/x:y",
        ] {
            assert!(!valid_model(model));
        }
        for models in [
            json!([]),
            json!([entry(), entry()]),
            json!([{"name":MODEL}]),
        ] {
            assert!(digest(&json!({"models":models}), MODEL).is_err());
        }
        for (k, v) in [
            ("remote_model", json!("remote")),
            ("remote_host", json!("elsewhere")),
            ("digest", json!("unknown")),
            ("size", json!(0)),
        ] {
            let mut item = entry();
            item[k] = v;
            let server = Server::new(vec![http(
                200,
                "",
                json!({"models":[item]}).to_string().as_bytes(),
            )]);
            let report = explain(brief(), MODEL.into(), port(&server), true).unwrap();
            assert_eq!(report.failure, Some(NOT_LOCAL));
            assert_eq!(report.requests_attempted, 1);
            server.finish();
        }
    }

    #[test]
    fn local_failure_never_redirects_echoes_errors_or_replaces_facts() {
        for bad in [
            http(307, "Location: http://127.0.0.1:1/\r\n", b"secret"),
            http(500, "", b"secret"),
            http(200, "", b"not JSON"),
        ] {
            let server = Server::new(vec![bad]);
            let report = explain(brief(), MODEL.into(), port(&server), true).unwrap();
            assert_eq!(report.requests_attempted, 1);
            assert!(report.failure.is_some());
            assert_eq!(report.brief.pending_reviews, 2);
            assert!(!serde_json::to_string(&report).unwrap().contains("secret"));
            server.finish();
        }
        let server = Server::new(vec![
            http(200, "", json!({"models":[entry()]}).to_string().as_bytes()),
            http(200, "", &[b' '; 16385]),
        ]);
        let report = explain(brief(), MODEL.into(), port(&server), true).unwrap();
        assert_eq!(report.failure, Some(INVALID));
        assert_eq!(report.requests_attempted, 2);
        server.finish();
    }

    #[test]
    fn output_must_be_a_complete_single_summary() {
        for text in ["", "a\nb", "a\x1bb", "a\u{202e}b", &"x".repeat(481)] {
            let mut r = reply();
            r["message"]["content"] = json!(json!({"summary":text}).to_string());
            assert!(summary(&r, MODEL).is_err());
        }
        for (pointer, value) in [
            ("/done", json!(false)),
            ("/model", json!("other")),
            ("/done_reason", json!("length")),
            ("/message/role", json!("tool")),
            (
                "/message/content",
                json!(r#"{"summary":"test","grant":true}"#),
            ),
        ] {
            let mut r = reply();
            *r.pointer_mut(pointer).unwrap() = value;
            assert!(summary(&r, MODEL).is_err());
        }
        let mut r = reply();
        r["message"]["tool_calls"] = json!([{}]);
        assert!(summary(&r, MODEL).is_err());
    }
}
