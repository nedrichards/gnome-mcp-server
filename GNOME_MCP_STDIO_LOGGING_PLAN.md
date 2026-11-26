# Plan: Keep MCP stdio Clean During Startup

## Problem

`gnome-mcp-server` uses stdio as its MCP transport. MCP clients expect stdout to contain only JSON-RPC messages. At startup, the server initializes `tracing_subscriber::fmt()` with the default writer, then attempts to register itself with `xdg-desktop-portal`:

```rust
ashpd::register_host_app("com.belmoussaoui.gnome-mcp-server".try_into().unwrap()).await
```

When host app registration fails, this warning is emitted:

```text
WARN gnome_mcp_server: Failed to register host app: ...
```

Because tracing currently writes to stdout, that warning can appear before the MCP `initialize` response. Strict MCP clients, including OpenAI Codex, treat the first stdout line as protocol data and close the connection when it is not JSON.

Gemini CLI appears to tolerate this extra stdout line, which is why the bug was hidden there.

## Goals

- Ensure stdout is reserved exclusively for MCP JSON-RPC messages.
- Send all logs, warnings, diagnostics, and startup errors to stderr.
- Keep portal registration best-effort; failure should not prevent the MCP server from starting.
- Add a regression check that fails if startup warnings appear on stdout before `initialize`.

## Relevant Code

- `src/main.rs`
  - Initializes tracing.
  - Calls `ashpd::register_host_app`.
  - Logs the failed registration warning.
- `src/mcp/server.rs`
  - Reads JSON-RPC requests from stdin.
  - Writes JSON-RPC responses to stdout.

## Proposed Fix

### 1. Configure tracing to write to stderr

In `src/main.rs`, update tracing setup to use stderr explicitly:

```rust
tracing_subscriber::fmt()
    .with_ansi(false)
    .with_max_level(tracing::Level::INFO)
    .with_writer(std::io::stderr)
    .init();
```

This preserves existing logging while keeping stdout clean for MCP.

### 2. Keep portal registration non-fatal

Leave the current best-effort behavior in place:

```rust
if let Err(err) = ashpd::register_host_app(...).await {
    tracing::warn!("Failed to register host app: {}", err);
}
```

After step 1, this warning will go to stderr and no longer corrupt the stdio transport.

### 3. Add a startup/initialize regression test

Add an integration test or small script that:

1. Starts `gnome-mcp-server`.
2. Sends an MCP `tools/list` request with `2026-07-28` metadata on stdin.
3. Captures stdout and stderr separately.
4. Asserts the first stdout line parses as JSON and has `jsonrpc: "2.0"`.
5. Allows warnings on stderr.

The test does not need working portal registration. In fact, it should pass even when registration fails, because that is the failure mode we are protecting.

Run the regression with `cargo test --locked --test stdio`.

### 4. Document stdio transport rule

Add a short note to `README.md` under usage or development:

> Because this server uses MCP over stdio, stdout is reserved for JSON-RPC protocol messages. Logs and diagnostics must go to stderr.

## Acceptance Criteria

- Running the server with an `initialize` request produces JSON as the first stdout line.
- Portal registration failures are visible on stderr only.
- `tools/list` and `resources/list` still work after initialization.
- Codex can start the MCP server without a local stdout-filtering wrapper.
- Existing Gemini CLI behavior remains unchanged.

## Optional Follow-Up

The portal error `App info not found for 'com.belmoussaoui.gnome-mcp-server'` can also be improved by shipping/installing a `.desktop` file matching the app ID. That is useful for portal permissions, but it should be separate from the stdio fix. Even with perfect desktop metadata, logs must never be written to stdout for a stdio MCP server.
