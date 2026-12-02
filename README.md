# GNOME MCP Server

Grant the AI octopus access to a portion of your desktop with a Model Context Protocol (MCP) server for the GNOME desktop.

## Installation

Rust 1.95 or newer and the GIO development files are required. Calendar
time zones are resolved using the system's zoneinfo data.

To build and install the MCP server to your system:

```bash
cargo install --locked --path .
```

The resulting binary will typically be under `~/.cargo/bin/gnome-mcp-server`.

## Usage

To use this MCP server, you need to configure an MCP client. The configuration varies slightly from client to client, but this is the information that you will need:
- Transport: `stdio`
- Command: `gnome-mcp-server` (assuming `~/.cargo/bin` is in your PATH)
- Args: `[]` (empty list)

Stdout is reserved exclusively for JSON-RPC messages. Startup logs and diagnostics
go to stderr; portal registration is best-effort and does not prevent startup.

The server uses MCP `2026-07-28` over stdio. Tools with an output schema
return structured results alongside the JSON text.

## Clients

The following is a list of general-purpose MCP clients known to work on Linux (in alphabetical order):

| Name | Description | Open Source | Local LLM Support | Documentation |
|------|-------------|-------------|-------------------|---------------|
| [goose](https://github.com/block/goose) | AI agent by Block (creators of Square) | ✅ | ✅ | [Docs](https://block.github.io/goose/docs/getting-started/using-extensions) |
| [LM Studio](https://lmstudio.ai/) | Desktop app for running local LLMs | ❌ | ✅ | [Docs](https://lmstudio.ai/docs/app/plugins/mcp) |
| [Newelle](https://github.com/qwersyk/Newelle) | AI Assistant for Linux | ✅ | ✅ | [Docs](https://github.com/qwersyk/Newelle/wiki/Desktop-Automation#gnome) |
| [Speed of Light](https://github.com/zugaldia/speedoflight) | Native GNOME MCP client | ✅ | ✅ | [Docs](https://github.com/zugaldia/speedoflight/blob/main/README.md) |

> **Know of other MCP clients that work on Linux?** Please submit a PR to add them to this table.

Coding-specific agents like Claude Code, OpenAI Codex, Gemini CLI, VS Code Copilot, or Cursor also support MCP, but they typically rely on cloud models and have limited or no support for on-device LLMs.

For additional MCP clients, see [this section](https://modelcontextprotocol.io/clients) in the official documentation.

## Configuration

Tools marked opt-in below require explicit enablement. When a configuration
file supplies a `tools` object, that object selects the available tools.

### Config File Location
- `./gnome-mcp-config.json` (current directory)
- `~/.config/gnome-mcp/config.json` (user config)
- `/etc/gnome-mcp/config.json` (system config)

### Resources

#### Calendar
```json
"calendar": {
  "days_ahead": 30,    // Days to look ahead (default: 30)
  "days_behind": 0     // Days to look behind (default: 0)
}
```

#### Tasks
```json
"tasks": {
  "include_completed": true,   // Include completed tasks (default: true)
  "include_cancelled": false,  // Include cancelled tasks (default: false)
  "due_within_days": 0        // Filter by due date, 0 = all (default: 0)
}
```

#### Contacts
```json
"contacts": {
  "email_only": false         // Include only contacts with emails (default: false)
}
```

### Tools

#### `send_notification`
- **summary** (string, required): Notification title
- **body** (string, required): Notification content
- **delay_seconds** (integer, optional): Wait 0 to 300 seconds before sending.
  The call completes after the portal acknowledges the notification. Cancel the
  call or close the MCP connection to discard a pending notification.

#### `ping`

Takes an empty argument object and returns the running server's version. Enable
with `"ping": {}` when selecting tools in a configuration file.

#### `launch_application`
- **app_name** (string, required): Application name or executable

#### `open_file`
- **path** (string, required): File path or URL

#### `compose_email`

Enable with `"compose_email": {}` in the tools configuration. Pass one plain
email address as `to`, with optional `subject` and `body`. The tool opens an
editable draft in the default mail application for the user to review and send.

#### `set_wallpaper`
- **image_path** (string, required): Full path to image file
- Supported formats: JPG, JPEG, PNG

#### `set_volume`
- **volume** (number, optional): Volume level 0-100
- **mute** (boolean, optional): Mute/unmute
- **relative** (boolean, optional): Relative change if true
- **direction** (string, optional): "up" or "down" for default step

Config:
```json
"audio": {
  "volume_step": 10    // Default step size (default: 10)
}
```

#### `media_control`
- **action** (string, required): play, pause, play_pause, stop, next, previous
- **player** (string, optional): Specific player name (default: active player)

#### `quick_settings`
- **setting** (string, required): wifi, bluetooth, airplane_mode, night_light, do_not_disturb, dark_style
- **enabled** (boolean, required): Enable/disable state

#### `get_monitors`

Read-only discovery of connected outputs, current modes and logical desktop
positions/scales. Takes an empty argument object. Enable with `"monitors": {}` in
the tools configuration. Does not require Shell unsafe mode and omits device
serial numbers.

#### `get_power_status`

Reads the combined battery or UPS status from UPower and the current and
available power profiles when supported. Takes an empty argument object.
Enable with `"power_status": {}` in the tools configuration.

The result includes `on_battery` and a `battery` object with percentage,
state and time estimates when available. `battery` is null on systems with
no battery status. `power_profiles` is null when the profile service is
unavailable. If that service fails, the result still includes the battery
data and reports the failure in `power_profiles_error`.

#### `set_power_profile`

Enable with `"set_power_profile": {}` in the tools configuration. Pass a
`profile` of `power-saver`, `balanced` or `performance` as advertised by
`get_power_status`. The tool returns the previous and verified active profiles
and whether it changed the setting. The power profile service enforces write
permissions.

#### `set_brightness`

Enable with `"set_brightness": {}` in the tools configuration. Pass an
active display's `connector` from `get_monitors` and an integer `percent`
from 0 to 100. The percentage maps to the display's usable backlight range.
The result includes the previous and observed percentages. The display must
offer backlight control through Mutter.

#### `lock_session`

Enable with `"lock_session": {}` in the tools configuration. The tool takes
an empty argument object and asks GNOME to lock the current graphical session.
It reports whether GNOME acknowledged the request. Unlock from the lock screen
to resume using the desktop.

#### `pick_color`

Opens the desktop portal's color picker. Select a pixel to receive its
RGB channels in both 0–255 and normalized form, plus a hex code such as `#0080FF`. Dismissing the
picker returns a cancellation. Takes an empty argument object. Enable with
`"pick_color": {}` in the tools configuration.

#### `find_events`

Enable with `"find_events": {}` in the tools configuration. Select a calendar
by exact display name or UID, or use `*` to explicitly search all enabled
calendars. Provide `start` and `end` as RFC 3339 timestamps in whole seconds
with UTC offsets. The range can span up to 31 days. The result limit defaults
to 20 and accepts values from 1 to 100.

Results include the summary, calendar, start and end times, location and
recurrence rule when available. For recurring series, Evolution matches the
range and the tool returns the series record with its original start time.
The response reports truncation, failed calendars and unreadable records.

#### `find_contacts`

Enable with `"find_contacts": {}` in the tools configuration. Pass the exact
`address_book` name or UID and a `query` that matches part of a contact's
name or email. Results contain names by default. Set `detail` to `email` or
`phone` to include the corresponding field for the matches. The `limit`
defaults to 20 and accepts values from 1 to 100.

#### `find_tasks`

Enable with `"find_tasks": {}` in the tools configuration. Set `task_list`
to an exact name or UID, or `*` to search all enabled task lists. Supply a
`status` of `open`, `completed`, `cancelled` or `all`, a due range, or both.
Give both `due_start` and `due_end` as RFC 3339 timestamps in whole seconds
with UTC offsets. A due range can span up to 31 days and defaults to open
tasks. The result limit defaults to 20 and accepts values from 1 to 100.
The response includes truncation, failed lists and unreadable records.

#### `take_screenshot`
- **interactive** (boolean, optional): Show selection dialog. Cancellation or
  permission refusal does not fall back to another capture backend.
- **target** (string, optional): `screen`, `window`, `area`, or `active_window`.
  Window and area ask the user to select the target. An explicit target
  requires Screenshot portal v3 and support from the current backend.

Config:
```json
"screenshot": {
  "interactive": false    // Default interactive mode (default: false)
}
```

The returned URI or path points to a private copy in
`${XDG_CACHE_HOME:-~/.cache}/gnome-mcp-screenshots`. The capture source stays
where the desktop saved it.

#### `cleanup_screenshots`

Deletes the managed copies and reports the number deleted and the number
that could not be deleted. Set `older_than_seconds` to keep newer copies.
The default clears all copies in the server's screenshot cache. The tool is
enabled through the same `screenshot` configuration entry as `take_screenshot`.

#### `desktop_input`

Enable with `"desktop_input": {}`. Call with `action: "start"` and set
`pointer`, `keyboard`, or both to `true`. Approve access in the desktop
portal dialog, then check which devices were granted. A session lasts up
to 60 seconds. Use `status` to check it and `stop` to release it. The desktop
can revoke access, and closing the MCP connection ends the session.

| Action | Arguments |
| --- | --- |
| `mouse_move` | Relative logical-pixel offsets `dx` and `dy` |
| `mouse_click`, `mouse_double_click`, `mouse_down`, `mouse_up` | `button` of `left`, `right`, or `middle` |
| `mouse_drag` | `button`, `dx`, and `dy` |
| `mouse_scroll` | Optional `horizontal` and `vertical` steps. Positive values move right and down. |
| `key_press` | `key` as a character, a name such as `Return` or `Left`, or a numeric X11 keysym |
| `key_combo` | `key` and an array of `modifiers` chosen from `ctrl`, `alt`, `shift`, and `super` |
| `type_text` | Up to 256 printable characters in `text`. Input goes to the focused surface. |

#### `get_workspace_state`

This optional GNOME Shell 51 extension reports the zero-based active
workspace index and total workspace count. Package the extension from
`shell-extension/gnome-mcp-workspaces@nedrichards.github.io` with
`gnome-extensions pack`, then install and enable it through GNOME Extensions.
Add `"get_workspace_state": {}` to the server's tools configuration.

#### `gnome_search`

Enable with `"gnome_search": {}` and enable the GNOME MCP Workspaces
extension. Pass a `query` to open the GNOME overview with the search text
filled in and leave the results onscreen for the user.

#### `get_enabled` and `set_enabled`

Enable with `"extension_controls": {}`. These tools report whether the
bundled GNOME MCP Workspaces extension is installed, enabled and active.
Pass `enabled` as a boolean to `set_enabled` to change its state. Install
the extension through GNOME Extensions before enabling it through the tool.

#### `window_management`
- **action** (string, required): list, list_workspaces, focus, close, minimize, maximize, switch_workspace, move_to_workspace, get_geometry, set_geometry, set_position, set_size, snap
- **window_id** (string, optional): Window ID for window-specific actions
- **workspace** (integer, optional): Workspace number (0-indexed)
- **x** (integer, optional): X coordinate
- **y** (integer, optional): Y coordinate
- **width** (integer, optional): Width in pixels
- **height** (integer, optional): Height in pixels
- **position** (string, optional): "left" or "right" for snap action

With GNOME MCP Workspaces enabled, `list_workspaces` can run through the
extension. The remaining actions use GNOME Shell's existing unsafe-mode API.

#### `keyring`
- **action** (string, required): store, retrieve, delete
- **label** (string, optional): Human-readable label for the secret (required for store action)
- **secret** (string, optional): The secret value to store (required for store action)
- **attributes** (string, optional): JSON object of key-value attributes for categorizing/searching secrets (e.g., `{"application": "myapp", "username": "user"}`)

**Examples**:
```json
// Store a secret
{"action": "store", "label": "GitHub Token", "secret": "ghp_xxx", "attributes": "{\"service\": \"github\", \"user\": \"myuser\"}"}

// Retrieve by service
{"action": "retrieve", "attributes": "{\"service\": \"github\"}"}

// Delete by user
{"action": "delete", "attributes": "{\"user\": \"myuser\"}"}
```

### Tool/Resource Enabling
- Include config section to enable: `"calendar": {}`
- Omit section to disable
- Empty objects use defaults

See `gnome-mcp-config.example.json` for a complete example.

---

*Co-authored by Claude*

For hosted checks and artifacts, see [continuous integration](docs/CI.md).
The [upstream issue and PR review](docs/UPSTREAM_REVIEW.md) records implemented
features and the evaluation of the remaining requests.

The [GNOME MCP tool plan](docs/GNOME_MCP_TOOL_PLAN.md) covers which desktop
workflows to add next and how to validate them on GNOME and in MCP clients.
