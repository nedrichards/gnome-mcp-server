use std::sync::Arc;

use anyhow::{ensure, Result};
use jiff::Timestamp;
use rmcp::model::{JsonObject, ToolAnnotations};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::{
    gnome::evolution::{
        event::{CalendarFailure, CalendarMatch},
        Event,
    },
    mcp::{output_schema, read_only_annotations, ToolParams, ToolProvider},
};

use super::evolution_search::{
    default_limit, parse_range, validate_limit, DEFAULT_LIMIT, MAX_LIMIT,
};

#[derive(Default)]
pub struct FindEvents;

pub struct FindEventsParams {
    calendar: String,
    start: Timestamp,
    end: Timestamp,
    limit: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchArgs {
    calendar: String,
    start: String,
    end: String,
    #[serde(default = "default_limit")]
    limit: usize,
}

impl ToolParams for FindEventsParams {
    fn input_schema() -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["calendar", "start", "end"],
            "properties": {
                "calendar": {"type": "string", "minLength": 1, "description": "Exact calendar name or UID. Use * to search every enabled calendar."},
                "start": {"type": "string", "format": "date-time", "description": "RFC 3339 range start in whole seconds, with a UTC offset or Z."},
                "end": {"type": "string", "format": "date-time", "description": "RFC 3339 range end in whole seconds, at most 31 days after start."},
                "limit": {"type": "integer", "minimum": 1, "maximum": MAX_LIMIT, "default": DEFAULT_LIMIT}
            }
        })
    }

    fn extract_params(arguments: &Value) -> Result<Self> {
        let args: SearchArgs = serde_json::from_value(arguments.clone())?;
        ensure!(
            !args.calendar.trim().is_empty(),
            "Calendar must be a name, UID or *"
        );
        let (start, end) = parse_range(&args.start, &args.end)?;
        let limit = validate_limit(args.limit)?;
        Ok(Self {
            calendar: args.calendar,
            start,
            end,
            limit,
        })
    }
}

impl ToolProvider for FindEvents {
    type Params = FindEventsParams;

    const NAME: &'static str = "find_events";
    const DESCRIPTION: &'static str =
        "Find calendar records matching a bounded time range. Recurring series are reported as records.";

    fn output_schema() -> Option<Arc<JsonObject>> {
        Some(output_schema::<EventsResult>())
    }

    fn annotations() -> Option<ToolAnnotations> {
        Some(read_only_annotations(true))
    }

    async fn execute_with_params(&self, params: Self::Params) -> Result<Value> {
        let search =
            match Event::search(&params.calendar, params.start, params.end, params.limit).await {
                Ok(search) => search,
                Err(error) => return Ok(Self::error_response(error.to_string())),
            };
        let failed = search.calendars_read == 0 && !search.failures.is_empty();
        let count = search.events.len();
        let mut response = Self::success_response(json!(EventsResult {
            events: search.events,
            count,
            matched: search.matched,
            truncated: search.matched > count,
            partial: !search.failures.is_empty() || search.unreadable_records != 0,
            calendars_read: search.calendars_read,
            failures: search.failures,
            unreadable_records: search.unreadable_records,
        }));
        if failed {
            response["success"] = json!(false);
            response["error"] = json!("None of the selected calendars could be read");
        }
        Ok(response)
    }
}

#[derive(JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
struct EventsResult {
    events: Vec<CalendarMatch>,
    count: usize,
    matched: usize,
    truncated: bool,
    partial: bool,
    calendars_read: usize,
    failures: Vec<CalendarFailure>,
    unreadable_records: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_search_bounds_and_explicit_calendar() {
        let mut input = json!({
            "calendar": "Work",
            "start": "2024-11-03T00:00:00-04:00",
            "end": "2024-11-04T00:00:00-05:00"
        });
        let params = FindEventsParams::extract_params(&input).unwrap();
        assert_eq!(params.start.to_string(), "2024-11-03T04:00:00Z");
        assert_eq!(params.end.to_string(), "2024-11-04T05:00:00Z");
        assert_eq!(params.limit, DEFAULT_LIMIT);
        for (key, invalid) in [
            ("limit", json!(101)),
            ("limit", json!(0)),
            ("limit", Value::Null),
            ("start", json!("2024-11-03T00:00:00")),
            ("start", json!("2024-11-03T00:00:00.2Z")),
            ("end", json!("2024-11-03T00:00:00-04:00")),
            ("end", json!("2024-12-05T00:00:00Z")),
            ("calendar", json!(" ")),
        ] {
            let original = std::mem::replace(&mut input[key], invalid);
            assert!(FindEventsParams::extract_params(&input).is_err(), "{key}");
            if original.is_null() {
                input.as_object_mut().unwrap().remove(key);
            } else {
                input[key] = original;
            }
        }
    }
}
