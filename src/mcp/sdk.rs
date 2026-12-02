use std::{
    borrow::Cow,
    io,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};

use rmcp::{
    model::{
        CacheScope, CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock,
        ErrorData, Implementation, ListResourceTemplatesResult, ListResourcesResult,
        ListToolsResult, MetaObject, PaginatedRequestParams, ProtocolVersion,
        ReadResourceRequestParams, ReadResourceResponse, ReadResourceResult, Resource,
        ResourceContents, ServerCapabilities, ServerConfig, Tool,
    },
    service::{RequestContext, RoleServer},
    transport::StdioReader,
    ServerHandler, ServiceExt,
};
use serde_json::{json, Value};
use tokio::{
    io::{AsyncRead, ReadBuf},
    sync::{watch, Mutex},
};

use crate::tools::{
    desktop_input::{self, DesktopInput},
    notifications::Notifications,
    pick_color::PickColor,
    screenshot::Screenshot,
    utility::Ping,
};

use super::providers::{
    execute_tool, has_structured_output, list_resources, list_tools, resource_for_uri,
};
use super::ToolProvider;

struct SdkServer {
    // Keep desktop operations ordered while the SDK services discovery and protocol messages.
    desktop: Mutex<()>,
    input_closed: watch::Receiver<bool>,
}

// Cancel portal prompts at EOF even while the SDK is draining in-flight replies.
struct StdioInput {
    reader: StdioReader,
    closed: watch::Sender<bool>,
}

impl AsyncRead for StdioInput {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let length = buffer.filled().len();
        let can_read = buffer.remaining() != 0;
        let result = Pin::new(&mut self.reader).poll_read(context, buffer);
        if matches!(result, Poll::Ready(Err(_)))
            || (can_read
                && matches!(result, Poll::Ready(Ok(())))
                && buffer.filled().len() == length)
        {
            self.closed.send_replace(true);
        }
        result
    }
}

pub async fn run() -> anyhow::Result<()> {
    let (reader, writer) = rmcp::transport::stdio_pipes();
    let (closed, input_closed) = watch::channel(false);
    let server = SdkServer {
        desktop: Mutex::new(()),
        input_closed,
    }
    .serve((StdioInput { reader, closed }, writer))
    .await?;
    server.waiting().await?;
    desktop_input::end_session().await;
    Ok(())
}

impl ServerHandler for SdkServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_resources()
                .build(),
        )
        .with_protocol_version(ProtocolVersion::V_2026_07_28)
        .with_server_info(implementation())
    }

    fn supported_protocol_versions(&self) -> Cow<'static, [ProtocolVersion]> {
        Cow::Borrowed(&[ProtocolVersion::V_2026_07_28])
    }

    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let tools = list_tools()
            .into_iter()
            .map(|tool| {
                let Value::Object(schema) = tool.input_schema else {
                    return Err(ErrorData::internal_error(
                        "Tool input schema is not an object",
                        None,
                    ));
                };
                let mut definition = Tool::new(tool.name, tool.description, Arc::new(schema));
                definition.output_schema = tool.output_schema;
                definition.annotations = tool.annotations;
                Ok(definition)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut result = ListToolsResult::with_all_items(tools);
        result.meta = Some(server_metadata());
        Ok(result.with_ttl_ms(0).with_cache_scope(CacheScope::Private))
    }

    async fn list_resources(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, ErrorData> {
        let resources = list_resources()
            .into_iter()
            .map(|resource| {
                Resource::new(resource.uri, resource.name)
                    .with_description(resource.description)
                    .with_mime_type(resource.mime_type)
            })
            .collect();
        let mut result = ListResourcesResult::with_all_items(resources);
        result.meta = Some(server_metadata());
        Ok(result.with_ttl_ms(0).with_cache_scope(CacheScope::Private))
    }

    async fn list_resource_templates(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListResourceTemplatesResult, ErrorData> {
        let mut result = ListResourceTemplatesResult::with_all_items(Vec::new());
        result.meta = Some(server_metadata());
        Ok(result.with_ttl_ms(0).with_cache_scope(CacheScope::Private))
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, ErrorData> {
        let _desktop = self.desktop.lock().await;
        let resource = resource_for_uri(&request.uri).await?;
        let mut result =
            ReadResourceResult::new(vec![ResourceContents::text(resource.text, resource.uri)
                .with_mime_type(resource.mime_type)]);
        result.meta = Some(server_metadata());
        Ok(result
            .with_ttl_ms(0)
            .with_cache_scope(CacheScope::Private)
            .into())
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let arguments = Value::Object(request.arguments.unwrap_or_default());
        // Timers and remote-input consent have their own limits and must not
        // block unrelated desktop calls or a server health check.
        let independent = matches!(
            request.name.as_ref(),
            Notifications::NAME | DesktopInput::NAME | Ping::NAME
        );
        let operation = async {
            let _desktop = if independent {
                None
            } else {
                Some(self.desktop.lock().await)
            };
            execute_tool(&request.name, &arguments).await
        };
        let cancellable_portal =
            request.name == PickColor::NAME || request.name == Screenshot::NAME;
        let payload = if cancellable_portal
            || matches!(
                request.name.as_ref(),
                Notifications::NAME | DesktopInput::NAME
            ) {
            let mut input_closed = self.input_closed.clone();
            let cancelled = async {
                tokio::select! {
                    () = context.ct.cancelled() => {}
                    _ = input_closed.wait_for(|closed| *closed) => {}
                }
            };
            let message = if cancellable_portal {
                "Desktop portal request was cancelled"
            } else {
                "Tool call was cancelled"
            };
            // Dropping the operation cancels a timer or disconnects its portal caller.
            tokio::select! {
                biased;
                () = cancelled => json!({"success": false, "error": message}),
                result = operation => result?,
            }
        } else {
            operation.await?
        };
        let content = vec![ContentBlock::text(payload.to_string())];
        let mut result = if payload.get("success").and_then(Value::as_bool) == Some(false) {
            CallToolResult::error(content)
        } else {
            CallToolResult::success(content)
        };
        if result.is_error == Some(false) && has_structured_output(&request.name) {
            result.structured_content = Some(payload);
        }
        Ok(result.with_meta(Some(server_metadata())).into())
    }
}

fn implementation() -> Implementation {
    Implementation::new(env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"))
}

fn server_metadata() -> MetaObject {
    let mut metadata = MetaObject::new();
    metadata.insert(
        "io.modelcontextprotocol/serverInfo".into(),
        json!(implementation()),
    );
    metadata
}
