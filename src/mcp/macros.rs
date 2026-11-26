macro_rules! register_providers {
    (
        resources: [ $($resource:path),* $(,)? ],
        tools: [ $($tool:path),* $(,)? ]
    ) => {
        pub(super) fn list_resources() -> Vec<crate::mcp::Resource> {
            let mut resources = Vec::new();
            $(
                if crate::config::CONFIG.is_resource_enabled::<$resource>() {
                    resources.push(<$resource>::resource());
                }
            )*
            resources
        }

        pub(super) async fn resource_for_uri(uri: &str) -> Result<crate::mcp::ResourceContent, RpcError> {
            $(
                if <$resource>::URI == uri && crate::config::CONFIG.is_resource_enabled::<$resource>() {
                    return <$resource>::default()
                        .get_content()
                        .await
                        .map_err(|error| RpcError::new(-32603, format!("Failed to read resource: {error}")));
                }
            )*
            Err(RpcError::new(-32002, "Resource not found"))
        }

        pub(super) fn list_tools() -> Vec<crate::mcp::ToolDefinition> {
            let mut tools = Vec::new();
            $(
                if crate::config::CONFIG.is_tool_enabled::<$tool>() {
                    tools.push(<$tool>::get_tool_definition());
                }
            )*
            tools
        }

        pub(super) async fn execute_tool(name: &str, arguments: &serde_json::Value) -> Result<serde_json::Value, RpcError> {
            $(
                if <$tool>::NAME == name && crate::config::CONFIG.is_tool_enabled::<$tool>() {
                    let params = <$tool as ToolProvider>::Params::extract_params(arguments)
                        .map_err(|error| RpcError::invalid_params(error.to_string()))?;
                    let outcome = <$tool>::default().execute_with_params(params).await;
                    return Ok(outcome.unwrap_or_else(|error| <$tool>::error_response(error.to_string())));
                }
            )*
            Err(RpcError::invalid_params(format!("Unknown tool: {name}")))
        }

        pub(super) fn has_structured_output(name: &str) -> bool {
            $( if <$tool>::NAME == name { return <$tool>::output_schema().is_some(); } )*
            false
        }
    };
}

pub(crate) use register_providers;
