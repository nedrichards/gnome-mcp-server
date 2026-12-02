use std::sync::Arc;

use anyhow::{ensure, Context, Result};
use ashpd::desktop::screenshot::{
    AvailableTargets, Screenshot as ScreenshotPortal, ScreenshotOptions, ScreenshotProxy,
};
use rmcp::model::JsonObject;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::mcp::{output_schema, ToolParams, ToolProvider};

use super::screenshot_store::{capture_directory, import_capture, import_capture_uri};

#[derive(Default)]
pub struct Screenshot;

pub struct ScreenshotParams {
    interactive: Option<bool>,
    target: Option<ScreenshotTarget>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum ScreenshotTarget {
    Screen,
    Window,
    Area,
    ActiveWindow,
}

impl ScreenshotTarget {
    fn portal_flag(self) -> AvailableTargets {
        match self {
            Self::Screen => AvailableTargets::SCREEN,
            Self::Window => AvailableTargets::WINDOW,
            Self::Area => AvailableTargets::AREA,
            Self::ActiveWindow => AvailableTargets::ACTIVE_WINDOW,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Screen => "screen",
            Self::Window => "window",
            Self::Area => "area",
            Self::ActiveWindow => "active_window",
        }
    }
}

impl ToolParams for ScreenshotParams {
    fn input_schema() -> Value {
        json!({
            "type": "object",
            "properties": {
                "interactive": {"type": "boolean", "description": "Allow customization in the screenshot portal."},
                "target": {"type": "string", "enum": ["screen", "window", "area", "active_window"],
                           "description": "Explicit capture scope. Window and area are selected by the user."}
            }
        })
    }

    fn extract_params(arguments: &Value) -> Result<Self> {
        let target = arguments
            .get("target")
            .map(ScreenshotTarget::deserialize)
            .transpose()?;
        Ok(Self {
            interactive: arguments.get("interactive").and_then(Value::as_bool),
            target,
        })
    }
}

impl ToolProvider for Screenshot {
    const NAME: &'static str = "take_screenshot";
    const DESCRIPTION: &'static str =
        "Take a screenshot using the desktop portal, falling back to GNOME Shell";
    type Params = ScreenshotParams;

    fn output_schema() -> Option<Arc<JsonObject>> {
        Some(output_schema::<String>())
    }

    async fn execute_with_params(&self, params: Self::Params) -> Result<serde_json::Value> {
        let config = crate::config::CONFIG.get_screenshot_config();

        let interactive = params.interactive.unwrap_or(config.interactive);

        Self::execute_with_result(async || match params.target {
            Some(target) => {
                let connection = zbus::Connection::session()
                    .await
                    .context("Could not connect to the screenshot portal")?;
                let uri = take_targeted_screenshot(connection, target, interactive).await?;
                let managed = import_capture_uri(&uri).await?;
                Ok(format!("Screenshot taken. File saved to: {managed}"))
            }
            None => take_screenshot_portal(interactive).await,
        })
        .await
    }
}

async fn take_targeted_screenshot(
    connection: zbus::Connection,
    target: ScreenshotTarget,
    interactive: bool,
) -> Result<String> {
    // This connection belongs to the capture. Dropping it also closes a
    // pending request in the desktop portal.
    let proxy = ScreenshotProxy::with_connection(connection).await?;
    let flag = target.portal_flag();
    ensure!(
        proxy.version() >= 3,
        "Screenshot target {} requires version 3 of the screenshot portal",
        target.name()
    );
    ensure!(
        proxy.available_targets().await?.contains(flag),
        "Screenshot target {} is unsupported by the current portal",
        target.name()
    );
    let options = ScreenshotOptions::default()
        .set_interactive(interactive)
        .set_target(flag);
    let response = proxy.screenshot(None, options).await?.response()?;
    Ok(response.uri().to_string())
}

async fn take_screenshot_portal(interactive: bool) -> Result<String> {
    let portal_result: std::result::Result<String, ashpd::Error> = async {
        let connection = zbus::Connection::session().await?;
        let response = ScreenshotPortal::request()
            .connection(Some(connection))
            .interactive(interactive)
            .send()
            .await?
            .response()?;
        Ok(response.uri().to_string())
    }
    .await;

    match portal_result {
        Ok(uri) => {
            let managed = import_capture_uri(&uri).await?;
            Ok(if interactive {
                format!("Interactive screenshot completed. File saved to: {managed}")
            } else {
                format!("Screenshot taken. File saved to: {managed}")
            })
        }
        Err(portal_error) if !fallback_allowed(&portal_error) => Err(portal_error.into()),
        Err(portal_error) => {
            let shell_result = if interactive {
                take_interactive_screenshot_shell().await
            } else {
                take_screenshot_shell().await
            };

            shell_result.map_err(|shell_error| {
                anyhow::anyhow!(
                    "Portal screenshot failed: {portal_error}; GNOME Shell fallback failed: {shell_error}"
                )
            })
        }
    }
}

async fn take_screenshot_shell() -> Result<String> {
    let connection = zbus::Connection::session().await?;
    let proxy = zbus::Proxy::new(
        &connection,
        "org.gnome.Shell.Screenshot",
        "/org/gnome/Shell/Screenshot",
        "org.gnome.Shell.Screenshot",
    )
    .await?;

    let directory = capture_directory()?;
    let staging = tempfile::Builder::new()
        .prefix(".shell-")
        .tempdir_in(&directory)?;
    let filename = staging.path().join("screenshot.png");
    let filename_str = filename
        .to_str()
        .context("Screenshot path is not valid UTF-8")?;

    let response = proxy
        .call_method("Screenshot", &(false, false, filename_str))
        .await?;
    let (success, filename_used): (bool, String) = response.body().deserialize()?;

    ensure!(
        success && filename_used == filename_str,
        "GNOME Shell did not save the requested screenshot"
    );
    let managed = import_capture(&filename, &directory).await?;
    Ok(format!(
        "Screenshot taken. File saved to: {}",
        managed.display()
    ))
}

async fn take_interactive_screenshot_shell() -> Result<String> {
    let connection = zbus::Connection::session().await?;
    let proxy = zbus::Proxy::new(
        &connection,
        "org.gnome.Shell.Screenshot",
        "/org/gnome/Shell/Screenshot",
        "org.gnome.Shell.Screenshot",
    )
    .await?;

    let response = proxy.call_method("InteractiveScreenshot", &()).await?;
    let (success, uri): (bool, String) = response.body().deserialize()?;

    if success {
        let managed = import_capture_uri(&uri).await?;
        Ok(format!(
            "Interactive screenshot completed. File saved to: {managed}"
        ))
    } else {
        Err(anyhow::anyhow!("GNOME Shell interactive screenshot failed"))
    }
}

// A negative portal response is final; never capture through another backend
// after the user cancels or permission is refused.
fn fallback_allowed(error: &ashpd::Error) -> bool {
    match error {
        ashpd::Error::Response(_) => false,
        ashpd::Error::Portal(
            ashpd::PortalError::Cancelled(_) | ashpd::PortalError::NotAllowed(_),
        ) => false,
        ashpd::Error::Zbus(zbus::Error::FDO(error))
            if matches!(error.as_ref(), zbus::fdo::Error::AccessDenied(_)) =>
        {
            false
        }
        ashpd::Error::Zbus(zbus::Error::MethodError(name, _, _)) => !matches!(
            name.as_str(),
            "org.freedesktop.DBus.Error.AccessDenied"
                | "org.freedesktop.portal.Error.NotAllowed"
                | "org.freedesktop.portal.Error.Cancelled"
        ),
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use std::{
        collections::HashMap,
        sync::{
            atomic::{AtomicU32, Ordering},
            Arc,
        },
        time::Duration,
    };

    use zbus::{message::Header, Connection, OwnedObjectPath, OwnedVariant};

    use crate::test_support::SessionBus;

    use super::*;

    const DESKTOP: &str = "/org/freedesktop/portal/desktop";

    struct Portal {
        version: u32,
        request_target: Arc<AtomicU32>,
    }

    #[zbus::interface(name = "org.freedesktop.portal.Screenshot")]
    impl Portal {
        #[zbus(property, name = "version")]
        fn version(&self) -> u32 {
            self.version
        }

        #[zbus(property)]
        fn available_targets(&self) -> u32 {
            (AvailableTargets::SCREEN | AvailableTargets::AREA).bits()
        }

        async fn screenshot(
            &self,
            _parent_window: &str,
            options: HashMap<String, OwnedVariant>,
            #[zbus(header)] header: Header<'_>,
            #[zbus(connection)] connection: &Connection,
        ) -> OwnedObjectPath {
            self.request_target.store(
                u32::try_from(&options["target"]).unwrap(),
                Ordering::Relaxed,
            );
            let sender = header.sender().unwrap();
            let component = sender.as_str().trim_start_matches(':').replace('.', "_");
            let token = <&str>::try_from(&options["handle_token"]).unwrap();
            let path = OwnedObjectPath::try_from(format!("{DESKTOP}/request/{component}/{token}"))
                .unwrap();
            let results = HashMap::from([(
                "uri",
                OwnedVariant::try_from(zbus::wire::Variant::from("file:///fixture/area.png"))
                    .unwrap(),
            )]);
            connection
                .emit_signal(
                    Some(sender.as_str()),
                    path.as_str(),
                    "org.freedesktop.portal.Request",
                    "Response",
                    &(0u32, results),
                )
                .await
                .unwrap();
            path
        }
    }

    #[tokio::test]
    async fn targeted_capture_uses_only_advertised_scopes() {
        let bus = SessionBus::start().await;
        let flag = Arc::new(AtomicU32::new(0));
        for version in [2, 3] {
            let portal = bus
                .builder()
                .name("org.freedesktop.portal.Desktop")
                .serve_at(
                    DESKTOP,
                    Portal {
                        version,
                        request_target: flag.clone(),
                    },
                )
                .build()
                .await
                .unwrap();

            let unavailable = if version == 2 {
                ScreenshotTarget::Area
            } else {
                ScreenshotTarget::Window
            };
            let error = tokio::time::timeout(
                Duration::from_secs(5),
                take_targeted_screenshot(bus.client().await, unavailable, false),
            )
            .await
            .unwrap()
            .unwrap_err();
            assert!(error.to_string().contains(if version == 2 {
                "requires version 3"
            } else {
                "unsupported"
            }));
            assert_eq!(flag.load(Ordering::Relaxed), 0);
            if version == 3 {
                let result = tokio::time::timeout(
                    Duration::from_secs(5),
                    take_targeted_screenshot(bus.client().await, ScreenshotTarget::Area, false),
                )
                .await
                .unwrap()
                .unwrap();
                assert!(result.ends_with("file:///fixture/area.png"));
                assert_eq!(flag.load(Ordering::Relaxed), AvailableTargets::AREA.bits());
            }
            portal.close().await.unwrap();
        }
    }

    #[test]
    fn cancellation_and_denial_do_not_fall_back_to_shell_capture() {
        assert!(!fallback_allowed(&ashpd::Error::Response(
            ashpd::desktop::ResponseError::Cancelled
        )));
        assert!(!fallback_allowed(&ashpd::Error::Portal(
            ashpd::PortalError::NotAllowed("fixture denial".into())
        )));
        assert!(!fallback_allowed(&ashpd::Error::Zbus(zbus::Error::FDO(
            Box::new(zbus::fdo::Error::AccessDenied("fixture denial".into()),)
        ))));
        assert!(fallback_allowed(&ashpd::Error::PortalNotFound(
            "org.freedesktop.portal.Screenshot".try_into().unwrap()
        )));
    }
}
