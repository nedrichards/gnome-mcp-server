use anyhow::Result;
use jiff::{SignedDuration, Timestamp};
use serde_json::json;

use crate::{
    gnome::evolution::Event,
    mcp::{ResourceContent, ResourceProvider},
};

#[derive(Default)]
pub struct Calendar;

impl ResourceProvider for Calendar {
    const URI: &'static str = "gnome://calendar/events";
    const NAME: &'static str = "Calendar Events";
    const DESCRIPTION: &'static str = "Calendar events from Evolution Data Server";

    async fn get_content(&self) -> Result<ResourceContent> {
        let config = crate::config::CONFIG.get_calendar_config();
        let now = Timestamp::now();
        let behind = SignedDuration::from_secs(i64::from(config.days_behind) * 86_400);
        let ahead = SignedDuration::from_secs(i64::from(config.days_ahead) * 86_400);
        let start_time = now.saturating_sub(behind)?;
        let end_time = now.saturating_add(ahead)?;

        let events = Event::all(start_time, end_time).await?;

        let events_json = json!({
            "events": events.iter().map(|e| e.to_json()).collect::<Vec<_>>(),
            "count": events.len()
        });

        Ok(ResourceContent {
            uri: Self::URI,
            mime_type: Self::MIME_TYPE,
            text: events_json.to_string(),
        })
    }
}
