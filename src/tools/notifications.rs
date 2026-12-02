use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{ensure, Result};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::Semaphore;

use crate::mcp::{ToolParams, ToolProvider};

const MAX_DELAY: u64 = 300;
static PENDING: Semaphore = Semaphore::const_new(16);
static NEXT_ID: AtomicU64 = AtomicU64::new(0);

#[derive(Default)]
pub struct Notifications;

#[derive(Deserialize, JsonSchema)]
pub struct NotificationParams {
    /// Notification summary.
    summary: String,
    /// Notification body.
    body: String,
    /// Seconds to wait before sending. The call stays open until delivery.
    #[serde(default)]
    #[schemars(range(max = MAX_DELAY))]
    delay_seconds: u64,
}

impl ToolParams for NotificationParams {
    fn input_schema() -> Value {
        serde_json::to_value(schemars::schema_for!(Self)).expect("serializable tool schema")
    }

    fn extract_params(arguments: &Value) -> Result<Self> {
        let params: Self = serde_json::from_value(arguments.clone())?;
        ensure!(
            params.delay_seconds <= MAX_DELAY,
            "delay_seconds must be between 0 and {MAX_DELAY}"
        );
        Ok(params)
    }
}

impl ToolProvider for Notifications {
    const NAME: &'static str = "send_notification";
    const DESCRIPTION: &'static str =
        "Send a desktop notification now or after a cancellable delay of up to 300 seconds.";
    type Params = NotificationParams;

    async fn execute_with_params(&self, params: Self::Params) -> Result<serde_json::Value> {
        Self::execute_with_message(
            async || {
                let _timer = if params.delay_seconds > 0 {
                    let permit = PENDING.try_acquire().map_err(|_| {
                        anyhow::anyhow!("Too many delayed notifications are pending")
                    })?;
                    tokio::time::sleep(Duration::from_secs(params.delay_seconds)).await;
                    Some(permit)
                } else {
                    None
                };
                send_notification(&params.summary, &params.body).await
            },
            format!("Notification sent: {}", params.summary),
        )
        .await
    }
}

async fn send_notification(summary: &str, body: &str) -> Result<()> {
    let proxy = ashpd::desktop::notification::NotificationProxy::new().await?;
    let notification = ashpd::desktop::notification::Notification::new(summary).body(body);

    let time = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let sequence = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let id = format!("gnome-mcp-{}-{time}-{sequence}", std::process::id());
    proxy.add_notification(&id, notification).await?;
    Ok(())
}
