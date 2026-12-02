# Upstream review — 15 November 2026

The fork is rebased onto upstream main `9087049`. Upstream has no open pull
requests. Its merged PRs are retained rather than reimplemented:

- [#3](https://github.com/bilelmoussaoui/gnome-mcp-server/pull/3): client/build documentation.
- [#4](https://github.com/bilelmoussaoui/gnome-mcp-server/pull/4): GNOME Shell screenshot fallback and maximized-state compatibility.
- [#5](https://github.com/bilelmoussaoui/gnome-mcp-server/pull/5): earlier vulnerable dependency updates.
- [#7](https://github.com/bilelmoussaoui/gnome-mcp-server/pull/7): Newelle client documentation.

The November 15 dependency refresh moved to zbus 6.3, ashpd 0.14 and oo7 0.7. The retired
zbus_names/zvariant/zvariant_derive crates disappear from the graph. Rust 1.95
is required by oo7. The lockfile records the resolved graph; Cargo Deny retains
an empty advisory ignore list and no obsolete duplicate-version exemptions.

See the [GNOME MCP tool plan](GNOME_MCP_TOOL_PLAN.md) for implementation order
and client and desktop validation.

## Tools proposal (#6)

[Original proposal](https://github.com/bilelmoussaoui/gnome-mcp-server/issues/6).

| Request | Evaluation and current disposition |
| --- | --- |
| List workspaces | Implemented as `window_management` action `list_workspaces`, reporting indexes, active state and window counts. It uses the existing Shell Eval route and its existing unsafe-mode requirement; the server never enables that mode. |
| Get monitors | Implemented as read-only `get_monitors` using Mutter DisplayConfig.GetCurrentState. Reports connectors/current modes and logical positions/scales/transforms, including mirrors and disabled outputs. Omits hardware serial numbers. No Shell Eval is needed. |
| Non-interactive screenshots | Already supported, including upstream #4's Shell fallback. Portal cancellation or permission refusal is now final; a fallback must not capture after cancellation. Desktop policy can still require interaction. |
| Window/area screenshots | Screenshot portal v3 advertises user-selected window and area targets and an active-window target. Probe availability on the installed backend and preserve the requested scope on cancellation or failure. Arbitrary window IDs and rectangles would need a separate backend contract. |
| Delayed notifications | Needs bounded, cancellable scheduling and a defined outcome when the stdio client disconnects. Current notifications remain immediate; no detached or persistent queue is added. |
| Power profiles/battery/brightness/lock | Separate value/read/action operations are appropriate; they do not fit the existing required boolean `enabled`. Candidate services are power-profiles-daemon, UPower, GNOME SettingsDaemon Power and ScreenSaver. These require their own service/error tests before exposure. |
| Mouse/keyboard/search input | Requires a consented RemoteDesktop session (or a deliberately installed Shell extension), with session lifecycle and cancellation. Shell Eval and external command execution are not substitutes for that consent contract. |
| Pick color | Supported by the interactive Screenshot portal. A future dedicated tool can return RGB without producing a screenshot file. |
| Clean screenshots | Needs an ownership-scoped capture directory and retention rules first. Do not delete arbitrary user screenshots or paths supplied by another process. |
| Ping/enabled state/extension controls | The server already has MCP initialization and configuration-based tool listing. No Shell extension is shipped, so extension enable/disable controls would be inert. |
| Open web URLs | `open_file` dispatches HTTP and HTTPS URLs through GIO's default URI handler, with the existing xdg-open fallback. |

The monitor wire signature is checked against the
[Mutter GNOME 51 interface](https://github.com/GNOME/mutter/blob/gnome-51/data/dbus-interfaces/org.gnome.Mutter.DisplayConfig.xml).
New D-Bus tests use isolated peer connections and invented data, without reading
accounts, modifying a desktop, capturing a screen or accessing a real keyring.

## calcard maintenance (#8)

[Issue #8](https://github.com/bilelmoussaoui/gnome-mcp-server/issues/8) tracks
the end of the independent calcard crate. The later
[Cargo Deny failure](https://github.com/nedrichards/gnome-mcp-server/actions/runs/44340519579/job/134928892002)
also identified both of its date dependencies in the locked graph.
[RUSTSEC-2026-0543](https://rustsec.org/advisories/RUSTSEC-2026-0543) covers chrono
and [RUSTSEC-2026-0555](https://rustsec.org/advisories/RUSTSEC-2026-0555) covers
chrono-tz.

The fork uses [ical_vcard](https://docs.rs/ical_vcard/0.5.0/ical_vcard/)
for content-line parsing and [Jiff](https://docs.rs/jiff/0.2/jiff/) for
timestamps and IANA time zones. The adapter extracts the first matching event
or task, accepts standalone EDS components and components wrapped in VCALENDAR,
and keeps alarm fields out of results. It preserves the exposed JSON field
names, UTC timestamp strings, repeated and structured values, and unfolded
recurrence rule text. It resolves named time zones from local zoneinfo and
returns an empty date field for an unknown zone. Custom VTIMEZONE definitions
and recurrence expansion are outside the adapter's scope. The resource reads
open and close their EDS backend explicitly and send valid S-expression
queries for the calendar range and address-book lookup.

The address-book adapter handles UTF-8 vCards and legacy vCard 2.1 text
with bare type parameters, quoted-printable folding and legacy character
encodings. The permissive 0BSD license allowance applies only to the
quoted-printable decoder. The parser migration removed both date dependencies
without advisory exceptions. The later SDK upgrade reintroduces chrono as a
transitive dependency with a targeted advisory allowance. Debian packaging
still needs the replacement parser packaged or otherwise available to the
packager.
