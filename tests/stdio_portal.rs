#[allow(dead_code)]
#[path = "../src/test_support.rs"]
mod test_support;

use std::{collections::HashMap, process::Stdio, time::Duration};

use serde_json::{json, Value};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{ChildStdin, Command},
    sync::mpsc,
    time::timeout,
};
use zbus::{fdo, message::Header, OwnedObjectPath, OwnedVariant};

const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const DEADLINE: Duration = Duration::from_secs(5);

struct PendingPicker(mpsc::UnboundedSender<String>);

#[zbus::interface(name = "org.freedesktop.portal.Screenshot")]
impl PendingPicker {
    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        2
    }

    fn pick_color(
        &self,
        _parent: &str,
        options: HashMap<String, OwnedVariant>,
        #[zbus(header)] header: Header<'_>,
    ) -> OwnedObjectPath {
        let sender = header.sender().unwrap().to_string();
        let component = sender.trim_start_matches(':').replace('.', "_");
        let token = <&str>::try_from(&options["handle_token"]).unwrap();
        self.0.send(sender).unwrap();
        format!("{PORTAL_PATH}/request/{component}/{token}")
            .try_into()
            .unwrap()
    }
}

async fn send(stdin: &mut ChildStdin, message: Value) {
    stdin
        .write_all(format!("{message}\n").as_bytes())
        .await
        .unwrap();
}

#[tokio::test]
async fn sdk_keeps_stdio_responsive_and_releases_pending_portal_requests() {
    let bus = test_support::SessionBus::start().await;
    let (started, mut calls) = mpsc::unbounded_channel();
    let portal = bus
        .builder()
        .name("org.freedesktop.portal.Desktop")
        .serve_at(PORTAL_PATH, PendingPicker(started))
        .build()
        .await
        .unwrap();
    let dbus = fdo::DBusProxy::new(&portal).await.unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_gnome-mcp-server"))
        .env("DBUS_SESSION_BUS_ADDRESS", bus.address())
        .env("XDG_CONFIG_HOME", "/nonexistent-mcp-fixture-config")
        .env("XDG_CONFIG_DIRS", "/nonexistent-mcp-fixture-config")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take();
    let mut replies = BufReader::new(child.stdout.take().unwrap()).lines();

    let metadata = json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": {}
    });

    for request_id in [2, 4] {
        send(
            stdin.as_mut().unwrap(),
            json!({
                "jsonrpc": "2.0", "id": request_id, "method": "tools/call",
                "params": {"name": "pick_color", "_meta": metadata}
            }),
        )
        .await;
        let caller = timeout(DEADLINE, calls.recv()).await.unwrap().unwrap();
        assert!(dbus
            .name_has_owner(caller.as_str().try_into().unwrap())
            .await
            .unwrap());
        if request_id == 2 {
            send(
                stdin.as_mut().unwrap(),
                json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list", "params": {"_meta": metadata}}),
            )
            .await;
            let listing: Value = serde_json::from_str(
                &timeout(DEADLINE, replies.next_line())
                    .await
                    .unwrap()
                    .unwrap()
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(listing["id"], 3);
            assert!(listing["result"]["tools"].is_array(), "{listing}");
            send(
                stdin.as_mut().unwrap(),
                json!({
                    "jsonrpc": "2.0", "method": "notifications/cancelled",
                    "params": {"requestId": request_id, "_meta": metadata}
                }),
            )
            .await;
        } else {
            drop(stdin.take());
        }
        timeout(DEADLINE, async {
            while dbus
                .name_has_owner(caller.as_str().try_into().unwrap())
                .await
                .unwrap()
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("Portal caller for request {request_id} stayed connected"));
    }
    assert!(timeout(DEADLINE, child.wait())
        .await
        .unwrap()
        .unwrap()
        .success());
}
