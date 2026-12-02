use std::{
    fs::{self, DirBuilder},
    io::ErrorKind,
    os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime},
};

use anyhow::{ensure, Context, Result};
use gio::prelude::FileExt;
use rmcp::model::{JsonObject, ToolAnnotations};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tempfile::Builder;
use tokio::io::AsyncWriteExt;

use crate::mcp::{output_schema, ToolParams, ToolProvider};

pub(super) fn capture_directory() -> Result<PathBuf> {
    let path = gio::glib::user_cache_dir().join("gnome-mcp-screenshots");
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&path)?;
    check_directory(&path)?;
    Ok(path)
}

fn check_directory(path: &Path) -> Result<()> {
    let info = fs::symlink_metadata(path)?;
    ensure!(
        info.is_dir()
            && info.uid() == rustix::process::geteuid().as_raw()
            && info.permissions().mode() & 0o077 == 0,
        "The GNOME MCP screenshot directory must be a private directory owned by the current user"
    );
    Ok(())
}

pub(super) async fn import_capture(source: &Path, directory: &Path) -> Result<PathBuf> {
    let source_fd = rustix::fs::open(
        source,
        rustix::fs::OFlags::RDONLY | rustix::fs::OFlags::NONBLOCK | rustix::fs::OFlags::CLOEXEC,
        rustix::fs::Mode::empty(),
    )
    .context("Open the screenshot supplied by the desktop")?;
    let source_file = fs::File::from(source_fd);
    ensure!(
        source_file.metadata()?.is_file(),
        "The screenshot must be a regular file"
    );

    let staged = Builder::new()
        .prefix(".pending-")
        .rand_bytes(16)
        .tempfile_in(directory)?;
    let mut input = tokio::fs::File::from_std(source_file);
    let mut output = tokio::fs::File::from_std(staged.reopen()?);
    ensure!(
        tokio::io::copy(&mut input, &mut output).await? > 0,
        "The desktop returned an empty screenshot"
    );
    output.flush().await?;

    let extension = source.extension().and_then(|extension| extension.to_str());
    let extension = match extension.map(str::to_ascii_lowercase).as_deref() {
        Some("jpg" | "jpeg") => ".jpg",
        Some("webp") => ".webp",
        Some("png") => ".png",
        _ => "",
    };
    let staged_name = staged
        .path()
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_prefix(".pending-"))
        .context("Invalid generated screenshot name")?;
    let path = directory.join(format!("capture-{staged_name}{extension}"));
    staged.persist_noclobber(&path)?;
    Ok(path)
}

pub(super) async fn import_capture_uri(uri: &str) -> Result<String> {
    let source = gio::File::for_uri(uri)
        .path()
        .context("The desktop did not return a local screenshot file")?;
    let managed = import_capture(&source, &capture_directory()?).await?;
    Ok(gio::File::for_path(managed).uri().to_string())
}

#[derive(Default)]
pub struct CleanupScreenshots;

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CleanupParams {
    /// Minimum age in seconds. Defaults to zero, which clears all managed captures.
    #[serde(default)]
    older_than_seconds: u64,
}

impl ToolParams for CleanupParams {
    fn input_schema() -> Value {
        serde_json::to_value(schemars::schema_for!(Self)).expect("serializable tool schema")
    }

    fn extract_params(arguments: &Value) -> Result<Self> {
        Ok(serde_json::from_value(arguments.clone())?)
    }
}

#[derive(JsonSchema, Serialize)]
struct CleanupResult {
    deleted: u64,
    failed: u64,
}

impl ToolProvider for CleanupScreenshots {
    const NAME: &'static str = "cleanup_screenshots";
    const DESCRIPTION: &'static str =
        "Delete locally managed copies of screenshots created by this server.";
    type Params = CleanupParams;

    fn output_schema() -> Option<Arc<JsonObject>> {
        Some(output_schema::<CleanupResult>())
    }

    fn annotations() -> Option<ToolAnnotations> {
        Some(ToolAnnotations::from_raw(
            None,
            Some(false),
            Some(true),
            Some(true),
            Some(false),
        ))
    }

    async fn execute_with_params(&self, params: Self::Params) -> Result<Value> {
        let result = clean_captures(
            &capture_directory()?,
            Duration::from_secs(params.older_than_seconds),
        )?;
        Ok(Self::success_response(json!(result)))
    }
}

fn is_managed_name(name: &str) -> bool {
    let Some(name) = name.strip_prefix("capture-") else {
        return false;
    };
    let (token, suffix) = name.split_once('.').unwrap_or((name, ""));
    token.len() == 16
        && token.bytes().all(|byte| byte.is_ascii_alphanumeric())
        && matches!(suffix, "" | "png" | "jpg" | "webp")
}

fn clean_captures(directory: &Path, minimum_age: Duration) -> Result<CleanupResult> {
    check_directory(directory)?;
    let now = SystemTime::now();
    let mut result = CleanupResult {
        deleted: 0,
        failed: 0,
    };
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        if !entry.file_name().to_str().is_some_and(is_managed_name) {
            continue;
        }
        let path = entry.path();
        let removed: std::io::Result<bool> = (|| {
            let metadata = fs::symlink_metadata(&path)?;
            if !metadata.is_file() || metadata.uid() != rustix::process::geteuid().as_raw() {
                return Ok(false);
            }
            if !minimum_age.is_zero()
                && now.duration_since(metadata.modified()?).unwrap_or_default() < minimum_age
            {
                return Ok(false);
            }
            fs::remove_file(&path)?;
            Ok(true)
        })();
        match removed {
            Ok(true) => result.deleted += 1,
            Ok(false) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(_) => result.failed += 1,
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn cleanup_only_deletes_published_managed_copies() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("captures");
        DirBuilder::new().mode(0o700).create(&directory).unwrap();
        let source = root.path().join("unmanaged.png");
        fs::write(&source, b"fixture screenshot").unwrap();
        let managed = import_capture(&source, &directory).await.unwrap();
        assert_eq!(fs::read(&managed).unwrap(), b"fixture screenshot");
        assert_eq!(
            fs::metadata(&managed).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let link = directory.join("capture-AbCdEf1234567890.png");
        std::os::unix::fs::symlink(&source, &link).unwrap();
        assert_eq!(
            clean_captures(&directory, Duration::from_secs(60))
                .unwrap()
                .deleted,
            0
        );
        assert_eq!(
            clean_captures(&directory, Duration::ZERO).unwrap().deleted,
            1
        );
        assert!(!managed.exists());
        assert!(link.is_symlink());
        assert!(source.exists());
        assert!(clean_captures(&link, Duration::ZERO).is_err());
    }
}
