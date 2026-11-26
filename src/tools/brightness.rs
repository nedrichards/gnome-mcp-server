use std::{collections::HashMap, sync::Arc, time::Duration};

use anyhow::{ensure, Context, Result};
use rmcp::model::{JsonObject, ToolAnnotations};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use zbus::{Connection, OwnedVariant};

use crate::mcp::{local_setting_annotations, output_schema, ToolParams, ToolProvider};

use super::monitors::{DISPLAY_CONFIG, DISPLAY_PATH};

type BacklightState = (u32, Vec<HashMap<String, OwnedVariant>>);

#[derive(Default)]
pub struct SetBrightness;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetBrightnessParams {
    connector: String,
    percent: u8,
}

impl ToolParams for SetBrightnessParams {
    fn input_schema() -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["connector", "percent"],
            "properties": {
                "connector": {"type": "string", "minLength": 1, "description": "Connector name from get_monitors"},
                "percent": {"type": "integer", "minimum": 0, "maximum": 100}
            }
        })
    }

    fn extract_params(arguments: &Value) -> Result<Self> {
        let params: Self = serde_json::from_value(arguments.clone())?;
        ensure!(
            !params.connector.trim().is_empty(),
            "Specify a display connector"
        );
        ensure!(
            params.percent <= 100,
            "Brightness must be between 0 and 100"
        );
        Ok(params)
    }
}

impl ToolProvider for SetBrightness {
    type Params = SetBrightnessParams;

    const NAME: &'static str = "set_brightness";
    const DESCRIPTION: &'static str = "Set the backlight of one active display with Mutter brightness support. Use a connector from get_monitors.";

    fn output_schema() -> Option<Arc<JsonObject>> {
        Some(output_schema::<BrightnessResult>())
    }

    fn annotations() -> Option<ToolAnnotations> {
        Some(local_setting_annotations())
    }

    async fn execute_with_params(&self, params: Self::Params) -> Result<Value> {
        Self::execute_with_result(async || {
            tokio::time::timeout(Duration::from_secs(5), async {
                let connection = Connection::session()
                    .await
                    .context("Connect to the session D-Bus")?;
                set_brightness(&connection, &params).await
            })
            .await
            .context("Timed out checking or setting the display brightness")?
        })
        .await
    }
}

struct Backlight {
    serial: u32,
    min: i32,
    max: i32,
    value: i32,
}

impl Backlight {
    fn range(&self) -> i64 {
        i64::from(self.max) - i64::from(self.min)
    }

    fn percent(&self) -> i64 {
        ((i64::from(self.value) - i64::from(self.min)) * 100 + self.range() / 2) / self.range()
    }
}

async fn read_backlight(connection: &Connection, connector: &str) -> Result<Backlight> {
    let reply = connection
        .call_method(
            Some(DISPLAY_CONFIG),
            DISPLAY_PATH,
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &(DISPLAY_CONFIG, "Backlight"),
        )
        .await
        .map_err(|error| {
            anyhow::anyhow!("Could not read Mutter display backlight support: {error}")
        })?;
    let state: OwnedVariant = reply.body().deserialize()?;
    let (serial, outputs) = BacklightState::try_from(state)?;
    let properties = outputs
        .iter()
        .find(|output| {
            output
                .get("connector")
                .and_then(|v| <&str>::try_from(v).ok())
                == Some(connector)
        })
        .with_context(|| format!("Display connector {connector} has no backlight support"))?;
    ensure!(
        properties
            .get("active")
            .and_then(|v| bool::try_from(v).ok())
            == Some(true),
        "Display connector {connector} is inactive or has no backlight support"
    );
    let level = |name| {
        properties
            .get(name)
            .and_then(|v| i32::try_from(v).ok())
            .with_context(|| {
                format!("Display connector {connector} has no usable backlight {name}")
            })
    };
    let backlight = Backlight {
        serial,
        min: level("min")?,
        max: level("max")?,
        value: level("value")?,
    };
    ensure!(
        backlight.min < backlight.max && (backlight.min..=backlight.max).contains(&backlight.value),
        "Mutter returned an invalid backlight range for {connector}"
    );
    Ok(backlight)
}

#[derive(JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
struct BrightnessResult<'a> {
    connector: &'a str,
    #[schemars(range(min = 0, max = 100))]
    requested_percent: u8,
    #[schemars(range(min = 0, max = 100))]
    previous_percent: i64,
    #[schemars(range(min = 0, max = 100))]
    percent: i64,
}

async fn set_brightness(connection: &Connection, params: &SetBrightnessParams) -> Result<Value> {
    let connector = params.connector.as_str();
    let previous = read_backlight(connection, connector).await?;
    let value = i32::try_from(
        i64::from(previous.min) + (previous.range() * i64::from(params.percent) + 50) / 100,
    )?;
    let current = if previous.value == value {
        previous.percent()
    } else {
        connection
            .call_method(
                Some(DISPLAY_CONFIG),
                DISPLAY_PATH,
                Some(DISPLAY_CONFIG),
                "SetBacklight",
                &(previous.serial, connector, value),
            )
            .await
            .map_err(|error| anyhow::anyhow!("Could not set the display backlight: {error}"))?;
        read_backlight(connection, connector)
            .await
            .context("Verify the display backlight")?
            .percent()
    };
    Ok(json!(BrightnessResult {
        connector,
        requested_percent: params.percent,
        previous_percent: previous.percent(),
        percent: current,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture {
        value: i32,
        deny: bool,
    }

    #[zbus::interface(name = "org.gnome.Mutter.DisplayConfig")]
    impl Fixture {
        #[zbus(property)]
        fn backlight(&self) -> BacklightState {
            (
                17,
                vec![
                    HashMap::from([
                        ("connector".into(), zbus::wire::Str::from("eDP-1").into()),
                        ("active".into(), true.into()),
                        ("min".into(), 100i32.into()),
                        ("max".into(), 900i32.into()),
                        ("value".into(), self.value.into()),
                    ]),
                    HashMap::from([("connector".into(), zbus::wire::Str::from("HDMI-1").into())]),
                ],
            )
        }

        fn set_backlight(
            &mut self,
            serial: u32,
            connector: &str,
            value: i32,
        ) -> zbus::fdo::Result<()> {
            if self.deny {
                return Err(zbus::fdo::Error::AccessDenied(
                    "Fixture denied backlight write".into(),
                ));
            }
            assert_eq!((serial, connector, value), (17, "eDP-1", 700));
            self.value = value;
            Ok(())
        }
    }

    #[tokio::test]
    async fn sets_specific_backlight_and_reports_actual_value() {
        let params = SetBrightnessParams {
            connector: "eDP-1".into(),
            percent: 75,
        };
        let (_server, client) = crate::test_support::peer_pair(
            Fixture {
                value: 300,
                deny: false,
            },
            DISPLAY_PATH,
        )
        .await;
        assert_eq!(
            set_brightness(&client, &params).await.unwrap(),
            json!({"connector": "eDP-1", "requested_percent": 75, "previous_percent": 25, "percent": 75})
        );
        let unsupported = SetBrightnessParams {
            connector: "HDMI-1".into(),
            percent: 75,
        };
        assert!(set_brightness(&client, &unsupported)
            .await
            .unwrap_err()
            .to_string()
            .contains("no backlight support"));

        let (_server, client) = crate::test_support::peer_pair(
            Fixture {
                value: 300,
                deny: true,
            },
            DISPLAY_PATH,
        )
        .await;
        assert!(
            format!("{:#}", set_brightness(&client, &params).await.unwrap_err())
                .contains("AccessDenied")
        );
    }
}
