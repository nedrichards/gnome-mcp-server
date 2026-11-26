use std::{sync::Arc, time::Duration};

use anyhow::{ensure, Context, Result};
use rmcp::model::{JsonObject, ToolAnnotations};
use schemars::JsonSchema;
use serde::Serialize;
use serde_json::{json, Value};
use zbus::Connection;

use crate::mcp::{output_schema, ToolParams, ToolProvider};

const SCREEN_SAVER: &str = "org.gnome.ScreenSaver";
const SCREEN_SAVER_PATH: &str = "/org/gnome/ScreenSaver";

#[derive(Default)]
pub struct LockSession;

pub struct LockSessionParams;

impl ToolParams for LockSessionParams {
    fn input_schema() -> Value {
        json!({"type": "object", "properties": {}, "additionalProperties": false})
    }

    fn extract_params(arguments: &Value) -> Result<Self> {
        ensure!(
            arguments
                .as_object()
                .is_some_and(|fields| fields.is_empty()),
            "Session lock takes no arguments"
        );
        Ok(Self)
    }
}

impl ToolProvider for LockSession {
    type Params = LockSessionParams;

    const NAME: &'static str = "lock_session";
    const DESCRIPTION: &'static str =
        "Lock the current GNOME graphical session. The user must unlock it locally to resume.";

    fn output_schema() -> Option<Arc<JsonObject>> {
        Some(output_schema::<LockResult>())
    }

    fn annotations() -> Option<ToolAnnotations> {
        Some(ToolAnnotations::from_raw(
            None,
            Some(false),
            None,
            None,
            Some(false),
        ))
    }

    async fn execute_with_params(&self, _params: Self::Params) -> Result<Value> {
        Self::execute_with_result(async || {
            tokio::time::timeout(Duration::from_secs(5), async {
                let connection = Connection::session()
                    .await
                    .context("Connect to the session D-Bus")?;
                lock_session(&connection).await
            })
            .await
            .context("Timed out waiting for GNOME to acknowledge the session lock")?
        })
        .await
    }
}

#[derive(JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
struct LockResult {
    #[schemars(extend("const" = true))]
    lock_acknowledged: bool,
}

async fn lock_session(connection: &Connection) -> Result<Value> {
    connection
        .call_method(
            Some(SCREEN_SAVER),
            SCREEN_SAVER_PATH,
            Some(SCREEN_SAVER),
            "Lock",
            &(),
        )
        .await
        .map_err(|error| anyhow::anyhow!("Could not lock the current GNOME session: {error}"))?;
    Ok(json!(LockResult {
        lock_acknowledged: true
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture(bool);

    #[zbus::interface(name = "org.gnome.ScreenSaver")]
    impl Fixture {
        fn lock(&self) -> zbus::fdo::Result<()> {
            if self.0 {
                Ok(())
            } else {
                Err(zbus::fdo::Error::AccessDenied("Fixture denied lock".into()))
            }
        }
    }

    #[tokio::test]
    async fn reports_acknowledgement_denial_and_missing_service() {
        let bus = crate::test_support::SessionBus::start().await;
        let client = bus.client().await;
        assert!(
            format!("{:#}", lock_session(&client).await.unwrap_err()).contains("ServiceUnknown")
        );

        let (_server, client) =
            crate::test_support::peer_pair(Fixture(true), SCREEN_SAVER_PATH).await;
        assert_eq!(
            lock_session(&client).await.unwrap(),
            json!({"lock_acknowledged": true})
        );

        let (_server, client) =
            crate::test_support::peer_pair(Fixture(false), SCREEN_SAVER_PATH).await;
        assert!(format!("{:#}", lock_session(&client).await.unwrap_err()).contains("AccessDenied"));
    }
}
