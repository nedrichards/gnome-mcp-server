#[allow(dead_code)]
#[path = "../src/test_support.rs"]
mod test_support;

use std::{collections::HashMap, process::Stdio, time::Duration};

use serde_json::{json, Value};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, Command},
    sync::mpsc,
    time::timeout,
};
use zbus::{fdo, message::Header, Connection, OwnedObjectPath, OwnedVariant};

const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const DEADLINE: Duration = Duration::from_secs(5);

struct ScreenshotPortal {
    picker_started: mpsc::UnboundedSender<String>,
    screenshot_uri: Option<String>,
}

#[zbus::interface(name = "org.freedesktop.portal.Screenshot")]
impl ScreenshotPortal {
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
        self.picker_started.send(sender).unwrap();
        format!("{PORTAL_PATH}/request/{component}/{token}")
            .try_into()
            .unwrap()
    }

    async fn screenshot(
        &self,
        _parent: &str,
        options: Options,
        #[zbus(connection)] connection: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> OwnedObjectPath {
        let uri = self.screenshot_uri.as_deref().unwrap();
        response(
            connection,
            header.sender().unwrap().as_str(),
            <&str>::try_from(&options["handle_token"]).unwrap(),
            HashMap::from([(
                "uri".into(),
                OwnedVariant::try_from(zbus::wire::Variant::from(uri)).unwrap(),
            )]),
        )
        .await
    }
}

async fn send(stdin: &mut ChildStdin, message: Value) {
    stdin
        .write_all(format!("{message}\n").as_bytes())
        .await
        .unwrap();
}

async fn tool_call(stdin: &mut ChildStdin, id: u32, name: &str, arguments: Value) {
    send(
        stdin,
        json!({
            "jsonrpc": "2.0", "id": id, "method": "tools/call",
            "params": {
                "name": name, "arguments": arguments,
                "_meta": {
                    "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                    "io.modelcontextprotocol/clientCapabilities": {}
                }
            }
        }),
    )
    .await;
}

fn fixture_server(bus: &test_support::SessionBus, directory: &std::path::Path) -> Child {
    Command::new(env!("CARGO_BIN_EXE_gnome-mcp-server"))
        .current_dir(directory)
        .env("DBUS_SESSION_BUS_ADDRESS", bus.address())
        .env("XDG_CONFIG_HOME", directory)
        .env("XDG_CONFIG_DIRS", directory)
        .env("XDG_CACHE_HOME", directory)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap()
}

#[tokio::test]
async fn sdk_keeps_stdio_responsive_and_releases_pending_portal_requests() {
    let bus = test_support::SessionBus::start().await;
    let (started, mut calls) = mpsc::unbounded_channel();
    let portal = bus
        .builder()
        .name("org.freedesktop.portal.Desktop")
        .serve_at(
            PORTAL_PATH,
            ScreenshotPortal {
                picker_started: started,
                screenshot_uri: None,
            },
        )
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

#[tokio::test]
async fn screenshot_cleanup_removes_the_server_copy_and_preserves_the_portal_file() {
    let bus = test_support::SessionBus::start().await;
    let directory = tempfile::tempdir().unwrap();
    let original = directory.path().join("original.png");
    std::fs::write(&original, b"fixture image").unwrap();
    let _portal = bus
        .builder()
        .name("org.freedesktop.portal.Desktop")
        .serve_at(
            PORTAL_PATH,
            ScreenshotPortal {
                picker_started: mpsc::unbounded_channel().0,
                screenshot_uri: Some(format!("file://{}", original.display())),
            },
        )
        .build()
        .await
        .unwrap();
    let mut child = fixture_server(&bus, directory.path());
    let mut stdin = child.stdin.take().unwrap();
    let mut replies = BufReader::new(child.stdout.take().unwrap()).lines();

    tool_call(&mut stdin, 1, "take_screenshot", json!({})).await;
    let reply: Value = serde_json::from_str(
        &timeout(DEADLINE, replies.next_line())
            .await
            .unwrap()
            .unwrap()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    let path = reply["result"]["structuredContent"]["result"]
        .as_str()
        .unwrap()
        .strip_prefix("Screenshot taken. File saved to: file://")
        .unwrap();
    let path = std::path::Path::new(path);
    assert!(path.starts_with(directory.path().join("gnome-mcp-screenshots")));
    assert_eq!(std::fs::read(path).unwrap(), b"fixture image");
    tool_call(&mut stdin, 2, "cleanup_screenshots", json!({})).await;
    let reply: Value = serde_json::from_str(
        &timeout(DEADLINE, replies.next_line())
            .await
            .unwrap()
            .unwrap()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        reply["result"]["structuredContent"]["result"],
        json!({"deleted": 1, "failed": 0}),
        "{reply}"
    );
    assert!(!path.exists());
    assert_eq!(std::fs::read(original).unwrap(), b"fixture image");
    drop(stdin);
    assert!(timeout(DEADLINE, child.wait())
        .await
        .unwrap()
        .unwrap()
        .success());
}

type Options = HashMap<String, OwnedVariant>;

struct Notifications(mpsc::UnboundedSender<String>);

#[zbus::interface(name = "org.freedesktop.portal.Notification")]
impl Notifications {
    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        2
    }

    fn add_notification(&self, id: &str, options: Options) {
        assert!(id.starts_with("gnome-mcp-"));
        self.0
            .send(<&str>::try_from(&options["title"]).unwrap().to_owned())
            .unwrap();
    }
}

#[tokio::test]
async fn delayed_notifications_allow_other_calls_and_stop_at_eof() {
    let bus = test_support::SessionBus::start().await;
    let (sent, mut notifications) = mpsc::unbounded_channel();
    let _portal = bus
        .builder()
        .name("org.freedesktop.portal.Desktop")
        .serve_at(PORTAL_PATH, Notifications(sent))
        .build()
        .await
        .unwrap();
    let directory = tempfile::tempdir().unwrap();
    let mut child = fixture_server(&bus, directory.path());
    let mut stdin = child.stdin.take().unwrap();
    let mut replies = BufReader::new(child.stdout.take().unwrap()).lines();
    let start = tokio::time::Instant::now();

    tool_call(
        &mut stdin,
        1,
        "send_notification",
        json!({"summary": "Delayed", "body": "", "delay_seconds": 1}),
    )
    .await;
    tool_call(&mut stdin, 2, "ping", json!({})).await;
    let reply: Value = serde_json::from_str(
        &timeout(DEADLINE, replies.next_line())
            .await
            .unwrap()
            .unwrap()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(reply["id"], 2, "{reply}");
    assert!(reply["result"]["structuredContent"]["result"]["version"].is_string());
    assert_eq!(
        timeout(DEADLINE, notifications.recv())
            .await
            .unwrap()
            .unwrap(),
        "Delayed"
    );
    assert!(start.elapsed() >= Duration::from_secs(1));
    let reply: Value = serde_json::from_str(
        &timeout(DEADLINE, replies.next_line())
            .await
            .unwrap()
            .unwrap()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(reply["id"], 1, "{reply}");
    assert_eq!(reply["result"]["isError"], false);

    tool_call(
        &mut stdin,
        3,
        "send_notification",
        json!({"summary": "Discard", "body": "", "delay_seconds": 30}),
    )
    .await;
    tool_call(&mut stdin, 4, "ping", json!({})).await;
    let reply: Value = serde_json::from_str(
        &timeout(DEADLINE, replies.next_line())
            .await
            .unwrap()
            .unwrap()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(reply["id"], 4);
    drop(stdin);
    assert!(timeout(DEADLINE, child.wait())
        .await
        .unwrap()
        .unwrap()
        .success());
    assert!(notifications.try_recv().is_err());
}

async fn response(
    connection: &Connection,
    sender: &str,
    token: &str,
    results: Options,
) -> OwnedObjectPath {
    let component = sender.trim_start_matches(':').replace('.', "_");
    let request =
        OwnedObjectPath::try_from(format!("{PORTAL_PATH}/request/{component}/{token}")).unwrap();
    connection
        .emit_signal(
            Some(sender),
            request.as_str(),
            "org.freedesktop.portal.Request",
            "Response",
            &(0u32, results),
        )
        .await
        .unwrap();
    request
}
