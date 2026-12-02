# GNOME MCP tool plan

Start with actions a person can describe in one sentence and verify on their
desktop. GNOME services and XDG portals already handle much of the device and
permission work. A local MCP host can translate the user's intent into a narrow
API call and show the result. The existing monitor inspection and application
discovery are good examples. Reuse desktop IDs from discovery when calling an
application or media tool, and avoid requiring the model to parse command output.

## First increment

| Workflow | Proposed interface | Acceptance check |
| --- | --- | --- |
| “How much battery is left?” | Implemented as `get_power_status`. It reads UPower's composite display device and the active and available power profiles when supported. | Verified with battery, no-battery, missing-profile and D-Bus error fixtures and a live UPower and tuned-ppd read. Results omit hardware identifiers. [UPower](https://upower.freedesktop.org/docs/UPower.html) · [Power Profiles](https://upower.pages.freedesktop.org/power-profiles-daemon/gdbus-org.freedesktop.UPower.PowerProfiles.html) |
| “What color is this?” | Implemented as `pick_color`. It calls the Screenshot portal's interactive picker and returns the sRGB value and hex equivalent. | Private-bus fixtures cover selection, dismissal, missing backend and disconnect cleanup. Confirm the dialog in a live GNOME session. [Screenshot portal](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Screenshot.html) |
| “What's on my calendar this afternoon?” | Implemented as opt-in `find_events` with explicit calendar selection, a maximum time range and a result limit. | Evolution fixtures cover selected calendars, limits, empty and partial results, recurring records and a range across a DST boundary. [MCP resources](https://modelcontextprotocol.io/specification/2025-11-25/server/resources) |
| “What tasks are due?” | Implemented as opt-in `find_tasks` with a selected list, status or due range, and a result limit. | Evolution fixtures cover due and status predicates, dated and undated tasks, limits and partial results. The task resource remains available to hosts that present it. [Evolution task queries](https://github.com/GNOME/evolution-data-server/blob/master/src/calendar/libedata-cal/e-cal-backend-sexp.c) |

The stdio transport uses MCP `2026-07-28` and publishes output schemas and
matching `structuredContent` alongside JSON text. Tool annotations describe
side effects, and server configuration and backend permissions control access.
[MCP tools](https://modelcontextprotocol.io/specification/2025-11-25/server/tools) ·
[MCP 2026-07-28](https://modelcontextprotocol.io/specification/2026-07-28)

## Next increments

1. **Targeted screenshots.** Implemented optional `take_screenshot.target`
   for screen, window, area and active window, using Screenshot portal v3
   `AvailableTargets`. Private-bus fixtures cover v2, unavailable scopes and
   the requested capture scope. The local desktop reports v2. Verify the
   dialog and image handling on a v3 desktop with MCP clients. Captures are
   copied to a private cache, where `cleanup_screenshots` can remove them
   explicitly by age or clear the cache.
   [Screenshot portal](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Screenshot.html)
2. **Narrow setting changes.** `set_power_profile` is opt-in and verifies the
   active profile after the write. `set_brightness` is opt-in and targets one
   active connector with Mutter backlight support. Private-bus fixtures cover
   successful writes, permission denial and unavailable targets. This desktop
   advertises the Mutter backlight API. Opt-in `lock_session` uses GNOME's
   current-session lock call, with fixture coverage for acknowledgement,
   denial and missing service.
   [Power Profiles](https://upower.pages.freedesktop.org/power-profiles-daemon/gdbus-org.freedesktop.UPower.PowerProfiles.html) ·
   [Mutter DisplayConfig](https://github.com/GNOME/mutter/blob/gnome-51/data/dbus-interfaces/org.gnome.Mutter.DisplayConfig.xml)
3. **App-owned actions and workspaces.** Use `open_file` for documents,
   opt-in `compose_email` to open an editable draft in the default mail
   application, and opt-in `find_contacts` to search one Evolution address
   book. A temporary GIO handler received the expected draft URI. Contact
   results include names and can include one requested field.
   GNOME restricts window introspection to privileged callers. The separate
   GNOME Shell 51 workspace extension prototypes a typed session-bus method
   for reading the active workspace and workspace count. Its MCP provider is
   opt-in. A headless GNOME Shell 51.1 session verified load, response and
   removal of the D-Bus object on disable.
   The extension also supports `window_management.list_workspaces` and
   the opt-in overview search tool. The opt-in extension controls report
   and change the bundled extension's enabled state.
   [GNOME window introspection discussion](https://discourse.gnome.org/t/unable-to-call-the-remote-getwindows-gnome-method-via-dbus/21201) ·
   [Mutter workspace manager](https://mutter.gnome.org/meta/class.WorkspaceManager.html)
4. **Defer unattended desktop control.** Keep notifications immediate until
   a concrete workflow needs a bounded, cancellable timer. A persistent reminder
   belongs in a desktop reminder service. Revisit input injection only for a
   concrete workflow with a visible, revocable RemoteDesktop portal session.
   Arbitrary shell commands, clipboard reads and credential retrieval are
   outside this expansion.
   [RemoteDesktop portal](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.RemoteDesktop.html)

## Verification before enabling a new tool

- Run isolated D-Bus and stdio fixtures through discovery and invocation. Cover
  missing services, permission errors and empty results. For operations with a
  prompt or session, verify that the server continues reading stdio while the
  operation runs and that cancelling or disconnecting closes the request/session.
  [MCP cancellation](https://modelcontextprotocol.io/specification/2025-11-25/basic/utilities/cancellation) ·
  [Portal request lifecycle](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Request.html)
- CI defines native x86_64 and aarch64 jobs. The reviewed build was exercised
  locally on x86_64. On a GNOME Wayland desktop, confirm the graphical color
  and screenshot workflows with an MCP host. Record host, GNOME and portal
  versions and whether the host shows results, consent and cancellation.
- Inspect what each host sends to its model. A local stdio server can still be
  connected to a cloud model, so resource summaries, screenshot scope and user
  consent are part of the tool's design. Keep credentials, raw records and
  screenshot images out of diagnostics.
