use std::sync::Arc;

use anyhow::Result;
use rmcp::model::{JsonObject, ToolAnnotations};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub(super) struct RpcError {
    code: i32,
    message: String,
}

impl RpcError {
    pub(super) fn new(code: i32, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub(super) fn invalid_params(message: impl Into<String>) -> Self {
        Self::new(-32602, message)
    }
}

impl From<RpcError> for rmcp::model::ErrorData {
    fn from(error: RpcError) -> Self {
        Self::new(rmcp::model::ErrorCode(error.code), error.message, None)
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Resource {
    pub uri: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub mime_type: &'static str,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ResourceContent {
    pub uri: &'static str,
    pub mime_type: &'static str,
    pub text: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ToolDefinition {
    pub name: &'static str,
    pub description: &'static str,
    #[serde(rename = "inputSchema")]
    pub input_schema: serde_json::Value,
    #[serde(skip)]
    pub output_schema: Option<Arc<JsonObject>>,
    #[serde(skip)]
    pub annotations: Option<ToolAnnotations>,
}

#[derive(JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
struct ToolSuccess<T> {
    #[schemars(extend("const" = true))]
    success: bool,
    result: T,
}

pub fn output_schema<T: JsonSchema + 'static>() -> Arc<JsonObject> {
    rmcp::handler::server::tool::schema_for_output::<ToolSuccess<T>>()
}

pub fn read_only_annotations(open_world: bool) -> ToolAnnotations {
    ToolAnnotations::from_raw(None, Some(true), None, None, Some(open_world))
}

pub fn local_setting_annotations() -> ToolAnnotations {
    ToolAnnotations::from_raw(None, Some(false), None, Some(true), Some(false))
}

pub trait ResourceProvider {
    const URI: &'static str;
    const NAME: &'static str;
    const DESCRIPTION: &'static str;
    const MIME_TYPE: &'static str = "application/json";

    fn resource() -> Resource {
        Resource {
            uri: Self::URI,
            name: Self::NAME,
            description: Self::DESCRIPTION,
            mime_type: Self::MIME_TYPE,
        }
    }

    async fn get_content(&self) -> Result<ResourceContent>;
}

pub trait ToolParams {
    fn input_schema() -> serde_json::Value;
    fn extract_params(arguments: &serde_json::Value) -> anyhow::Result<Self>
    where
        Self: Sized;
}

pub trait ToolProvider {
    type Params: ToolParams;

    const NAME: &'static str;
    const DESCRIPTION: &'static str;

    fn get_tool_definition() -> ToolDefinition {
        ToolDefinition {
            name: Self::NAME,
            description: Self::DESCRIPTION,
            input_schema: Self::input_schema(),
            output_schema: Self::output_schema(),
            annotations: Self::annotations(),
        }
    }

    fn input_schema() -> serde_json::Value {
        Self::Params::input_schema()
    }

    fn output_schema() -> Option<Arc<JsonObject>> {
        None
    }

    fn annotations() -> Option<ToolAnnotations> {
        None
    }

    async fn execute_with_params(&self, params: Self::Params) -> Result<serde_json::Value>;

    fn success_response(result: impl Into<serde_json::Value>) -> serde_json::Value {
        serde_json::json!(ToolSuccess {
            success: true,
            result: result.into(),
        })
    }

    fn success_message(message: impl Into<String>) -> serde_json::Value {
        serde_json::json!({
            "success": true,
            "result": message.into()
        })
    }

    fn error_response(error: impl Into<String>) -> serde_json::Value {
        serde_json::json!({
            "success": false,
            "error": error.into()
        })
    }

    async fn execute_with_result<F, Fut, T>(operation: F) -> Result<serde_json::Value>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = Result<T>>,
        T: Into<serde_json::Value>,
    {
        match operation().await {
            Ok(result) => Ok(Self::success_response(result)),
            Err(e) => Ok(Self::error_response(e.to_string())),
        }
    }

    async fn execute_with_message<F, Fut>(
        operation: F,
        message: impl Into<String>,
    ) -> Result<serde_json::Value>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = Result<()>>,
    {
        match operation().await {
            Ok(_) => Ok(Self::success_message(message)),
            Err(e) => Ok(Self::error_response(e.to_string())),
        }
    }
}
