use std::{collections::HashMap, sync::Arc, time::Duration};

use anyhow::{ensure, Context, Result};
use rmcp::model::{JsonObject, ToolAnnotations};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::time::{sleep, timeout, Instant};
use zbus::{Connection, OwnedVariant, Proxy};

use crate::mcp::{
    local_setting_annotations, output_schema, read_only_annotations, ToolParams, ToolProvider,
};

use super::workspace_state::{EXTENSION_INTERFACE, EXTENSION_PATH, SHELL};

const EXTENSIONS: &str = "org.gnome.Shell.Extensions";
const EXTENSIONS_PATH: &str = "/org/gnome/Shell/Extensions";
const WORKSPACE_UUID: &str = "gnome-mcp-workspaces@nedrichards.github.io";
const CALL_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EmptyParams {}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EnabledParams {
    /// Whether GNOME should enable the installed GNOME MCP Workspaces extension.
    enabled: bool,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SearchParams {
    /// Text to show in the GNOME overview search entry.
    #[schemars(length(min = 1, max = 256))]
    query: String,
}

macro_rules! json_params {
    ($($params:ty),+ $(,)?) => {
        $(impl ToolParams for $params {
            fn input_schema() -> Value {
                serde_json::to_value(schemars::schema_for!(Self)).expect("serializable tool schema")
            }

            fn extract_params(arguments: &Value) -> Result<Self> {
                Ok(serde_json::from_value(arguments.clone())?)
            }
        })+
    };
}

json_params!(EmptyParams, EnabledParams);

impl ToolParams for SearchParams {
    fn input_schema() -> Value {
        serde_json::to_value(schemars::schema_for!(Self)).expect("serializable tool schema")
    }

    fn extract_params(arguments: &Value) -> Result<Self> {
        let mut params: Self = serde_json::from_value(arguments.clone())?;
        params.query = params.query.trim().to_owned();
        ensure!(
            (1..=256).contains(&params.query.chars().count())
                && !params.query.chars().any(char::is_control),
            "Pass a query with 1 to 256 printable characters"
        );
        Ok(params)
    }
}

#[derive(Default)]
pub struct Ping;

#[derive(JsonSchema, Serialize)]
struct PingResult {
    version: &'static str,
}

impl ToolProvider for Ping {
    const NAME: &'static str = "ping";
    const DESCRIPTION: &'static str =
        "Check that the GNOME MCP server is responding and get its version.";
    type Params = EmptyParams;

    fn annotations() -> Option<ToolAnnotations> {
        Some(read_only_annotations(false))
    }

    fn output_schema() -> Option<Arc<JsonObject>> {
        Some(output_schema::<PingResult>())
    }

    async fn execute_with_params(&self, _: Self::Params) -> Result<Value> {
        Ok(Self::success_response(json!(PingResult {
            version: env!("CARGO_PKG_VERSION")
        })))
    }
}

#[derive(Default)]
pub struct GetEnabled;

#[derive(Default)]
pub struct SetEnabled;

#[derive(JsonSchema, Serialize)]
struct ExtensionStatus {
    installed: bool,
    enabled: bool,
    active: bool,
}

impl ToolProvider for GetEnabled {
    const NAME: &'static str = "get_enabled";
    const DESCRIPTION: &'static str = "Report whether GNOME MCP Workspaces is installed, enabled and currently active in GNOME Shell.";
    type Params = EmptyParams;

    fn annotations() -> Option<ToolAnnotations> {
        Some(read_only_annotations(false))
    }

    fn output_schema() -> Option<Arc<JsonObject>> {
        Some(output_schema::<ExtensionStatus>())
    }

    async fn execute_with_params(&self, _: Self::Params) -> Result<Value> {
        Self::execute_with_result(async || {
            Ok(json!(timeout(CALL_TIMEOUT, extension_status(None)).await??))
        })
        .await
    }
}

impl ToolProvider for SetEnabled {
    const NAME: &'static str = "set_enabled";
    const DESCRIPTION: &'static str = "Enable or disable the installed GNOME MCP Workspaces extension and report its current state.";
    type Params = EnabledParams;

    fn annotations() -> Option<ToolAnnotations> {
        Some(local_setting_annotations())
    }

    fn output_schema() -> Option<Arc<JsonObject>> {
        Some(output_schema::<ExtensionStatus>())
    }

    async fn execute_with_params(&self, params: Self::Params) -> Result<Value> {
        Self::execute_with_result(async || {
            Ok(json!(
                timeout(CALL_TIMEOUT, extension_status(Some(params.enabled))).await??
            ))
        })
        .await
    }
}

async fn extension_status(enabled: Option<bool>) -> Result<ExtensionStatus> {
    let connection = Connection::session()
        .await
        .context("Connect to GNOME Shell Extensions")?;
    let proxy = Proxy::new(&connection, EXTENSIONS, EXTENSIONS_PATH, EXTENSIONS).await?;
    let before = read_status(&proxy).await?;
    let Some(enabled) = enabled else {
        return Ok(before);
    };
    ensure!(
        before.installed,
        "Install the GNOME MCP Workspaces extension before changing its state"
    );
    let method = if enabled {
        "EnableExtension"
    } else {
        "DisableExtension"
    };
    let accepted: bool = proxy.call(method, &(WORKSPACE_UUID,)).await?;
    ensure!(accepted, "GNOME Shell rejected the extension state change");

    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let observed = read_status(&proxy).await?;
        if observed.enabled == enabled && observed.active == enabled {
            return Ok(observed);
        }
        if Instant::now() >= deadline {
            ensure!(
                observed.enabled == enabled,
                "GNOME Shell did not apply the extension state change"
            );
            return Ok(observed);
        }
        sleep(Duration::from_millis(100)).await;
    }
}

async fn read_status(proxy: &Proxy<'_>) -> Result<ExtensionStatus> {
    let info: HashMap<String, OwnedVariant> = proxy
        .call("GetExtensionInfo", &(WORKSPACE_UUID,))
        .await
        .context("Read GNOME MCP Workspaces state from GNOME Shell Extensions")?;
    let Some(enabled) = info.get("enabled") else {
        ensure!(
            info.is_empty(),
            "GNOME Shell omitted the extension enabled state"
        );
        return Ok(ExtensionStatus {
            installed: false,
            enabled: false,
            active: false,
        });
    };
    let state = info
        .get("state")
        .context("GNOME Shell omitted the extension activation state")?;
    Ok(ExtensionStatus {
        installed: true,
        enabled: bool::try_from(enabled)?,
        // Shell serializes the JavaScript extension-state enumeration as a double.
        active: f64::try_from(state)? == 1.0,
    })
}

#[derive(Default)]
pub struct GnomeSearch;

impl ToolProvider for GnomeSearch {
    const NAME: &'static str = "gnome_search";
    const DESCRIPTION: &'static str =
        "Show a search query in GNOME's overview. Requires the GNOME MCP Workspaces extension.";
    type Params = SearchParams;

    async fn execute_with_params(&self, params: Self::Params) -> Result<Value> {
        Self::execute_with_message(
            async || {
                timeout(CALL_TIMEOUT, async {
                    let connection = Connection::session().await?;
                    connection
                        .call_method(
                            Some(SHELL),
                            EXTENSION_PATH,
                            Some(EXTENSION_INTERFACE),
                            "Search",
                            &(&params.query,),
                        )
                        .await
                        .context("Open search through the GNOME MCP Workspaces extension")?;
                    Ok(())
                })
                .await
                .context("Timed out opening GNOME search")?
            },
            "Search opened in GNOME overview",
        )
        .await
    }
}
