use std::sync::Arc;

use anyhow::{bail, ensure, Result};
use jiff::Timestamp;
use rmcp::model::{JsonObject, ToolAnnotations};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::{
    gnome::evolution::{
        task::{TaskListFailure, TaskMatch, TaskStatus},
        Task,
    },
    mcp::{output_schema, read_only_annotations, ToolParams, ToolProvider},
};

use super::evolution_search::{
    default_limit, parse_range, validate_limit, DEFAULT_LIMIT, MAX_LIMIT,
};

#[derive(Default)]
pub struct FindTasks;

pub struct FindTasksParams {
    task_list: String,
    status: TaskStatus,
    due_range: Option<(Timestamp, Timestamp)>,
    limit: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchArgs {
    task_list: String,
    status: Option<TaskStatus>,
    due_start: Option<String>,
    due_end: Option<String>,
    #[serde(default = "default_limit")]
    limit: usize,
}

impl ToolParams for FindTasksParams {
    fn input_schema() -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["task_list"],
            "anyOf": [{"required": ["status"]}, {"required": ["due_start", "due_end"]}],
            "dependentRequired": {"due_start": ["due_end"], "due_end": ["due_start"]},
            "properties": {
                "task_list": {"type": "string", "minLength": 1, "description": "Exact task list name or UID. Use * to search every enabled task list."},
                "status": {"type": "string", "enum": ["open", "completed", "cancelled", "all"], "default": "open"},
                "due_start": {"type": "string", "format": "date-time", "description": "First due time in RFC 3339 whole seconds, with a UTC offset or Z."},
                "due_end": {"type": "string", "format": "date-time", "description": "Last due time in RFC 3339 whole seconds, at most 31 days after due_start."},
                "limit": {"type": "integer", "minimum": 1, "maximum": MAX_LIMIT, "default": DEFAULT_LIMIT}
            }
        })
    }

    fn extract_params(arguments: &Value) -> Result<Self> {
        let args: SearchArgs = serde_json::from_value(arguments.clone())?;
        ensure!(
            !args.task_list.trim().is_empty(),
            "Task list must be a name, UID or *"
        );
        let due_range = match (args.due_start.as_deref(), args.due_end.as_deref()) {
            (Some(start), Some(end)) => Some(parse_range(start, end)?),
            (None, None) => None,
            _ => bail!("Provide due_start and due_end together"),
        };
        ensure!(
            due_range.is_some() || args.status.is_some(),
            "Provide a status or a due date range"
        );
        Ok(Self {
            task_list: args.task_list,
            status: args.status.unwrap_or_default(),
            due_range,
            limit: validate_limit(args.limit)?,
        })
    }
}

impl ToolProvider for FindTasks {
    type Params = FindTasksParams;

    const NAME: &'static str = "find_tasks";
    const DESCRIPTION: &'static str =
        "Find tasks in selected Evolution task lists by status or due date range.";

    fn output_schema() -> Option<Arc<JsonObject>> {
        Some(output_schema::<TasksResult>())
    }

    fn annotations() -> Option<ToolAnnotations> {
        Some(read_only_annotations(true))
    }

    async fn execute_with_params(&self, params: Self::Params) -> Result<Value> {
        let search = match Task::search(
            &params.task_list,
            params.status,
            params.due_range,
            params.limit,
        )
        .await
        {
            Ok(search) => search,
            Err(error) => return Ok(Self::error_response(error.to_string())),
        };
        let failed = search.task_lists_read == 0 && !search.failures.is_empty();
        let count = search.tasks.len();
        let mut response = Self::success_response(json!(TasksResult {
            tasks: search.tasks,
            count,
            matched: search.matched,
            truncated: search.matched > count,
            partial: !search.failures.is_empty() || search.unreadable_records != 0,
            task_lists_read: search.task_lists_read,
            failures: search.failures,
            unreadable_records: search.unreadable_records,
        }));
        if failed {
            response["success"] = json!(false);
            response["error"] = json!("None of the selected task lists could be read");
        }
        Ok(response)
    }
}

#[derive(JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
struct TasksResult {
    tasks: Vec<TaskMatch>,
    count: usize,
    matched: usize,
    truncated: bool,
    partial: bool,
    task_lists_read: usize,
    failures: Vec<TaskListFailure>,
    unreadable_records: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requires_a_status_or_complete_due_range() {
        for args in [
            json!({"task_list": "Work"}),
            json!({"task_list": "Work", "status": "open", "due_start": "2024-11-03T00:00:00Z"}),
            json!({"task_list": "Work", "status": "open", "limit": 101}),
            json!({"task_list": "Work", "status": "unknown"}),
        ] {
            assert!(FindTasksParams::extract_params(&args).is_err());
        }
        let args = json!({
            "task_list": "Work",
            "due_start": "2024-11-03T00:00:00-04:00",
            "due_end": "2024-11-04T00:00:00-05:00"
        });
        let params = FindTasksParams::extract_params(&args).unwrap();
        assert!(matches!(params.status, TaskStatus::Open));
        assert_eq!(params.limit, DEFAULT_LIMIT);
        assert_eq!(
            params.due_range.unwrap().1.to_string(),
            "2024-11-04T05:00:00Z"
        );
    }
}
