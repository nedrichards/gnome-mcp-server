use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

use serde_json::{json, Value};

#[test]
fn startup_logs_never_enter_stdio_protocol() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_gnome-mcp-server"))
        .env(
            "DBUS_SESSION_BUS_ADDRESS",
            "unix:path=/nonexistent-mcp-fixture-bus",
        )
        .env("XDG_CONFIG_HOME", "/nonexistent-mcp-fixture-config")
        .env("XDG_CONFIG_DIRS", "/nonexistent-mcp-fixture-config")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let request = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/list",
        "params": {
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                "io.modelcontextprotocol/clientCapabilities": {}
            }
        }
    });
    writeln!(input, "{request}").unwrap();
    let mut line = String::new();
    output.read_line(&mut line).unwrap();
    let response: Value = serde_json::from_str(&line).expect("non-protocol stdout");
    assert_eq!(response["jsonrpc"], "2.0");
    assert_eq!(response["id"], 1);
    assert!(response["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .any(|tool| tool["name"] == "get_monitors"));
    drop(input);
    line.clear();
    assert_eq!(output.read_line(&mut line).unwrap(), 0);
    let status = child.wait_with_output().unwrap();
    assert!(status.status.success());
    assert!(String::from_utf8(status.stderr)
        .unwrap()
        .contains("Starting GNOME MCP server (stdio)"));
}
