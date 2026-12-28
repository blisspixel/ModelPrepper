//! Exercise modern and legacy MCP messages through one compiled stdio server.
use serde_json::{Value, json};
use std::io::Write;
use std::process::{Command, Stdio};

const VERSION: &str = "io.modelcontextprotocol/protocolVersion";
const CAPABILITIES: &str = "io.modelcontextprotocol/clientCapabilities";
const CLIENT: &str = "io.modelcontextprotocol/clientInfo";
const REVISION: &str = "2026-07-28";

fn metadata() -> Value {
    json!({(VERSION): REVISION, (CAPABILITIES): {}})
}

fn exchange(requests: &[Value]) -> Vec<Value> {
    let dir = tempfile::tempdir().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_modelprepper"))
        .current_dir(dir.path())
        .args(["mcp", "--config", "absent.toml"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut input = child.stdin.take().unwrap();
        for request in requests {
            writeln!(input, "{request}").unwrap();
        }
    }
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    let replies: Vec<Value> = std::str::from_utf8(&output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let ids: Vec<_> = requests.iter().filter_map(|q| q.get("id")).collect();
    assert_eq!(replies.len(), ids.len());
    for (reply, id) in replies.iter().zip(ids) {
        assert_eq!(reply["jsonrpc"], "2.0");
        assert_eq!(&reply["id"], id);
        assert_ne!(reply.get("result").is_some(), reply.get("error").is_some());
    }
    replies
}

fn complete(reply: &Value) -> &Value {
    let result = &reply["result"];
    assert_eq!(result["resultType"], "complete", "{reply}");
    let info = &result["_meta"]["io.modelcontextprotocol/serverInfo"];
    assert_eq!(info["name"], "modelprepper");
    assert_eq!(info["version"], env!("CARGO_PKG_VERSION"));
    result
}

#[test]
fn modern_discovery_and_inline_tools_coexist_with_legacy_calls() {
    let mut identified = metadata();
    identified[CLIENT] = json!({"name":"local-test","version":"1"});
    let replies = exchange(&[
        json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{"_meta":metadata()}}),
        json!({"jsonrpc":"2.0","id":"discover","method":"server/discover","params":{"_meta":identified}}),
        json!({"jsonrpc":"2.0","id":3,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"tool_guide","arguments":{"topic":"recover"},"_meta":metadata()}}),
        json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"tool_guide","arguments":{"topic":"recover"},"_meta":{"progressToken":"legacy"}}}),
        json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"_meta":metadata(),"name":"decide"}}),
    ]);
    let tools = complete(&replies[0])["tools"].as_array().unwrap();
    assert!(tools.iter().any(|t| t["name"] == "vault_replica_budget"));
    assert!(
        tools
            .iter()
            .all(|t| t["annotations"]["readOnlyHint"] == true)
    );
    let discovery = complete(&replies[1]);
    assert_eq!(discovery["supportedVersions"], json!([REVISION]));
    assert!(discovery["capabilities"]["tools"].is_object());
    assert!(
        discovery["instructions"]
            .as_str()
            .unwrap()
            .to_ascii_lowercase()
            .contains("read-only")
    );
    let legacy = &replies[2]["result"];
    assert_eq!(legacy["protocolVersion"], "2025-06-18");
    assert_eq!(legacy["instructions"], discovery["instructions"]);
    assert_eq!(
        legacy["serverInfo"],
        discovery["_meta"]["io.modelcontextprotocol/serverInfo"]
    );
    let modern = complete(&replies[3]);
    assert_eq!(modern["isError"], false);
    assert!(modern["structuredContent"].is_object());
    assert_eq!(
        modern["structuredContent"],
        replies[4]["result"]["structuredContent"]
    );
    for index in [2, 4] {
        let result = &replies[index]["result"];
        assert!(result.get("resultType").is_none());
        assert!(result.get("_meta").is_none());
    }
    assert_eq!(replies[5]["error"]["code"], -32602);
}

#[test]
fn malformed_metadata_does_not_fall_back_to_legacy_or_inherit_fields() {
    let mut requests = vec![json!({"jsonrpc":"2.0","id":0,"method":"server/discover"})];
    for meta in [
        json!(null),
        json!([]),
        json!({}),
        json!({(VERSION):123,(CAPABILITIES):{}}),
        json!({(VERSION):REVISION}),
        json!({(CAPABILITIES):{}}),
        json!({(VERSION):REVISION,(CAPABILITIES):[]}),
        json!({(VERSION):REVISION,(CAPABILITIES):{},(CLIENT):{"name":"test"}}),
        json!({(VERSION):REVISION,(CAPABILITIES):{},(CLIENT):{"name":"test","version":2}}),
    ] {
        requests.push(json!({"jsonrpc":"2.0","id":requests.len(),"method":"server/discover","params":{"_meta":meta}}));
    }
    requests.push(json!({"jsonrpc":"2.0","id":"partial","method":"tools/list","params":{"_meta":{(VERSION):REVISION}}}));
    requests.push(json!({"jsonrpc":"2.0","id":"invalid","method":"tools/call","params":{"name":"vault_status","_meta":[]}}));
    for reply in exchange(&requests) {
        assert_eq!(reply["error"]["code"], -32602, "{reply}");
    }
}

#[test]
fn rejected_version_can_be_retried_on_the_same_stream() {
    let mut unsupported = metadata();
    unsupported[VERSION] = json!("2099-01-01");
    let replies = exchange(&[
        json!({"jsonrpc":"2.0","id":1,"method":"server/discover","params":{"_meta":unsupported}}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"_meta":unsupported,"name":"vault_brief"}}),
        json!({"jsonrpc":"2.0","id":3,"method":"server/discover","params":{"_meta":metadata()}}),
    ]);
    for reply in &replies[..2] {
        let error = &reply["error"];
        assert_eq!(error["code"], -32022);
        assert_eq!(error["data"]["supported"], json!([REVISION]));
        assert_eq!(error["data"]["requested"], "2099-01-01");
    }
    assert_eq!(
        complete(&replies[2])["supportedVersions"],
        json!([REVISION])
    );
}
