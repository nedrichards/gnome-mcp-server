use std::sync::Arc;

use anyhow::{ensure, Context, Result};
use gio::glib;
use rmcp::model::{JsonObject, ToolAnnotations};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::mcp::{output_schema, ToolParams, ToolProvider};

const MAX_ADDRESS_LENGTH: usize = 254;
const MAX_SUBJECT_LENGTH: usize = 200;
const MAX_BODY_LENGTH: usize = 4096;

#[derive(Default)]
pub struct ComposeEmail;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComposeEmailParams {
    to: String,
    subject: Option<String>,
    body: Option<String>,
}

impl ToolParams for ComposeEmailParams {
    fn input_schema() -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["to"],
            "properties": {
                "to": {"type": "string", "format": "email", "maxLength": MAX_ADDRESS_LENGTH},
                "subject": {"type": "string", "maxLength": MAX_SUBJECT_LENGTH},
                "body": {"type": "string", "maxLength": MAX_BODY_LENGTH}
            }
        })
    }

    fn extract_params(arguments: &Value) -> Result<Self> {
        let params: Self = serde_json::from_value(arguments.clone())?;
        ensure!(single_address(&params.to), "Supply one plain email address");
        if let Some(subject) = &params.subject {
            ensure!(
                subject.chars().count() <= MAX_SUBJECT_LENGTH
                    && !subject.chars().any(char::is_control),
                "Subject must be a single line of up to {MAX_SUBJECT_LENGTH} characters"
            );
        }
        if let Some(body) = &params.body {
            ensure!(
                body.chars().count() <= MAX_BODY_LENGTH
                    && !body.chars().any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t')),
                "Body must contain up to {MAX_BODY_LENGTH} characters and only use text, line breaks, and tabs"
            );
        }
        Ok(params)
    }
}

impl ToolProvider for ComposeEmail {
    type Params = ComposeEmailParams;

    const NAME: &'static str = "compose_email";
    const DESCRIPTION: &'static str = "Open an editable draft for one recipient in the default mail application for the user to review and send.";

    fn output_schema() -> Option<Arc<JsonObject>> {
        Some(output_schema::<ComposeResult>())
    }

    fn annotations() -> Option<ToolAnnotations> {
        Some(ToolAnnotations::from_raw(
            None,
            Some(false),
            Some(false),
            Some(false),
            Some(true),
        ))
    }

    async fn execute_with_params(&self, params: Self::Params) -> Result<Value> {
        Self::execute_with_result(async || {
            let uri = mailto_uri(&params);
            tokio::task::spawn_blocking(move || {
                gio::AppInfo::launch_default_for_uri(&uri, gio::AppLaunchContext::NONE)
            })
            .await
            .context("Start the default mail application")?
            .map_err(|_| {
                anyhow::anyhow!("Could not open a draft with the default mail application")
            })?;
            Ok(json!(ComposeResult {
                draft_requested: true
            }))
        })
        .await
    }
}

#[derive(JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
struct ComposeResult {
    #[schemars(extend("const" = true))]
    draft_requested: bool,
}

fn single_address(address: &str) -> bool {
    let Some((local, domain)) = address.split_once('@') else {
        return false;
    };
    let local_char = |c: char| c.is_ascii_alphanumeric() || "!#$%&'*+-/=?^_\x60{|}~".contains(c);
    address.len() <= MAX_ADDRESS_LENGTH
        && !local.is_empty()
        && local
            .split('.')
            .all(|atom| !atom.is_empty() && atom.chars().all(local_char))
        && domain.split('.').all(|label| {
            !label.is_empty()
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
}

fn mailto_uri(params: &ComposeEmailParams) -> String {
    let mut uri = format!(
        "mailto:{}",
        glib::uri_escape_string(&params.to, Some("@"), false)
    );
    let mut fields = Vec::new();
    if let Some(subject) = &params.subject {
        fields.push(format!(
            "subject={}",
            glib::uri_escape_string(subject, glib::NONE_STR, false)
        ));
    }
    if let Some(body) = &params.body {
        let body = body
            .replace("\r\n", "\n")
            .replace('\r', "\n")
            .replace('\n', "\r\n");
        fields.push(format!(
            "body={}",
            glib::uri_escape_string(body.as_str(), glib::NONE_STR, false)
        ));
    }
    if !fields.is_empty() {
        uri.push('?');
        uri.push_str(&fields.join("&"));
    }
    uri
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_only_the_requested_recipient_subject_and_body() {
        let params = ComposeEmailParams::extract_params(&json!({
            "to": "user+tag@example.org",
            "subject": "Hello & goodbye",
            "body": "First line\nSecond line? #æ",
        }))
        .unwrap();
        assert_eq!(
            mailto_uri(&params),
            "mailto:user%2Btag@example.org?subject=Hello%20%26%20goodbye&body=First%20line%0D%0ASecond%20line%3F%20%23%C3%A6"
        );
        for args in [
            json!({"to": "user@example.org,other@example.org"}),
            json!({"to": "user@example.org", "subject": "Hello\r\nBcc: other@example.org"}),
            json!({"to": "user@example.org", "bcc": "other@example.org"}),
        ] {
            assert!(ComposeEmailParams::extract_params(&args).is_err());
        }
    }
}
