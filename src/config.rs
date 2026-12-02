use std::{
    path::{Path, PathBuf},
    sync::LazyLock,
};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::mcp::{ResourceProvider, ToolProvider};

// Resource-specific configuration structs
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalendarConfig {
    /// Number of days to look ahead for events
    #[serde(default)]
    pub days_ahead: u32,
    /// Number of days to look behind for events
    #[serde(default)]
    pub days_behind: u32,
}

impl Default for CalendarConfig {
    fn default() -> Self {
        Self {
            days_ahead: 30,
            days_behind: 0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TasksConfig {
    /// Include completed tasks in results
    #[serde(default)]
    pub include_completed: bool,
    /// Include cancelled tasks in results
    #[serde(default)]
    pub include_cancelled: bool,
    /// Only show tasks due within X days (0 = all tasks)
    #[serde(default)]
    pub due_within_days: u32,
}

impl Default for TasksConfig {
    fn default() -> Self {
        Self {
            include_completed: true,
            include_cancelled: false,
            due_within_days: 0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ContactsConfig {
    /// Include only contacts with email addresses
    #[serde(default)]
    pub email_only: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SystemInfoConfig {}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ApplicationsResourceConfig {}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AudioResourceConfig {}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct NotificationsConfig {}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ApplicationsToolConfig {}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct OpenFileConfig {}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct WallpaperConfig {}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioToolConfig {
    /// Default volume step for relative changes
    #[serde(default)]
    pub volume_step: u32,
}

impl Default for AudioToolConfig {
    fn default() -> Self {
        Self { volume_step: 10 }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct QuickSettingsConfig {}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MonitorsConfig {}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PickColorConfig {}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct FindEventsConfig {}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct FindContactsConfig {}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ComposeEmailConfig {}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct FindTasksConfig {}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PowerStatusConfig {}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SetPowerProfileConfig {}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SetBrightnessConfig {}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LockSessionConfig {}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ScreenshotConfig {
    /// Show interactive dialog by default
    #[serde(default)]
    pub interactive: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct WindowManagementConfig {}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct WorkspaceStateConfig {}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct KeyringConfig {}

// Container structs
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResourcesConfig {
    pub system_info: Option<SystemInfoConfig>,
    pub applications: Option<ApplicationsResourceConfig>,
    pub calendar: Option<CalendarConfig>,
    pub tasks: Option<TasksConfig>,
    pub contacts: Option<ContactsConfig>,
    pub audio: Option<AudioResourceConfig>,
}

impl Default for ResourcesConfig {
    fn default() -> Self {
        Self {
            system_info: Some(SystemInfoConfig::default()),
            applications: Some(ApplicationsResourceConfig::default()),
            calendar: Some(CalendarConfig::default()),
            tasks: Some(TasksConfig::default()),
            contacts: Some(ContactsConfig::default()),
            audio: Some(AudioResourceConfig::default()),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolsConfig {
    pub notifications: Option<NotificationsConfig>,
    pub ping: Option<EmptyToolConfig>,
    pub desktop_input: Option<EmptyToolConfig>,
    pub extension_controls: Option<EmptyToolConfig>,
    pub gnome_search: Option<EmptyToolConfig>,
    pub applications: Option<ApplicationsToolConfig>,
    pub open_file: Option<OpenFileConfig>,
    pub compose_email: Option<ComposeEmailConfig>,
    pub wallpaper: Option<WallpaperConfig>,
    pub audio: Option<AudioToolConfig>,
    pub quick_settings: Option<QuickSettingsConfig>,
    pub monitors: Option<MonitorsConfig>,
    pub pick_color: Option<PickColorConfig>,
    pub find_events: Option<FindEventsConfig>,
    pub find_contacts: Option<FindContactsConfig>,
    pub find_tasks: Option<FindTasksConfig>,
    pub power_status: Option<PowerStatusConfig>,
    pub set_power_profile: Option<SetPowerProfileConfig>,
    pub set_brightness: Option<SetBrightnessConfig>,
    pub lock_session: Option<LockSessionConfig>,
    pub screenshot: Option<ScreenshotConfig>,
    pub window_management: Option<WindowManagementConfig>,
    pub get_workspace_state: Option<WorkspaceStateConfig>,
    pub keyring: Option<KeyringConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct EmptyToolConfig {}

impl Default for ToolsConfig {
    fn default() -> Self {
        Self {
            notifications: Some(NotificationsConfig::default()),
            ping: Some(EmptyToolConfig::default()),
            desktop_input: None,
            extension_controls: None,
            gnome_search: None,
            applications: Some(ApplicationsToolConfig::default()),
            open_file: Some(OpenFileConfig::default()),
            compose_email: None,
            wallpaper: Some(WallpaperConfig::default()),
            audio: Some(AudioToolConfig::default()),
            quick_settings: Some(QuickSettingsConfig::default()),
            monitors: Some(MonitorsConfig::default()),
            pick_color: Some(PickColorConfig::default()),
            find_events: None,
            find_contacts: None,
            find_tasks: None,
            power_status: Some(PowerStatusConfig::default()),
            set_power_profile: None,
            set_brightness: None,
            lock_session: None,
            screenshot: Some(ScreenshotConfig::default()),
            window_management: Some(WindowManagementConfig::default()),
            get_workspace_state: None,
            keyring: Some(KeyringConfig::default()),
        }
    }
}

// Main configuration struct
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Config {
    #[serde(default)]
    pub resources: ResourcesConfig,
    #[serde(default)]
    pub tools: ToolsConfig,
}

impl Config {
    pub fn load_from_file<P: AsRef<Path>>(path: P) -> Result<Self> {
        let content = std::fs::read_to_string(path.as_ref())
            .with_context(|| format!("Failed to read config file: {}", path.as_ref().display()))?;

        let config: Config = serde_json::from_str(&content)
            .with_context(|| "Failed to parse config file as JSON")?;

        Ok(config)
    }

    pub fn load_default() -> Result<Self> {
        let mut config_paths = Vec::new();

        // Current directory
        config_paths.push(PathBuf::from("./gnome-mcp-config.json"));

        // User config directory
        config_paths.push(gio::glib::user_config_dir().join("gnome-mcp/config.json"));

        // System config directories
        for system_config_dir in gio::glib::system_config_dirs() {
            config_paths.push(system_config_dir.join("gnome-mcp/config.json"));
        }

        for path in &config_paths {
            if path.exists() {
                return Self::load_from_file(path);
            }
        }

        // No config file found, use defaults
        Ok(Config::default())
    }

    // Resource enablement checks
    pub fn is_resource_enabled<T: ResourceProvider>(&self) -> bool {
        match T::NAME {
            crate::resources::system_info::SystemInfo::NAME => self.resources.system_info.is_some(),
            crate::resources::applications::Applications::NAME => {
                self.resources.applications.is_some()
            }
            crate::resources::calendar::Calendar::NAME => self.resources.calendar.is_some(),
            crate::resources::tasks::Tasks::NAME => self.resources.tasks.is_some(),
            crate::resources::contacts::Contacts::NAME => self.resources.contacts.is_some(),
            crate::resources::audio::Audio::NAME => self.resources.audio.is_some(),
            _ => true, // Unknown resources are enabled by default
        }
    }

    pub fn is_tool_enabled<T: ToolProvider>(&self) -> bool {
        match T::NAME {
            crate::tools::notifications::Notifications::NAME => self.tools.notifications.is_some(),
            crate::tools::utility::Ping::NAME => self.tools.ping.is_some(),
            crate::tools::desktop_input::DesktopInput::NAME => self.tools.desktop_input.is_some(),
            crate::tools::utility::GetEnabled::NAME | crate::tools::utility::SetEnabled::NAME => {
                self.tools.extension_controls.is_some()
            }
            crate::tools::utility::GnomeSearch::NAME => self.tools.gnome_search.is_some(),
            crate::tools::applications::Applications::NAME => self.tools.applications.is_some(),
            crate::tools::open_file::OpenFile::NAME => self.tools.open_file.is_some(),
            crate::tools::compose_email::ComposeEmail::NAME => self.tools.compose_email.is_some(),
            crate::tools::wallpaper::Wallpaper::NAME => self.tools.wallpaper.is_some(),
            crate::tools::audio::Volume::NAME | crate::tools::audio::Media::NAME => {
                self.tools.audio.is_some()
            }
            crate::tools::monitors::Monitors::NAME => self.tools.monitors.is_some(),
            crate::tools::pick_color::PickColor::NAME => self.tools.pick_color.is_some(),
            crate::tools::find_events::FindEvents::NAME => self.tools.find_events.is_some(),
            crate::tools::find_contacts::FindContacts::NAME => self.tools.find_contacts.is_some(),
            crate::tools::find_tasks::FindTasks::NAME => self.tools.find_tasks.is_some(),
            crate::tools::power_status::PowerStatus::NAME => self.tools.power_status.is_some(),
            crate::tools::power_status::SetPowerProfile::NAME => {
                self.tools.set_power_profile.is_some()
            }
            crate::tools::brightness::SetBrightness::NAME => self.tools.set_brightness.is_some(),
            crate::tools::lock_session::LockSession::NAME => self.tools.lock_session.is_some(),
            crate::tools::quick_settings::QuickSettings::NAME => {
                self.tools.quick_settings.is_some()
            }
            crate::tools::screenshot::Screenshot::NAME
            | crate::tools::screenshot_store::CleanupScreenshots::NAME => {
                self.tools.screenshot.is_some()
            }
            crate::tools::window_management::WindowManagement::NAME => {
                self.tools.window_management.is_some()
            }
            crate::tools::workspace_state::WorkspaceState::NAME => {
                self.tools.get_workspace_state.is_some()
            }
            crate::tools::keyring::Keyring::NAME => self.tools.keyring.is_some(),
            _ => true, // Unknown tools are enabled by default
        }
    }

    // Configuration getters with defaults
    pub fn get_calendar_config(&self) -> CalendarConfig {
        self.resources.calendar.clone().unwrap_or_default()
    }

    pub fn get_tasks_config(&self) -> TasksConfig {
        self.resources.tasks.clone().unwrap_or_default()
    }

    pub fn get_contacts_config(&self) -> ContactsConfig {
        self.resources.contacts.clone().unwrap_or_default()
    }

    pub fn get_audio_tool_config(&self) -> AudioToolConfig {
        self.tools.audio.clone().unwrap_or_default()
    }

    pub fn get_screenshot_config(&self) -> ScreenshotConfig {
        self.tools.screenshot.clone().unwrap_or_default()
    }
}

// Global config instance
pub static CONFIG: LazyLock<Config> = LazyLock::new(|| Config::load_default().unwrap_or_default());

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monitor_discovery_respects_tool_configuration() {
        let mut config = Config::default();
        assert!(config.is_tool_enabled::<crate::tools::monitors::Monitors>());
        config.tools.monitors = None;
        assert!(!config.is_tool_enabled::<crate::tools::monitors::Monitors>());
    }

    #[test]
    fn power_status_respects_tool_configuration() {
        type PowerStatus = crate::tools::power_status::PowerStatus;
        assert!(Config::default().is_tool_enabled::<PowerStatus>());
        let config: Config = serde_json::from_str(r#"{"tools":{"monitors":{}}}"#).unwrap();
        assert!(!config.is_tool_enabled::<PowerStatus>());
        let config: Config = serde_json::from_str(r#"{"tools":{"power_status":{}}}"#).unwrap();
        assert!(config.is_tool_enabled::<PowerStatus>());
    }

    #[test]
    fn test_resource_enabled_default() {
        let config = Config::default();
        // All resources should be enabled by default (no config file = everything
        // enabled)
        assert!(config.is_resource_enabled::<crate::resources::calendar::Calendar>());
        assert!(config.is_resource_enabled::<crate::resources::tasks::Tasks>());
        assert!(config.is_resource_enabled::<crate::resources::system_info::SystemInfo>());
    }

    #[test]
    fn test_example_config_file_is_parseable() {
        let example_config = include_str!("../gnome-mcp-config.example.json");
        let config: Config = serde_json::from_str(example_config).unwrap();

        // Verify the example config enables specific resources and tools
        assert!(config.is_resource_enabled::<crate::resources::calendar::Calendar>());
        assert!(config.is_resource_enabled::<crate::resources::tasks::Tasks>());
        assert!(!config.is_resource_enabled::<crate::resources::system_info::SystemInfo>());

        assert!(config.is_tool_enabled::<crate::tools::notifications::Notifications>());
        assert!(config.is_tool_enabled::<crate::tools::pick_color::PickColor>());
        assert!(config.is_tool_enabled::<crate::tools::find_events::FindEvents>());
        assert!(!Config::default().is_tool_enabled::<crate::tools::find_events::FindEvents>());
        assert!(config.is_tool_enabled::<crate::tools::audio::Volume>());
        assert!(!config.is_tool_enabled::<crate::tools::wallpaper::Wallpaper>());

        // Verify custom config values
        let calendar_config = config.get_calendar_config();
        assert_eq!(calendar_config.days_ahead, 60);
        assert_eq!(calendar_config.days_behind, 7);
    }

    #[test]
    fn test_config_parsing() {
        let json = r#"{
            "resources": {
                "calendar": {
                    "days_ahead": 60,
                    "days_behind": 7
                },
                "tasks": {
                    "include_completed": false
                }
            },
            "tools": {
                "notifications": {
                }
            }
        }"#;

        let config: Config = serde_json::from_str(json).unwrap();

        assert!(config.is_resource_enabled::<crate::resources::calendar::Calendar>());
        assert!(config.is_resource_enabled::<crate::resources::tasks::Tasks>());
        assert!(!config.is_resource_enabled::<crate::resources::audio::Audio>());

        let calendar_config = config.get_calendar_config();
        assert_eq!(calendar_config.days_ahead, 60);
        assert_eq!(calendar_config.days_behind, 7);

        let tasks_config = config.get_tasks_config();
        assert!(!tasks_config.include_completed);
        assert!(!tasks_config.include_cancelled);
    }
}
