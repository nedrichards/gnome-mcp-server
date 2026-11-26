use std::{sync::Arc, time::Duration};

use anyhow::{ensure, Context, Result};
use rmcp::model::{JsonObject, ToolAnnotations};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::{
    gnome::evolution::contact::{self, ContactDetail, ContactMatch},
    mcp::{output_schema, read_only_annotations, ToolParams, ToolProvider},
};

use super::evolution_search::{default_limit, validate_limit, DEFAULT_LIMIT, MAX_LIMIT};

const MAX_QUERY_LENGTH: usize = 128;

#[derive(Default)]
pub struct FindContacts;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FindContactsParams {
    address_book: String,
    query: String,
    detail: Option<ContactDetail>,
    #[serde(default = "default_limit")]
    limit: usize,
}

impl ToolParams for FindContactsParams {
    fn input_schema() -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["address_book", "query"],
            "properties": {
                "address_book": {"type": "string", "minLength": 1, "description": "Exact name or UID of one enabled address book"},
                "query": {"type": "string", "minLength": 2, "maxLength": MAX_QUERY_LENGTH, "description": "Substring of a contact's name or email"},
                "detail": {"type": "string", "enum": ["email", "phone"], "description": "Include this field in addition to the name"},
                "limit": {"type": "integer", "minimum": 1, "maximum": MAX_LIMIT, "default": DEFAULT_LIMIT}
            }
        })
    }

    fn extract_params(arguments: &Value) -> Result<Self> {
        let mut params: Self = serde_json::from_value(arguments.clone())?;
        ensure!(
            !params.address_book.trim().is_empty() && params.address_book != "*",
            "Select one address book by exact name or UID"
        );
        params.query = params.query.trim().to_owned();
        ensure!(
            (2..=MAX_QUERY_LENGTH).contains(&params.query.chars().count())
                && !params.query.chars().any(char::is_control),
            "Contact query must contain 2 to {MAX_QUERY_LENGTH} characters without control characters"
        );
        validate_limit(params.limit)?;
        Ok(params)
    }
}

impl ToolProvider for FindContacts {
    type Params = FindContactsParams;

    const NAME: &'static str = "find_contacts";
    const DESCRIPTION: &'static str = "Find matching contact names in one enabled Evolution address book. Request email addresses or phone numbers when needed.";

    fn output_schema() -> Option<Arc<JsonObject>> {
        Some(output_schema::<ContactsResult>())
    }

    fn annotations() -> Option<ToolAnnotations> {
        Some(read_only_annotations(true))
    }

    async fn execute_with_params(&self, params: Self::Params) -> Result<Value> {
        Self::execute_with_result(async || {
            let search = tokio::time::timeout(
                Duration::from_secs(15),
                contact::search(
                    &params.address_book,
                    &params.query,
                    params.detail,
                    params.limit,
                ),
            )
            .await
            .context("Timed out searching the selected Evolution address book")??;
            let count = search.contacts.len();
            Ok(json!(ContactsResult {
                contacts: search.contacts,
                count,
                truncated: search.matched > count,
                unreadable_records: search.unreadable_records,
            }))
        })
        .await
    }
}

#[derive(JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
struct ContactsResult {
    contacts: Vec<ContactMatch>,
    count: usize,
    truncated: bool,
    unreadable_records: usize,
}
