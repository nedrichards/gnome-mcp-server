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

struct RemoteDesktop(mpsc::UnboundedSender<String>);
struct RemoteSession(mpsc::UnboundedSender<String>);

#[zbus::interface(name = "org.freedesktop.portal.Session")]
impl RemoteSession {
    fn close(&self) {
        self.0.send("closed".into()).unwrap();
    }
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

#[zbus::interface(name = "org.freedesktop.portal.RemoteDesktop")]
impl RemoteDesktop {
    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        2
    }

    #[zbus(property)]
    fn available_device_types(&self) -> u32 {
        3
    }

    async fn create_session(
        &self,
        options: Options,
        #[zbus(connection)] connection: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> OwnedObjectPath {
        let sender = header.sender().unwrap();
        let component = sender.as_str().trim_start_matches(':').replace('.', "_");
        let token = <&str>::try_from(&options["session_handle_token"]).unwrap();
        let session_path = format!("{PORTAL_PATH}/session/{component}/{token}");
        connection
            .object_server()
            .at(session_path.as_str(), RemoteSession(self.0.clone()))
            .await
            .unwrap();
        response(
            connection,
            sender.as_str(),
            <&str>::try_from(&options["handle_token"]).unwrap(),
            HashMap::from([(
                "session_handle".into(),
                OwnedVariant::try_from(zbus::wire::Variant::from(session_path.as_str())).unwrap(),
            )]),
        )
        .await
    }

    async fn select_devices(
        &self,
        _session: OwnedObjectPath,
        options: Options,
        #[zbus(connection)] connection: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> OwnedObjectPath {
        assert_eq!(u32::try_from(&options["types"]).unwrap(), 3);
        assert!(!options.contains_key("restore_token"));
        response(
            connection,
            header.sender().unwrap().as_str(),
            <&str>::try_from(&options["handle_token"]).unwrap(),
            HashMap::new(),
        )
        .await
    }

    async fn start(
        &self,
        _session: OwnedObjectPath,
        _parent: &str,
        options: Options,
        #[zbus(connection)] connection: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> OwnedObjectPath {
        response(
            connection,
            header.sender().unwrap().as_str(),
            <&str>::try_from(&options["handle_token"]).unwrap(),
            HashMap::from([("devices".into(), OwnedVariant::from(3u32))]),
        )
        .await
    }

    fn notify_pointer_button(
        &self,
        _session: OwnedObjectPath,
        _options: Options,
        button: i32,
        state: u32,
    ) {
        self.0.send(format!("button {button} {state}")).unwrap();
    }

    fn notify_pointer_motion(
        &self,
        _session: OwnedObjectPath,
        _options: Options,
        dx: f64,
        dy: f64,
    ) {
        self.0.send(format!("motion {dx} {dy}")).unwrap();
    }

    fn notify_keyboard_keysym(
        &self,
        _session: OwnedObjectPath,
        _options: Options,
        key: i32,
        state: u32,
    ) {
        self.0.send(format!("key {key:x} {state}")).unwrap();
    }
}

#[tokio::test]
async fn desktop_input_requires_consent_and_releases_the_session_at_eof() {
    let bus = test_support::SessionBus::start().await;
    let (events, mut received) = mpsc::unbounded_channel();
    let _portal = bus
        .builder()
        .name("org.freedesktop.portal.Desktop")
        .serve_at(PORTAL_PATH, RemoteDesktop(events))
        .build()
        .await
        .unwrap();
    let directory = tempfile::tempdir().unwrap();
    std::fs::write(
        directory.path().join("gnome-mcp-config.json"),
        r#"{"tools":{"desktop_input":{}}}"#,
    )
    .unwrap();
    let mut child = fixture_server(&bus, directory.path());
    let mut stdin = child.stdin.take().unwrap();
    let mut replies = BufReader::new(child.stdout.take().unwrap()).lines();

    for (id, arguments, error) in [
        (1, json!({"action": "mouse_move", "dx": 10, "dy": -8}), true),
        (
            2,
            json!({"action": "start", "pointer": true, "keyboard": true}),
            false,
        ),
        (
            3,
            json!({"action": "mouse_drag", "button": "left", "dx": 10, "dy": -8}),
            false,
        ),
        (
            4,
            json!({"action": "key_combo", "modifiers": ["ctrl"], "key": "a"}),
            false,
        ),
        (5, json!({"action": "type_text", "text": "λ"}), false),
        (6, json!({"action": "mouse_down", "button": "right"}), false),
    ] {
        tool_call(&mut stdin, id, "desktop_input", arguments).await;
        let reply: Value = serde_json::from_str(
            &timeout(DEADLINE, replies.next_line())
                .await
                .unwrap()
                .unwrap()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(reply["id"], id);
        assert_eq!(reply["result"]["isError"], error, "{reply}");
    }
    drop(stdin);
    assert!(timeout(DEADLINE, child.wait())
        .await
        .unwrap()
        .unwrap()
        .success());
    for expected in [
        "button 272 1",
        "motion 10 -8",
        "button 272 0",
        "key ffe3 1",
        "key 61 1",
        "key 61 0",
        "key ffe3 0",
        "key 10003bb 1",
        "key 10003bb 0",
        "button 273 1",
        "closed",
    ] {
        assert_eq!(received.try_recv().unwrap(), expected);
    }
    assert!(received.try_recv().is_err());
}
