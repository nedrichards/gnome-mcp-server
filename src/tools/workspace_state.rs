use std::{sync::Arc, time::Duration};

use anyhow::{ensure, Context, Result};
use rmcp::model::{JsonObject, ToolAnnotations};
use schemars::JsonSchema;
use serde::Serialize;
use serde_json::{json, Value};
use zbus::Connection;

use crate::mcp::{output_schema, read_only_annotations, ToolParams, ToolProvider};

pub(super) const SHELL: &str = "org.gnome.Shell";
pub(super) const EXTENSION_INTERFACE: &str = "org.gnome.Shell.Extensions.GnomeMcpWorkspaces1";
pub(super) const EXTENSION_PATH: &str = "/org/gnome/Shell/Extensions/GnomeMcpWorkspaces1";

#[derive(Default)]
pub struct WorkspaceState;

pub struct WorkspaceStateParams;

impl ToolParams for WorkspaceStateParams {
    fn input_schema() -> Value {
        json!({"type": "object", "properties": {}, "additionalProperties": false})
    }

    fn extract_params(arguments: &Value) -> Result<Self> {
        ensure!(
            arguments
                .as_object()
                .is_some_and(|fields| fields.is_empty()),
            "Workspace state takes no arguments"
        );
        Ok(Self)
    }
}

impl ToolProvider for WorkspaceState {
    type Params = WorkspaceStateParams;

    const NAME: &'static str = "get_workspace_state";
    const DESCRIPTION: &'static str = "Read the active workspace's zero-based index and workspace count. Requires the optional GNOME MCP Workspaces extension.";

    fn output_schema() -> Option<Arc<JsonObject>> {
        Some(output_schema::<WorkspaceResult>())
    }

    fn annotations() -> Option<ToolAnnotations> {
        Some(read_only_annotations(false))
    }

    async fn execute_with_params(&self, _params: Self::Params) -> Result<Value> {
        Self::execute_with_result(async || {
            tokio::time::timeout(Duration::from_secs(5), async {
                let connection = Connection::session()
                    .await
                    .context("Connect to the session D-Bus")?;
                read_workspace_state(&connection).await
            })
            .await
            .context("Timed out reading GNOME workspace state")?
        })
        .await
    }
}

#[derive(JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
struct WorkspaceResult {
    active_index: u32,
    count: u32,
}

async fn read_workspace_state(connection: &Connection) -> Result<Value> {
    let reply = connection
        .call_method(
            Some(SHELL),
            EXTENSION_PATH,
            Some(EXTENSION_INTERFACE),
            "GetWorkspaceState",
            &(),
        )
        .await
        .context("Read workspace state from the GNOME MCP Workspaces extension")?;
    let (active_index, count): (u32, u32) = reply.body().deserialize()?;
    ensure!(
        active_index < count,
        "GNOME returned an invalid workspace index"
    );
    Ok(json!(WorkspaceResult {
        active_index,
        count
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct WorkspaceFixture;

    #[zbus::interface(name = "org.gnome.Shell.Extensions.GnomeMcpWorkspaces1")]
    impl WorkspaceFixture {
        #[zbus(out_args("active_index", "count"))]
        fn get_workspace_state(&self) -> (u32, u32) {
            (1, 3)
        }
    }

    #[tokio::test]
    async fn reads_workspace_state_via_the_versioned_extension_interface() {
        let (_server, client) =
            crate::test_support::peer_pair(WorkspaceFixture, EXTENSION_PATH).await;
        assert_eq!(
            read_workspace_state(&client).await.unwrap(),
            json!({"active_index": 1, "count": 3})
        );
    }
}
