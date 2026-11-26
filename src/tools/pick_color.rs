use std::sync::Arc;

use anyhow::{anyhow, Context, Result};
use ashpd::desktop::{Color, ResponseError};
use rmcp::model::{JsonObject, ToolAnnotations};
use schemars::JsonSchema;
use serde::Serialize;
use serde_json::{json, Value};

use crate::mcp::{output_schema, read_only_annotations, ToolParams, ToolProvider};

#[derive(Default)]
pub struct PickColor;

pub struct PickColorParams;

impl ToolParams for PickColorParams {
    fn input_schema() -> Value {
        json!({"type": "object", "properties": {}, "additionalProperties": false})
    }

    fn extract_params(arguments: &Value) -> Result<Self> {
        anyhow::ensure!(
            arguments
                .as_object()
                .is_some_and(|fields| fields.is_empty()),
            "Color picking takes no arguments"
        );
        Ok(Self)
    }
}

impl ToolProvider for PickColor {
    type Params = PickColorParams;

    const NAME: &'static str = "pick_color";
    const DESCRIPTION: &'static str =
        "Ask the user to pick a screen pixel and return its sRGB color and hex code.";

    fn output_schema() -> Option<Arc<JsonObject>> {
        Some(output_schema::<ColorResult>())
    }

    fn annotations() -> Option<ToolAnnotations> {
        Some(read_only_annotations(false))
    }

    async fn execute_with_params(&self, _params: Self::Params) -> Result<Value> {
        Self::execute_with_result(async || {
            let connection = zbus::Connection::session()
                .await
                .context("Could not connect to the color picker portal")?;
            pick_on_connection(connection).await
        })
        .await
    }
}

async fn pick_on_connection(connection: zbus::Connection) -> Result<Value> {
    // The portal closes the request when its D-Bus caller disconnects.
    // Own this connection so dropping the future also dismisses the picker.
    let color = Color::pick()
        .connection(Some(connection))
        .send()
        .await
        .and_then(|request| request.response())
        .map_err(|error| match error {
            ashpd::Error::Response(ResponseError::Cancelled)
            | ashpd::Error::Portal(ashpd::PortalError::Cancelled(_)) => {
                anyhow!("Color picking was cancelled")
            }
            other => anyhow!("Color picker portal failed: {other}"),
        })?;

    describe_color([color.red(), color.green(), color.blue()])
}

#[derive(JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
struct ColorResult {
    #[schemars(regex(pattern = "^#[0-9A-F]{6}$"))]
    hex: String,
    rgb: [u8; 3],
    rgb_normalized: [f64; 3],
}

fn describe_color(rgb: [f64; 3]) -> Result<Value> {
    anyhow::ensure!(
        rgb.iter().all(|value| (0.0..=1.0).contains(value)),
        "The color picker returned an invalid sRGB value"
    );
    let [red, green, blue] = rgb.map(|channel| (channel * 255.0).round() as u8);
    Ok(json!(ColorResult {
        rgb: [red, green, blue],
        rgb_normalized: rgb,
        hex: format!("#{red:02X}{green:02X}{blue:02X}"),
    }))
}

#[cfg(test)]
mod tests {
    use std::{collections::HashMap, time::Duration};

    use crate::test_support::SessionBus;
    use tokio::{sync::Notify, time::timeout};
    use zbus::{fdo, message::Header, Connection, OwnedObjectPath, OwnedVariant};

    use super::*;

    const SERVICE: &str = "org.freedesktop.portal.Desktop";
    const PATH: &str = "/org/freedesktop/portal/desktop";
    const DEADLINE: Duration = Duration::from_secs(5);

    #[test]
    fn rounds_normalized_srgb_to_hex_and_rejects_invalid_channels() {
        assert_eq!(
            describe_color([0.0, 0.5, 1.0]).unwrap(),
            json!({"rgb": [0, 128, 255], "rgb_normalized": [0.0, 0.5, 1.0], "hex": "#0080FF"})
        );
        for value in [-0.01, 1.01, f64::NAN, f64::INFINITY] {
            assert!(describe_color([value, 0.5, 0.25]).is_err());
        }
    }

    struct Portal {
        response: Option<u32>,
        started: std::sync::Arc<Notify>,
    }

    #[zbus::interface(name = "org.freedesktop.portal.Screenshot")]
    impl Portal {
        #[zbus(property, name = "version")]
        fn version(&self) -> u32 {
            2
        }

        async fn pick_color(
            &self,
            _parent_window: &str,
            options: HashMap<String, OwnedVariant>,
            #[zbus(header)] header: Header<'_>,
            #[zbus(connection)] connection: &Connection,
        ) -> OwnedObjectPath {
            let sender = header.sender().unwrap();
            let suffix = sender.as_str().trim_start_matches(':').replace('.', "_");
            let token = <&str>::try_from(&options["handle_token"]).unwrap();
            let request =
                OwnedObjectPath::try_from(format!("{PATH}/request/{suffix}/{token}")).unwrap();
            if let Some(code) = self.response {
                let mut results = HashMap::new();
                if code == 0 {
                    let color = zbus::wire::Variant::from((0.0f64, 0.5f64, 1.0f64));
                    results.insert("color", OwnedVariant::try_from(color).unwrap());
                }
                connection
                    .emit_signal(
                        Some(sender.as_str()),
                        request.as_str(),
                        "org.freedesktop.portal.Request",
                        "Response",
                        &(code, results),
                    )
                    .await
                    .unwrap();
            }
            self.started.notify_one();
            request
        }
    }

    async fn portal(
        bus: &SessionBus,
        response: Option<u32>,
    ) -> (Connection, std::sync::Arc<Notify>) {
        let started = std::sync::Arc::new(Notify::new());
        let connection = bus
            .builder()
            .name(SERVICE)
            .serve_at(
                PATH,
                Portal {
                    response,
                    started: started.clone(),
                },
            )
            .build()
            .await
            .unwrap();
        (connection, started)
    }

    #[tokio::test]
    async fn handles_portal_success_dismissal_and_unavailability() {
        let bus = SessionBus::start().await;
        let error = timeout(DEADLINE, pick_on_connection(bus.client().await))
            .await
            .unwrap()
            .unwrap_err();
        assert!(error.to_string().starts_with("Color picker portal failed:"));

        let (service, _) = portal(&bus, Some(0)).await;
        let result = timeout(DEADLINE, pick_on_connection(bus.client().await))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(result["hex"], "#0080FF");
        service.close().await.unwrap();

        let (_portal, _) = portal(&bus, Some(1)).await;
        let error = timeout(DEADLINE, pick_on_connection(bus.client().await))
            .await
            .unwrap()
            .unwrap_err();
        assert_eq!(error.to_string(), "Color picking was cancelled");
    }

    #[tokio::test]
    async fn dropping_a_pending_pick_disconnects_its_portal_caller() {
        let bus = SessionBus::start().await;
        let (portal, started) = portal(&bus, None).await;
        let client = bus.client().await;
        let caller = client.unique_name().unwrap().clone();
        let request = tokio::spawn(pick_on_connection(client));
        timeout(DEADLINE, started.notified()).await.unwrap();

        let dbus = fdo::DBusProxy::new(&portal).await.unwrap();
        assert!(dbus
            .name_has_owner(caller.as_str().try_into().unwrap())
            .await
            .unwrap());
        request.abort();
        assert!(request.await.unwrap_err().is_cancelled());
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
        .expect("The colour picker connection stayed open after cancellation");
    }
}
