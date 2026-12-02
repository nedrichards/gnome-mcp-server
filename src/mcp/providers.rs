use super::{
    macros::register_providers, types::RpcError, ResourceProvider, ToolParams, ToolProvider,
};

register_providers! {
    resources: [
        crate::resources::system_info::SystemInfo,
        crate::resources::applications::Applications,
        crate::resources::calendar::Calendar,
        crate::resources::tasks::Tasks,
        crate::resources::contacts::Contacts,
        crate::resources::audio::Audio,
    ],
    tools: [
        crate::tools::notifications::Notifications,
        crate::tools::utility::Ping,
        crate::tools::desktop_input::DesktopInput,
        crate::tools::utility::GetEnabled,
        crate::tools::utility::SetEnabled,
        crate::tools::utility::GnomeSearch,
        crate::tools::monitors::Monitors,
        crate::tools::power_status::PowerStatus,
        crate::tools::power_status::SetPowerProfile,
        crate::tools::brightness::SetBrightness,
        crate::tools::lock_session::LockSession,
        crate::tools::applications::Applications,
        crate::tools::open_file::OpenFile,
        crate::tools::compose_email::ComposeEmail,
        crate::tools::wallpaper::Wallpaper,
        crate::tools::audio::Volume,
        crate::tools::audio::Media,
        crate::tools::quick_settings::QuickSettings,
        crate::tools::screenshot::Screenshot,
        crate::tools::screenshot_store::CleanupScreenshots,
        crate::tools::pick_color::PickColor,
        crate::tools::find_events::FindEvents,
        crate::tools::find_contacts::FindContacts,
        crate::tools::find_tasks::FindTasks,
        crate::tools::window_management::WindowManagement,
        crate::tools::workspace_state::WorkspaceState,
        crate::tools::keyring::Keyring,
    ]
}
