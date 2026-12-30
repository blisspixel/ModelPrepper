//! Read-only Model Context Protocol (MCP) server over newline-delimited JSON-RPC 2.0 stdio.
//!
//! Exposes strictly read-only vault inspection and offline guidance tools backed by the
//! same core Rust reports as the CLI `--json` commands. Approvals, downloads, schedule
//! changes, settings mutations, and arbitrary file paths are intentionally unavailable.

use crate::{Config, Error, Result};
use serde_json::{Map, Value, json};
use std::io::{self, BufRead, Read, Write};
use std::path::Path;

/// Legacy revision negotiated by initialize.
pub const PROTOCOL_VERSION: &str = "2025-06-18";
const STATELESS_VERSION: &str = "2026-07-28";
const VERSION_KEY: &str = "io.modelcontextprotocol/protocolVersion";
const CAPABILITIES_KEY: &str = "io.modelcontextprotocol/clientCapabilities";
const CLIENT_KEY: &str = "io.modelcontextprotocol/clientInfo";

/// Maximum accepted JSON-RPC request line length (64 KiB).
pub const MAX_REQUEST_BYTES: usize = 64 * 1024;

/// Maximum accepted configuration file size (2 MiB, matching CLI text inputs).
const MAX_CONFIG_BYTES: u64 = 2 * 1024 * 1024;

const ERR_PARSE: i64 = -32700;
const ERR_INVALID_REQUEST: i64 = -32600;
const ERR_METHOD_NOT_FOUND: i64 = -32601;
const ERR_INVALID_PARAMS: i64 = -32602;

const SERVER_INSTRUCTIONS: &str = "Read-only ModelPrepper vault inspection server. Tools return the same JSON reports as the CLI. Approvals, downloads, schedule changes, settings mutations, and network requests are intentionally unavailable over MCP.";

/// Run the read-only MCP server on standard input and output.
pub fn serve_stdio(config_path: &Path) -> io::Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    serve(config_path, stdin.lock(), stdout.lock())
}

/// Serve newline-delimited JSON-RPC 2.0 requests from `reader` and write responses to `writer`.
pub fn serve<R: BufRead, W: Write>(
    config_path: &Path,
    mut reader: R,
    mut writer: W,
) -> io::Result<()> {
    let mut buf = Vec::new();
    loop {
        buf.clear();
        let response = match read_bounded_line(&mut reader, &mut buf, MAX_REQUEST_BYTES)? {
            ReadLine::Eof => return Ok(()),
            ReadLine::TooLong => Some(rpc_error(
                Value::Null,
                ERR_INVALID_REQUEST,
                format!("request exceeds {MAX_REQUEST_BYTES} byte limit"),
            )),
            ReadLine::Line => match std::str::from_utf8(&buf) {
                Err(_) => Some(rpc_error(
                    Value::Null,
                    ERR_PARSE,
                    "invalid UTF-8 in request",
                )),
                Ok(text) => {
                    let trimmed = text.trim();
                    if trimmed.is_empty() {
                        None
                    } else {
                        handle_line(config_path, trimmed)
                    }
                }
            },
        };
        if let Some(reply) = response
            && !write_response(&mut writer, &reply)?
        {
            return Ok(());
        }
    }
}

enum ReadLine {
    Eof,
    Line,
    TooLong,
}

fn read_bounded_line<R: BufRead>(
    reader: &mut R,
    buf: &mut Vec<u8>,
    limit: usize,
) -> io::Result<ReadLine> {
    let mut total = 0usize;
    loop {
        let available = match reader.fill_buf() {
            Ok(slice) => slice,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        if available.is_empty() {
            return Ok(if total == 0 {
                ReadLine::Eof
            } else {
                ReadLine::Line
            });
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            let take = pos + 1;
            if total.saturating_add(take) > limit {
                reader.consume(take);
                return Ok(ReadLine::TooLong);
            }
            buf.extend_from_slice(&available[..take]);
            reader.consume(take);
            return Ok(ReadLine::Line);
        }
        let len = available.len();
        if total.saturating_add(len) > limit {
            reader.consume(len);
            drain_until_newline(reader)?;
            return Ok(ReadLine::TooLong);
        }
        buf.extend_from_slice(available);
        total += len;
        reader.consume(len);
    }
}

fn drain_until_newline<R: BufRead>(reader: &mut R) -> io::Result<()> {
    loop {
        let available = match reader.fill_buf() {
            Ok(slice) => slice,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        if available.is_empty() {
            return Ok(());
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            reader.consume(pos + 1);
            return Ok(());
        }
        let len = available.len();
        reader.consume(len);
    }
}

fn write_response<W: Write>(writer: &mut W, response: &Value) -> io::Result<bool> {
    let encoded = serde_json::to_string(response).map_err(io::Error::other)?;
    match writeln!(writer, "{encoded}").and_then(|()| writer.flush()) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(false),
        Err(error) => Err(error),
    }
}

/// Process one JSON-RPC 2.0 request line. Returns `None` for notifications.
pub fn handle_line(config_path: &Path, line: &str) -> Option<Value> {
    let parsed: Value = match serde_json::from_str(line) {
        Ok(value) => value,
        Err(_) => return Some(rpc_error(Value::Null, ERR_PARSE, "invalid JSON")),
    };
    handle_message(config_path, parsed)
}

fn is_valid_request_id(value: &Value) -> bool {
    matches!(value, Value::String(_))
        || matches!(value, Value::Number(num) if num.is_i64() || num.is_u64())
}

fn error_id(raw: Option<&Value>) -> Value {
    raw.filter(|value| is_valid_request_id(value))
        .cloned()
        .unwrap_or(Value::Null)
}

fn require_optional_object_params(params: Option<&Value>) -> std::result::Result<(), &'static str> {
    match params {
        None | Some(Value::Null) | Some(Value::Object(_)) => Ok(()),
        Some(_) => Err("params must be an object"),
    }
}

fn handle_message(config_path: &Path, message: Value) -> Option<Value> {
    let Some(obj) = message.as_object() else {
        return Some(rpc_error(
            Value::Null,
            ERR_INVALID_REQUEST,
            "request must be a JSON object",
        ));
    };
    let raw_id = obj.get("id");
    if let Some(id) = raw_id
        && !is_valid_request_id(id)
    {
        return Some(rpc_error(
            Value::Null,
            ERR_INVALID_REQUEST,
            "id must be a string or number",
        ));
    }
    let reply_id = error_id(raw_id);
    if obj.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Some(rpc_error(
            reply_id,
            ERR_INVALID_REQUEST,
            "jsonrpc must be \"2.0\"",
        ));
    }
    let Some(method) = obj.get("method").and_then(Value::as_str) else {
        return Some(rpc_error(
            reply_id,
            ERR_INVALID_REQUEST,
            "method must be a string",
        ));
    };
    // JSON-RPC 2.0 notifications omit `id` and never receive a response.
    let id = raw_id?.clone();
    let params = obj.get("params");
    let meta = params.and_then(|p| p.get("_meta"));
    if meta.is_some_and(|value| !value.is_object()) {
        return Some(rpc_error(id, ERR_INVALID_PARAMS, "_meta must be an object"));
    }
    // Legacy clients can also send progress tokens or tracing metadata.
    // Only the versioned protocol fields select stateless handling.
    let stateless = method == "server/discover"
        || meta.is_some_and(|m| {
            [VERSION_KEY, CAPABILITIES_KEY, CLIENT_KEY]
                .iter()
                .any(|key| m.get(*key).is_some())
        });
    if stateless && let Err(error) = validate_metadata(&id, meta) {
        return Some(error);
    }
    let mut response = dispatch(config_path, id, method, params, stateless);
    if stateless && let Some(result) = response.get_mut("result") {
        result["resultType"] = json!("complete");
        result["_meta"] = json!({"io.modelcontextprotocol/serverInfo": server_info()});
    }
    Some(response)
}

fn server_info() -> Value {
    json!({"name":"modelprepper","version":env!("CARGO_PKG_VERSION")})
}

fn validate_metadata(id: &Value, meta: Option<&Value>) -> std::result::Result<(), Value> {
    let Some(meta) = meta else {
        return Err(rpc_error(
            id.clone(),
            ERR_INVALID_PARAMS,
            "missing request metadata",
        ));
    };
    let Some(version) = meta.get(VERSION_KEY).and_then(Value::as_str) else {
        return Err(rpc_error(
            id.clone(),
            ERR_INVALID_PARAMS,
            "protocolVersion must be a string",
        ));
    };
    if version != STATELESS_VERSION {
        let mut error = rpc_error(id.clone(), -32022, "Unsupported protocol version");
        error["error"]["data"] = json!({"supported":[STATELESS_VERSION],"requested":version});
        return Err(error);
    }
    if !meta.get(CAPABILITIES_KEY).is_some_and(Value::is_object) {
        return Err(rpc_error(
            id.clone(),
            ERR_INVALID_PARAMS,
            "clientCapabilities must be an object",
        ));
    }
    if let Some(info) = meta.get(CLIENT_KEY)
        && !(info["name"].is_string() && info["version"].is_string())
    {
        return Err(rpc_error(
            id.clone(),
            ERR_INVALID_PARAMS,
            "clientInfo needs a name and version",
        ));
    }
    Ok(())
}

fn dispatch(
    config_path: &Path,
    id: Value,
    method: &str,
    params: Option<&Value>,
    stateless: bool,
) -> Value {
    match method {
        "server/discover" => rpc_result(
            id,
            json!({
                "supportedVersions": [STATELESS_VERSION],
                "capabilities": {"tools":{"listChanged":false}},
                "instructions": SERVER_INSTRUCTIONS
            }),
        ),
        "initialize" if !stateless => {
            if let Err(msg) = require_optional_object_params(params) {
                return rpc_error(id, ERR_INVALID_PARAMS, msg);
            }
            rpc_result(
                id,
                json!({
                    "protocolVersion": PROTOCOL_VERSION,
                    "capabilities": {
                        "tools": {
                            "listChanged": false
                        }
                    },
                    "serverInfo": server_info(),
                    "instructions": SERVER_INSTRUCTIONS
                }),
            )
        }
        "ping" => {
            if let Err(msg) = require_optional_object_params(params) {
                return rpc_error(id, ERR_INVALID_PARAMS, msg);
            }
            rpc_result(id, json!({}))
        }
        "tools/list" => {
            if let Err(msg) = require_optional_object_params(params) {
                return rpc_error(id, ERR_INVALID_PARAMS, msg);
            }
            rpc_result(id, json!({ "tools": tool_definitions() }))
        }
        "tools/call" => handle_tool_call(config_path, id, params),
        _ => rpc_error(
            id,
            ERR_METHOD_NOT_FOUND,
            format!("method not found: {method}"),
        ),
    }
}

fn allowed_args(tool_name: &str) -> Option<&'static [&'static str]> {
    match tool_name {
        "vault_brief" | "vault_status" | "vault_alerts" | "vault_settings" | "vault_protected"
        | "vault_cluster" | "starter_list" => Some(&[]),
        "vault_tool_links" => Some(&["plan"]),
        "vault_replica_budget" => Some(&["available_bytes"]),
        "vault_retention_preview" => Some(&["mode", "keep_revisions"]),
        "vault_runner_handoff" => Some(&["plan", "target"]),
        "tool_guide" => Some(&["topic"]),
        "catalog_languages" => Some(&["lang"]),
        _ => None,
    }
}

fn handle_tool_call(config_path: &Path, id: Value, params: Option<&Value>) -> Value {
    let Some(obj) = params.and_then(Value::as_object) else {
        return rpc_error(id, ERR_INVALID_PARAMS, "params must be an object");
    };
    let Some(name) = obj.get("name").and_then(Value::as_str) else {
        return rpc_error(id, ERR_INVALID_PARAMS, "tool name must be a string");
    };
    let Some(allowed) = allowed_args(name) else {
        return rpc_error(
            id,
            ERR_INVALID_PARAMS,
            format!("unknown or unavailable read-only tool: {name}"),
        );
    };
    let empty = Map::new();
    let args = match obj.get("arguments") {
        None | Some(Value::Null) => &empty,
        Some(Value::Object(map)) => map,
        Some(_) => {
            return rpc_error(id, ERR_INVALID_PARAMS, "tool arguments must be an object");
        }
    };
    for key in args.keys() {
        if !allowed.contains(&key.as_str()) {
            return rpc_error(
                id,
                ERR_INVALID_PARAMS,
                format!("unexpected argument: {key}"),
            );
        }
    }

    let outcome = match name {
        "vault_brief" => call_vault_brief(config_path),
        "vault_status" => call_vault_status(config_path),
        "vault_alerts" => call_vault_alerts(config_path),
        "vault_settings" => call_vault_settings(config_path),
        "vault_protected" => call_vault_protected(config_path),
        "vault_cluster" => call_vault_cluster(config_path),
        "vault_replica_budget" => {
            let available_bytes = match args.get("available_bytes") {
                None => None,
                Some(value) => match value.as_u64() {
                    Some(bytes) => Some(bytes),
                    None => {
                        return rpc_error(
                            id,
                            ERR_INVALID_PARAMS,
                            "argument `available_bytes` must be a non-negative 64-bit integer",
                        );
                    }
                },
            };
            call_vault_replica_budget(config_path, available_bytes)
        }
        "vault_tool_links" => match optional_string_arg(args, "plan") {
            Ok(plan) => call_vault_tool_links(config_path, plan),
            Err(msg) => return rpc_error(id, ERR_INVALID_PARAMS, msg),
        },
        "vault_retention_preview" => {
            let mode = match optional_string_arg(args, "mode") {
                Ok(m) => m,
                Err(msg) => return rpc_error(id, ERR_INVALID_PARAMS, msg),
            };
            let keep_revisions = match optional_usize_arg(args, "keep_revisions") {
                Ok(Some(0)) => {
                    return rpc_error(
                        id,
                        ERR_INVALID_PARAMS,
                        "argument `keep_revisions` must be at least 1",
                    );
                }
                Ok(k) => k,
                Err(msg) => return rpc_error(id, ERR_INVALID_PARAMS, msg),
            };
            call_vault_retention_preview(config_path, mode, keep_revisions)
        }
        "vault_runner_handoff" => {
            let plan = match optional_string_arg(args, "plan") {
                Ok(Some(p)) if !p.trim().is_empty() => p,
                Ok(_) => {
                    return rpc_error(
                        id,
                        ERR_INVALID_PARAMS,
                        "argument `plan` must be a non-empty string",
                    );
                }
                Err(msg) => return rpc_error(id, ERR_INVALID_PARAMS, msg),
            };
            let target = match optional_string_arg(args, "target") {
                Ok(Some(t)) if !t.trim().is_empty() => t,
                Ok(_) => {
                    return rpc_error(
                        id,
                        ERR_INVALID_PARAMS,
                        "argument `target` must be a non-empty string",
                    );
                }
                Err(msg) => return rpc_error(id, ERR_INVALID_PARAMS, msg),
            };
            call_vault_runner_handoff(config_path, plan, target)
        }
        "starter_list" => call_starter_list(config_path),
        "tool_guide" => match optional_string_arg(args, "topic") {
            Ok(topic) => call_tool_guide(topic),
            Err(msg) => return rpc_error(id, ERR_INVALID_PARAMS, msg),
        },
        "catalog_languages" => match optional_string_arg(args, "lang") {
            Ok(lang) => call_catalog_languages(lang),
            Err(msg) => return rpc_error(id, ERR_INVALID_PARAMS, msg),
        },
        _ => unreachable!("checked by allowed_args"),
    };

    match outcome {
        Ok(report) => tool_ok(id, report),
        Err(error) => tool_err(id, &error),
    }
}

fn optional_string_arg<'a>(
    args: &'a Map<String, Value>,
    key: &str,
) -> std::result::Result<Option<&'a str>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.as_str())),
        Some(_) => Err(format!("argument `{key}` must be a string")),
    }
}

fn optional_usize_arg(
    args: &Map<String, Value>,
    key: &str,
) -> std::result::Result<Option<usize>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(num)) => num
            .as_u64()
            .and_then(|v| usize::try_from(v).ok())
            .map(Some)
            .ok_or_else(|| format!("argument `{key}` must be a non-negative integer")),
        Some(_) => Err(format!("argument `{key}` must be a non-negative integer")),
    }
}

fn read_bounded_config(config_path: &Path) -> Result<String> {
    let file = std::fs::File::open(config_path)
        .map_err(|_| Error::new("config_unreadable", "cannot read configured vault file"))?;
    let mut bytes = Vec::new();
    file.take(MAX_CONFIG_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::new("config_unreadable", "cannot read configured vault file"))?;
    if bytes.len() as u64 > MAX_CONFIG_BYTES {
        return Err(Error::new(
            "config_too_large",
            format!("configured vault file exceeds {MAX_CONFIG_BYTES} byte limit"),
        ));
    }
    let text = String::from_utf8(bytes).map_err(|_| {
        Error::new(
            "config_unreadable",
            "configured vault file is not valid UTF-8",
        )
    })?;
    Ok(text.strip_prefix('\u{feff}').unwrap_or(&text).to_owned())
}

fn load_located(config_path: &Path) -> Result<Config> {
    let text = read_bounded_config(config_path)?;
    let mut loaded = Config::parse(&text)?;
    loaded.inspect_only = true;
    crate::vault::locate(&loaded, config_path)
}

fn to_value(report: impl serde::Serialize) -> Result<Value> {
    serde_json::to_value(report).map_err(|error| Error::new("serialize_failed", error.to_string()))
}

fn call_vault_brief(config_path: &Path) -> Result<Value> {
    let located = load_located(config_path)?;
    to_value(crate::vault::brief(&located)?)
}

fn call_vault_status(config_path: &Path) -> Result<Value> {
    let located = load_located(config_path)?;
    to_value(crate::vault::overview(&located)?)
}

fn call_vault_alerts(config_path: &Path) -> Result<Value> {
    let located = load_located(config_path)?;
    to_value(crate::vault::alerts(&located)?)
}

fn call_vault_settings(config_path: &Path) -> Result<Value> {
    let located = load_located(config_path)?;
    let stored = match crate::vault::stored_bytes(&located) {
        Err(error) if error.code == "catalog_upgrade_required" => return Err(error),
        result => result.ok(),
    };
    to_value(crate::settings::view(config_path, &located, stored))
}

fn call_vault_protected(config_path: &Path) -> Result<Value> {
    let located = load_located(config_path)?;
    to_value(crate::vault::protected_plans(&located)?)
}

fn call_vault_cluster(config_path: &Path) -> Result<Value> {
    let located = load_located(config_path)?;
    to_value(crate::vault::cluster(&located)?)
}

fn call_vault_replica_budget(config_path: &Path, available_bytes: Option<u64>) -> Result<Value> {
    let located = load_located(config_path)?;
    to_value(crate::vault::replica_budget::build(
        &located,
        available_bytes,
    )?)
}

fn call_vault_tool_links(config_path: &Path, plan: Option<&str>) -> Result<Value> {
    let located = load_located(config_path)?;
    // Strictly catalog-only: never triggers disk rehashing over MCP.
    to_value(crate::vault::tool_links(&located, plan, false)?)
}

fn call_vault_retention_preview(
    config_path: &Path,
    mode: Option<&str>,
    keep_revisions: Option<usize>,
) -> Result<Value> {
    let located = load_located(config_path)?;
    let mut policy = crate::vault::RetentionPolicy::default_for(&located);
    if let Some(raw_mode) = mode {
        policy.mode = crate::vault::RetentionMode::parse(raw_mode)?;
    }
    if let Some(keep) = keep_revisions {
        policy.keep_revisions = keep;
    }
    to_value(crate::vault::retention_preview(&located, policy)?)
}

fn call_vault_runner_handoff(config_path: &Path, plan: &str, target: &str) -> Result<Value> {
    let located = load_located(config_path)?;
    let parsed_target = crate::runner::RunnerTarget::parse(target)?;
    to_value(crate::runner::handoff(&located, plan, parsed_target)?)
}

fn call_starter_list(config_path: &Path) -> Result<Value> {
    let located = match std::fs::symlink_metadata(config_path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(_) => {
            return Err(Error::new(
                "config_unreadable",
                "cannot read configured vault file",
            ));
        }
        Ok(_) => Some(load_located(config_path)?),
    };
    to_value(crate::fit::starter_report(located.as_ref())?)
}

fn call_tool_guide(topic: Option<&str>) -> Result<Value> {
    to_value(crate::tool_guide::report(topic)?)
}

fn call_catalog_languages(lang: Option<&str>) -> Result<Value> {
    to_value(crate::i18n::languages_report(lang))
}

fn readonly_annotations() -> Value {
    json!({
        "readOnlyHint": true,
        "destructiveHint": false,
        "idempotentHint": true,
        "openWorldHint": false
    })
}

/// Return the list of read-only MCP tool definitions.
pub fn tool_definitions() -> Vec<Value> {
    let empty_schema = json!({
        "type": "object",
        "properties": {},
        "additionalProperties": false
    });
    let annotations = readonly_annotations();
    vec![
        json!({
            "name": "vault_brief",
            "description": "Summarize local disk warnings, preserved counts, and latest open alert age without listing model names or paths (same report as `modelprepper brief --json`).",
            "inputSchema": empty_schema,
            "annotations": annotations
        }),
        json!({
            "name": "vault_status",
            "description": "Inspect the local catalog, preserved copies, replica counts, disk identities, and saved publisher alerts offline (same report as `modelprepper status --json`).",
            "inputSchema": empty_schema,
            "annotations": annotations
        }),
        json!({
            "name": "vault_alerts",
            "description": "List unresolved publisher access changes recorded in the local catalog without contacting any network host (same report as `modelprepper alerts --json`).",
            "inputSchema": empty_schema,
            "annotations": annotations
        }),
        json!({
            "name": "vault_settings",
            "description": "Read current vault configuration settings including storage quota, reserve, weekly transfer cap, download window, and check frequency (same report as `modelprepper settings --json`).",
            "inputSchema": empty_schema,
            "annotations": annotations
        }),
        json!({
            "name": "vault_protected",
            "description": "List revision plans explicitly protected from future cleanup or retention previews (same report as `modelprepper protected --json`).",
            "inputSchema": empty_schema,
            "annotations": annotations
        }),
        json!({
            "name": "vault_cluster",
            "description": "Summarize offline capability stacks, replica coverage, tool links, verification status, and missing declared bases across preserved models (same report as `modelprepper cluster --json`).",
            "inputSchema": empty_schema,
            "annotations": annotations
        }),
        json!({
            "name": "vault_tool_links",
            "description": "List links and unlinked model plans and tool archives without rehashing disk files (same report as `modelprepper tool-links --json`).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "plan": {
                        "type": "string",
                        "description": "Optional plan ID to filter recorded tool links."
                    }
                },
                "additionalProperties": false
            },
            "annotations": annotations
        }),
        json!({
            "name": "vault_replica_budget",
            "description": "Estimate optional backup space and suggest a subset for open repository alerts within an explicit byte allowance. No copy is created or verified (same report as `modelprepper replica-budget --json`).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "available_bytes": {
                        "type": "integer",
                        "minimum": 0,
                        "maximum": u64::MAX,
                        "description": "Optional usable payload allowance in bytes after reserve, staging and overhead."
                    }
                },
                "additionalProperties": false
            },
            "annotations": annotations
        }),
        json!({
            "name": "vault_retention_preview",
            "description": "Preview retention pools and protected-stash usage offline in strict dry-run mode without deleting or mutating anything (same report as `modelprepper retention-preview --json`).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "mode": {
                        "type": "string",
                        "enum": ["keep-all", "make-room"],
                        "description": "Optional retention mode to preview (defaults to keep-all)."
                    },
                    "keep_revisions": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "Optional newest sealed revisions to keep per repository under make-room."
                    }
                },
                "additionalProperties": false
            },
            "annotations": annotations
        }),
        json!({
            "name": "vault_runner_handoff",
            "description": "Generate read-only quoted runner hand-off commands and copy/move warnings for one preserved model plan without executing a runner or mutating the vault (same report as `modelprepper runner --json`).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "plan": {
                        "type": "string",
                        "description": "64-character hex plan ID of the preserved model copy."
                    },
                    "target": {
                        "type": "string",
                        "enum": ["llama-cpp", "ollama", "lm-studio", "jan", "vllm"],
                        "description": "Target local runtime runner."
                    }
                },
                "required": ["plan", "target"],
                "additionalProperties": false
            },
            "annotations": annotations
        }),
        json!({
            "name": "starter_list",
            "description": "Return the offline dated starter list paired with local hardware memory and disk fit estimates (same report as `modelprepper add --starter --json`).",
            "inputSchema": empty_schema,
            "annotations": annotations
        }),
        json!({
            "name": "tool_guide",
            "description": "Return offline preparation guidance for local model tooling (same report as `modelprepper tool-guide --json`).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "topic": {
                        "type": "string",
                        "enum": crate::tool_guide::GUIDES.iter().map(|guide| guide.id).collect::<Vec<_>>(),
                        "description": "Optional tool guide topic."
                    }
                },
                "additionalProperties": false
            },
            "annotations": annotations
        }),
        json!({
            "name": "catalog_languages",
            "description": "List compiled offline languages and localized setup, review-vs-approval, and recovery notices (same report as `modelprepper languages --json`).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "lang": {
                        "type": "string",
                        "description": "Optional BCP-47 locale override."
                    }
                },
                "additionalProperties": false
            },
            "annotations": annotations
        }),
    ]
}

fn rpc_result(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result
    })
}

fn rpc_error(id: Value, code: i64, message: impl Into<String>) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message.into()
        }
    })
}

fn tool_ok(id: Value, report: Value) -> Value {
    let text = serde_json::to_string(&report).unwrap_or_else(|_| "{}".to_owned());
    rpc_result(
        id,
        json!({
            "content": [{ "type": "text", "text": text }],
            "structuredContent": report,
            "isError": false
        }),
    )
}

fn redacted_error_message(error: &Error) -> String {
    match error.code {
        "input_read_failed" | "vault_io_failed" => {
            if let Some((_, detail)) = error.message.rsplit_once(": ") {
                format!("local file operation failed: {detail}")
            } else {
                "local file operation failed".into()
            }
        }
        _ => error.message.clone(),
    }
}

/// Build harness registration snippets without editing any external config file.
pub fn print_harness_config(harness: &str, config_path: Option<&Path>) -> Result<Value> {
    let mut args = vec!["mcp".to_owned()];
    if let Some(cfg) = config_path {
        let cfg_text = cfg.display().to_string();
        if cfg_text.chars().any(char::is_control) {
            return Err(Error::new(
                "unsafe_path",
                "configuration path contains control characters",
            ));
        }
        args.push("--config".to_owned());
        args.push(cfg_text);
    }
    let key = harness.trim().to_ascii_lowercase();
    let quoted_args = args
        .iter()
        .map(|a| {
            let safe = !a.is_empty()
                && a.bytes().all(|b| {
                    b.is_ascii_alphanumeric()
                        || matches!(b, b'.' | b'_' | b'/' | b'@' | b':' | b'+' | b'-')
                });
            if safe {
                a.clone()
            } else {
                format!("'{}'", a.replace('\'', "'\\''"))
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    let (normalized, command, config_json, note) = match key.as_str() {
        "claude" | "claude-code" => (
            "claude",
            format!("claude mcp add modelprepper -- modelprepper {quoted_args}"),
            json!({
                "mcpServers": {
                    "modelprepper": {
                        "type": "stdio",
                        "command": "modelprepper",
                        "args": args
                    }
                }
            }),
            "Add to Claude Code manually; this command never edits external config files.",
        ),
        "codex" => (
            "codex",
            format!("codex mcp add modelprepper -- modelprepper {quoted_args}"),
            json!({
                "modelprepper": {
                    "type": "stdio",
                    "command": "modelprepper",
                    "args": args
                }
            }),
            "Add to Codex manually; keep read-only MCP scope bound at launch.",
        ),
        "gemini" | "gemini-cli" => (
            "gemini",
            format!("gemini mcp add modelprepper modelprepper {quoted_args}"),
            json!({
                "mcpServers": {
                    "modelprepper": {
                        "command": "modelprepper",
                        "args": args
                    }
                }
            }),
            "Add to Gemini CLI manually; approval stays in the terminal or desktop app.",
        ),
        "vscode" | "vs-code" | "copilot" => (
            "vscode",
            format!("Add the JSON snippet to .vscode/mcp.json (modelprepper {quoted_args})"),
            json!({
                "servers": {
                    "modelprepper": {
                        "type": "stdio",
                        "command": "modelprepper",
                        "args": args
                    }
                }
            }),
            "Paste into VS Code mcp.json; ModelPrepper never modifies editor settings.",
        ),
        "generic" => (
            "generic",
            format!("modelprepper {quoted_args}"),
            json!({
                "mcpServers": {
                    "modelprepper": {
                        "type": "stdio",
                        "command": "modelprepper",
                        "args": args
                    }
                }
            }),
            "Standard read-only stdio MCP server configuration.",
        ),
        other => {
            return Err(Error::new(
                "invalid_usage",
                format!(
                    "unsupported harness {other:?}; expected claude, codex, gemini, vscode, or generic"
                ),
            ));
        }
    };
    Ok(json!({
        "schema_version": 1,
        "harness": normalized,
        "read_only": true,
        "command": command,
        "config": config_json,
        "note": note,
        "files_modified": false
    }))
}

fn tool_err(id: Value, error: &Error) -> Value {
    let mut err_obj = serde_json::Map::new();
    err_obj.insert("code".into(), json!(error.code));
    err_obj.insert("message".into(), json!(redacted_error_message(error)));
    err_obj.insert("retry".into(), json!(error.retry_class()));
    if let Some(secs) = error.retry_after_seconds {
        err_obj.insert("retry_after_seconds".into(), json!(secs));
    }
    let payload = json!({ "error": err_obj });
    let text = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_owned());
    rpc_result(
        id,
        json!({
            "content": [{ "type": "text", "text": text }],
            "structuredContent": payload,
            "isError": true
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufReader, Cursor};

    struct BrokenPipeWriter;
    impl Write for BrokenPipeWriter {
        fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
            Err(io::Error::new(io::ErrorKind::BrokenPipe, "closed"))
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn inspection_refuses_migration_and_keeps_the_catalog_bytes() {
        let (dir, cfg) = initialized_vault();
        let path = dir.path().join("catalog/catalog.sqlite3");
        for version in [12, 9] {
            let db = rusqlite::Connection::open(&path).unwrap();
            db.pragma_update(None, "user_version", version).unwrap();
            drop(db);
            let before = std::fs::read(&path).unwrap();
            let mut cli_config = load_located(&cfg).unwrap();
            cli_config.inspect_only = false;
            let snapshot = crate::tui::TuiSnapshot::load(&cli_config);
            if version == 9 {
                assert_eq!(snapshot.err().unwrap().code, "catalog_upgrade_required");
            } else {
                assert!(snapshot.is_ok());
            }
            assert_eq!(std::fs::read(&path).unwrap(), before);
            for name in [
                "vault_brief",
                "vault_status",
                "vault_alerts",
                "vault_settings",
                "vault_protected",
                "vault_cluster",
                "vault_replica_budget",
                "vault_tool_links",
                "vault_retention_preview",
                "starter_list",
            ] {
                let request =
                    json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name}});
                let response = handle_line(&cfg, &request.to_string()).unwrap();
                let result = &response["result"];
                if version == 9 && name != "starter_list" {
                    assert_eq!(
                        result["structuredContent"]["error"]["code"], "catalog_upgrade_required",
                        "{name}: {response}"
                    );
                } else {
                    assert_eq!(result["isError"], false, "{name}: {response}");
                }
                assert_eq!(std::fs::read(&path).unwrap(), before, "{name}");
            }
        }
    }

    fn initialized_vault() -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = std::fs::canonicalize(dir.path()).expect("canonical tempdir");
        let cat = root.join("catalog");
        let vol = root.join("vol");
        std::fs::create_dir_all(&vol).expect("vol dir");
        let config_path = root.join("modelprepper.toml");
        let mut cfg = Config::default_for(cat, vol);
        cfg.storage.min_free_bytes = 0;
        std::fs::write(&config_path, toml::to_string(&cfg).expect("toml")).expect("write config");
        let loaded = Config::parse(&std::fs::read_to_string(&config_path).unwrap()).unwrap();
        let located = crate::vault::locate(&loaded, &config_path).unwrap();
        crate::vault::initialize(&located).unwrap();
        (dir, config_path)
    }

    #[test]
    fn initialize_ping_and_tools_list_return_readonly_contract() {
        let (_dir, cfg) = initialized_vault();
        let input = [
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}).to_string(),
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}).to_string(),
            json!({"jsonrpc": "2.0", "id": 2, "method": "ping"}).to_string(),
            json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list", "params": null}).to_string(),
        ]
        .join("\r\n")
            + "\r\n\r\n";

        let mut out = Vec::new();
        let reader = BufReader::with_capacity(16, Cursor::new(input.as_bytes()));
        serve(&cfg, reader, &mut out).expect("serve");
        let lines: Vec<Value> = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        // Notification produces no reply, so 3 responses total.
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0]["id"], 1);
        assert_eq!(lines[0]["result"]["protocolVersion"], PROTOCOL_VERSION);
        assert_eq!(lines[0]["result"]["serverInfo"]["name"], "modelprepper");
        assert_eq!(lines[1]["id"], 2);
        assert_eq!(lines[1]["result"], json!({}));

        let tools = lines[2]["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 13);
        let guide = tools
            .iter()
            .find(|tool| tool["name"] == "tool_guide")
            .unwrap();
        let topics = &guide["inputSchema"]["properties"]["topic"]["enum"];
        assert_eq!(topics.as_array().unwrap().len(), 8);
        assert!(call_tool_guide(Some("security-research")).is_err());
        for id in ["documents", "transcribe", "vision"] {
            assert!(topics.as_array().unwrap().iter().any(|topic| topic == id));
            let reply = handle_line(
                &cfg,
                &json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "method": "tools/call",
                    "params": { "name": "tool_guide", "arguments": { "topic": id } }
                })
                .to_string(),
            )
            .unwrap();
            let report = &reply["result"]["structuredContent"];
            assert_eq!(report["network_contact"], false);
            assert_eq!(report["guides"][0]["id"], id);
        }
        let budget = tools
            .iter()
            .find(|tool| tool["name"] == "vault_replica_budget")
            .unwrap();
        let schema = &budget["inputSchema"];
        assert_eq!(schema["properties"].as_object().unwrap().len(), 1);
        assert!(schema.get("required").is_none());
        let allowance = &schema["properties"]["available_bytes"];
        assert_eq!(allowance["type"], "integer");
        assert_eq!(allowance["minimum"], 0);
        assert_eq!(allowance["maximum"], u64::MAX);
        for tool in tools {
            assert_eq!(tool["annotations"]["readOnlyHint"], true);
            assert_eq!(tool["annotations"]["destructiveHint"], false);
            assert_eq!(tool["annotations"]["openWorldHint"], false);
            assert_eq!(tool["inputSchema"]["additionalProperties"], false);
        }
    }

    #[test]
    fn all_readonly_tools_match_core_reports() {
        let (_dir, cfg) = initialized_vault();
        for tool_name in [
            "vault_brief",
            "vault_status",
            "vault_alerts",
            "vault_settings",
            "vault_protected",
            "vault_cluster",
            "vault_replica_budget",
            "vault_tool_links",
            "vault_retention_preview",
            "starter_list",
            "tool_guide",
            "catalog_languages",
        ] {
            let req = json!({
                "jsonrpc": "2.0",
                "id": tool_name,
                "method": "tools/call",
                "params": { "name": tool_name, "arguments": {} }
            })
            .to_string();
            let resp = handle_line(&cfg, &req).expect("response");
            assert_eq!(resp["id"], tool_name);
            assert_eq!(
                resp["result"]["isError"], false,
                "tool {tool_name} failed: {resp}"
            );
            assert!(resp["result"]["structuredContent"].is_object());
            let text = resp["result"]["content"][0]["text"].as_str().unwrap();
            let parsed: Value = serde_json::from_str(text).unwrap();
            assert_eq!(parsed, resp["result"]["structuredContent"]);
        }

        // Optional arguments work for tool_guide and vault_tool_links (including explicit null).
        let guide = handle_line(
            &cfg,
            &json!({
                "jsonrpc": "2.0",
                "id": "g",
                "method": "tools/call",
                "params": { "name": "tool_guide", "arguments": { "topic": "agent" } }
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(guide["result"]["isError"], false);

        let guide_null = handle_line(
            &cfg,
            &json!({
                "jsonrpc": "2.0",
                "id": "gn",
                "method": "tools/call",
                "params": { "name": "tool_guide", "arguments": { "topic": null } }
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(guide_null["result"]["isError"], false);

        let links_null = handle_line(
            &cfg,
            &json!({
                "jsonrpc": "2.0",
                "id": "ln",
                "method": "tools/call",
                "params": { "name": "vault_tool_links", "arguments": null }
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(links_null["result"]["isError"], false);

        let links = handle_line(
            &cfg,
            &json!({
                "jsonrpc": "2.0",
                "id": "l",
                "method": "tools/call",
                "params": { "name": "vault_tool_links", "arguments": { "plan": "nonexistent" } }
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(links["result"]["isError"], true);

        let bad_topic = handle_line(
            &cfg,
            &json!({
                "jsonrpc": "2.0",
                "id": "t",
                "method": "tools/call",
                "params": { "name": "tool_guide", "arguments": { "topic": "unknown-topic" } }
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(bad_topic["result"]["isError"], true);

        let ret = handle_line(
            &cfg,
            &json!({
                "jsonrpc": "2.0",
                "id": "r",
                "method": "tools/call",
                "params": { "name": "vault_retention_preview", "arguments": { "mode": "make-room", "keep_revisions": 2 } }
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(ret["result"]["isError"], false);
        assert_eq!(ret["result"]["structuredContent"]["dry_run"], true);

        let langs = handle_line(
            &cfg,
            &json!({
                "jsonrpc": "2.0",
                "id": "la",
                "method": "tools/call",
                "params": { "name": "catalog_languages", "arguments": { "lang": "la" } }
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(langs["result"]["isError"], false);
        assert_eq!(langs["result"]["structuredContent"]["active"]["tag"], "la");

        // vault_runner_handoff matches core runner::handoff and rejects invalid inputs.
        let src_dir = cfg.parent().unwrap().join("tiny-model");
        std::fs::create_dir_all(&src_dir).unwrap();
        std::fs::write(src_dir.join("model.gguf"), b"tiny-gguf").unwrap();
        let mut located = load_located(&cfg).unwrap();
        located.inspect_only = false;
        let imported = crate::vault::import_baseline(
            &located,
            &src_dir,
            "example/mcp-runner",
            "0123456789abcdef0123456789abcdef01234567",
            "primary",
        )
        .unwrap();
        let direct = crate::runner::handoff(
            &located,
            &imported.plan_id,
            crate::runner::RunnerTarget::Ollama,
        )
        .unwrap();
        let via_mcp = handle_line(
            &cfg,
            &json!({
                "jsonrpc": "2.0",
                "id": "run",
                "method": "tools/call",
                "params": {
                    "name": "vault_runner_handoff",
                    "arguments": { "plan": imported.plan_id, "target": "ollama" }
                }
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(via_mcp["result"]["isError"], false);
        assert_eq!(
            via_mcp["result"]["structuredContent"],
            serde_json::to_value(direct).unwrap()
        );
        for bad_runner in [
            json!({ "name": "vault_runner_handoff", "arguments": {} }),
            json!({ "name": "vault_runner_handoff", "arguments": { "plan": imported.plan_id } }),
            json!({ "name": "vault_runner_handoff", "arguments": { "plan": 123, "target": "llama-cpp" } }),
            json!({ "name": "vault_runner_handoff", "arguments": { "plan": imported.plan_id, "target": 42 } }),
        ] {
            let resp = handle_line(
                &cfg,
                &json!({"jsonrpc":"2.0","id":"rb","method":"tools/call","params": bad_runner})
                    .to_string(),
            )
            .unwrap();
            assert_eq!(resp["error"]["code"], ERR_INVALID_PARAMS);
        }
        let bad_target = handle_line(
            &cfg,
            &json!({
                "jsonrpc": "2.0",
                "id": "rt",
                "method": "tools/call",
                "params": {
                    "name": "vault_runner_handoff",
                    "arguments": { "plan": imported.plan_id, "target": "unknown" }
                }
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(bad_target["result"]["isError"], true);
        assert_eq!(
            bad_target["result"]["structuredContent"]["error"]["code"],
            "invalid_usage"
        );
    }

    #[test]
    fn replica_budget_validates_allowance_before_opening_the_vault() {
        let (dir, cfg) = initialized_vault();
        let call = |path: &Path, args: Value| {
            let request = json!({
                "jsonrpc":"2.0", "id":"budget", "method":"tools/call",
                "params":{"name":"vault_replica_budget","arguments":args}
            });
            handle_line(path, &request.to_string()).unwrap()
        };
        let missing = dir.path().join("absent.toml");
        for bad in [
            json!(null),
            json!(-1),
            json!(1.0),
            json!(1.5),
            json!(false),
            json!("1"),
            json!([]),
            json!({}),
            json!(1e20),
        ] {
            let response = call(&missing, json!({"available_bytes":bad}));
            assert_eq!(response["error"]["code"], ERR_INVALID_PARAMS, "{response}");
        }
        for key in ["config", "path", "volume", "plan", "confirm"] {
            let response = call(&missing, json!({(key):"other"}));
            assert_eq!(response["error"]["code"], ERR_INVALID_PARAMS, "{response}");
        }
        for bytes in [0, u64::MAX] {
            let response = call(&cfg, json!({"available_bytes":bytes}));
            let report = &response["result"]["structuredContent"];
            assert_eq!(report["available_bytes"], bytes);
            assert_eq!(report["vault_mutated"], false);
            assert_eq!(report["transfer_authorized"], false);
            assert_eq!(report["network_contact"], false);
        }
    }

    #[test]
    fn refuses_write_tools_invalid_requests_and_oversized_lines() {
        let dir = tempfile::tempdir().unwrap();
        let missing_cfg = dir.path().join("missing.toml");

        // Write/approval tools are refused with -32602.
        for forbidden in [
            "decide",
            "fetch",
            "watch",
            "adopt",
            "protect",
            "schedule_install",
        ] {
            let resp = handle_line(
                &missing_cfg,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "tools/call",
                    "params": { "name": forbidden }
                })
                .to_string(),
            )
            .unwrap();
            assert_eq!(resp["error"]["code"], ERR_INVALID_PARAMS);
        }

        // Unknown method returns -32601.
        let unknown = handle_line(
            &missing_cfg,
            &json!({"jsonrpc": "2.0", "id": 9, "method": "resources/list"}).to_string(),
        )
        .unwrap();
        assert_eq!(unknown["error"]["code"], ERR_METHOD_NOT_FOUND);

        // Malformed JSON returns -32700.
        let bad_json = handle_line(&missing_cfg, "{not json").unwrap();
        assert_eq!(bad_json["error"]["code"], ERR_PARSE);

        // Non-object, wrong jsonrpc, missing method, and invalid id (null/object/bool) return -32600.
        for bad_req in [
            "[]",
            r#"{"jsonrpc":"1.0","id":1,"method":"ping"}"#,
            r#"{"jsonrpc":"2.0","id":1}"#,
            r#"{"jsonrpc":"2.0","id":null,"method":"ping"}"#,
            r#"{"jsonrpc":"2.0","id":{},"method":"ping"}"#,
            r#"{"jsonrpc":"2.0","id":true,"method":"ping"}"#,
        ] {
            let resp = handle_line(&missing_cfg, bad_req).unwrap();
            assert_eq!(resp["error"]["code"], ERR_INVALID_REQUEST);
        }

        // Invalid params on initialize, ping, tools/list, and tools/call return -32602.
        for bad_call in [
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":123}),
            json!({"jsonrpc":"2.0","id":1,"method":"ping","params":"bad"}),
            json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":[]}),
            json!({"jsonrpc":"2.0","id":1,"method":"tools/call"}),
            json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":123}}),
            json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"vault_brief","arguments":"bad"}}),
            json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"vault_brief","arguments":{"config":"/etc/passwd"}}}),
            json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"vault_tool_links","arguments":{"plan":42}}}),
            json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"vault_retention_preview","arguments":{"keep_revisions":"two"}}}),
            json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"vault_retention_preview","arguments":{"mode":42}}}),
            json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"catalog_languages","arguments":{"lang":42}}}),
            json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"tool_guide","arguments":{"topic":42}}}),
        ] {
            let resp = handle_line(&missing_cfg, &bad_call.to_string()).unwrap();
            assert_eq!(
                resp["error"]["code"], ERR_INVALID_PARAMS,
                "expected -32602 for {bad_call}"
            );
        }

        // Missing vault config returns isError: true without disclosing the host path.
        let missing_brief = handle_line(
            &missing_cfg,
            &json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"vault_brief"}})
                .to_string(),
        )
        .unwrap();
        assert_eq!(missing_brief["result"]["isError"], true);
        assert_eq!(
            missing_brief["result"]["structuredContent"]["error"]["code"],
            "config_unreadable"
        );
        assert!(
            !missing_brief["result"]["structuredContent"]["error"]["message"]
                .as_str()
                .unwrap()
                .contains("missing.toml")
        );

        let offline_starter = handle_line(
            &missing_cfg,
            &json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"starter_list"}})
                .to_string(),
        )
        .unwrap();
        assert_eq!(offline_starter["result"]["isError"], false);

        // Chunked reads: oversized line with newline, invalid UTF-8, valid ping, and oversized line at EOF without newline.
        let mut raw = vec![b'a'; MAX_REQUEST_BYTES + 128];
        raw.push(b'\n');
        raw.extend_from_slice(&[0xff, 0xfe, b'\n']);
        raw.extend_from_slice(br#"{"jsonrpc":"2.0","id":7,"method":"ping"}"#);
        raw.push(b'\n');
        raw.extend_from_slice(&vec![b'b'; MAX_REQUEST_BYTES + 32]);
        let mut out = Vec::new();
        let chunked = BufReader::with_capacity(64, Cursor::new(raw));
        serve(&missing_cfg, chunked, &mut out).unwrap();
        let responses: Vec<Value> = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(responses.len(), 4);
        assert_eq!(responses[0]["error"]["code"], ERR_INVALID_REQUEST);
        assert_eq!(responses[1]["error"]["code"], ERR_PARSE);
        assert_eq!(responses[2]["id"], 7);
        assert_eq!(responses[2]["result"], json!({}));
        assert_eq!(responses[3]["error"]["code"], ERR_INVALID_REQUEST);

        // BrokenPipe on stdout exits cleanly with Ok(()).
        let ping = br#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
        serve(&missing_cfg, Cursor::new(ping), BrokenPipeWriter).unwrap();

        // UTF-8 BOM config files load identically to CLI `read_text`.
        let (_dir, bom_cfg) = initialized_vault();
        let raw_cfg = std::fs::read(&bom_cfg).unwrap();
        let mut with_bom = b"\xEF\xBB\xBF".to_vec();
        with_bom.extend_from_slice(&raw_cfg);
        std::fs::write(&bom_cfg, with_bom).unwrap();
        let bom_resp = handle_line(
            &bom_cfg,
            &json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"vault_brief"}})
                .to_string(),
        )
        .unwrap();
        assert_eq!(bom_resp["result"]["isError"], false);

        // Rejects fractional float request IDs, zero keep_revisions, and broken starter configs.
        let float_id = handle_line(
            &missing_cfg,
            &json!({"jsonrpc":"2.0","id":1.5,"method":"ping"}).to_string(),
        )
        .unwrap();
        assert_eq!(float_id["error"]["code"], ERR_INVALID_REQUEST);

        let zero_keep = handle_line(
            &bom_cfg,
            &json!({
                "jsonrpc":"2.0",
                "id":8,
                "method":"tools/call",
                "params":{"name":"vault_retention_preview","arguments":{"keep_revisions":0}}
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(zero_keep["error"]["code"], ERR_INVALID_PARAMS);

        let bad_cfg = bom_cfg.with_file_name("broken.toml");
        std::fs::write(&bad_cfg, "not valid toml = [").unwrap();
        let bad_starter = handle_line(
            &bad_cfg,
            &json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"starter_list"}})
                .to_string(),
        )
        .unwrap();
        assert_eq!(bad_starter["result"]["isError"], true);

        let transient = tool_err(
            json!(10),
            &Error::with_retry_after("source_rate_limited", "rate limited", Some(12)),
        );
        assert_eq!(
            transient["result"]["structuredContent"]["error"]["retry"],
            "transient"
        );
        let redacted = tool_err(
            json!(11),
            &Error::new(
                "input_read_failed",
                "/secret/host/path/.modelprepper-volume.json: Permission denied",
            ),
        );
        let msg = redacted["result"]["structuredContent"]["error"]["message"]
            .as_str()
            .unwrap();
        assert!(!msg.contains("/secret/host/path"));
        assert!(msg.contains("Permission denied"));
        let generic_io = tool_err(
            json!(12),
            &Error::new("vault_io_failed", "generic failure without colon"),
        );
        assert_eq!(
            generic_io["result"]["structuredContent"]["error"]["message"],
            "local file operation failed"
        );
        assert_eq!(
            transient["result"]["structuredContent"]["error"]["retry_after_seconds"],
            12
        );
        let owner = tool_err(
            json!(11),
            &Error::new("grant_not_recorded", "approve first"),
        );
        assert_eq!(
            owner["result"]["structuredContent"]["error"]["retry"],
            "needs_owner"
        );
    }

    #[test]
    fn print_harness_config_covers_supported_harnesses_and_rejects_unknown() {
        for (raw, expected) in [
            ("claude", "claude"),
            ("claude-code", "claude"),
            ("codex", "codex"),
            ("gemini", "gemini"),
            ("vscode", "vscode"),
            ("generic", "generic"),
        ] {
            let out =
                print_harness_config(raw, Some(Path::new("/tmp/my vault/config.toml"))).unwrap();
            assert_eq!(out["harness"], expected);
            assert_eq!(out["read_only"], true);
            assert_eq!(out["files_modified"], false);
            assert!(out["command"].as_str().unwrap().contains("my vault"));
        }
        let no_cfg = print_harness_config("claude", None).unwrap();
        assert_eq!(
            no_cfg["config"]["mcpServers"]["modelprepper"]["args"],
            json!(["mcp"])
        );
        assert_eq!(
            print_harness_config("unknown-harness", None)
                .unwrap_err()
                .code,
            "invalid_usage"
        );
        let metachars =
            print_harness_config("claude", Some(Path::new("/tmp/$HOME/my;vault/config.toml")))
                .unwrap();
        assert!(
            metachars["command"]
                .as_str()
                .unwrap()
                .contains("'/tmp/$HOME/my;vault/config.toml'")
        );
        assert_eq!(
            print_harness_config("claude", Some(Path::new("/tmp/bad\nconfig.toml")))
                .unwrap_err()
                .code,
            "unsafe_path"
        );
    }
}
