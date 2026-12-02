import Gio from 'gi://Gio';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';

const WORKSPACES_INTERFACE = `
<node>
  <interface name="org.gnome.Shell.Extensions.GnomeMcpWorkspaces1">
    <method name="GetWorkspaceState">
      <arg name="active_index" type="u" direction="out"/>
      <arg name="count" type="u" direction="out"/>
    </method>
    <method name="ListWorkspaces">
      <arg name="workspaces" type="a(ubu)" direction="out"/>
    </method>
    <method name="Search">
      <arg name="query" type="s" direction="in"/>
    </method>
  </interface>
</node>`;

export default class McpWorkspacesExtension extends Extension {
    enable() {
        this._dbus = Gio.DBusExportedObject.wrapJSObject(WORKSPACES_INTERFACE, this);
        this._dbus.export(Gio.DBus.session, '/org/gnome/Shell/Extensions/GnomeMcpWorkspaces1');
    }

    disable() {
        this._dbus?.unexport();
        this._dbus = null;
    }

    GetWorkspaceState() {
        const manager = global.workspace_manager;
        return [manager.get_active_workspace_index(), manager.n_workspaces];
    }

    ListWorkspaces() {
        const manager = global.workspace_manager;
        const active = manager.get_active_workspace_index();
        return Array.from({length: manager.n_workspaces}, (_, index) => [
            index,
            index === active,
            manager.get_workspace_by_index(index).list_windows().length,
        ]);
    }

    Search(query) {
        if (!Main.sessionMode.hasOverview || Main.sessionMode.isLocked)
            throw new Error('GNOME overview is unavailable in this session mode');
        if (!query.trim() || [...query].length > 256 || /\p{Cc}/u.test(query))
            throw new Error('Expected 1 to 256 printable characters');

        Main.overview.focusSearch();
        if (!Main.overview.visibleTarget)
            throw new Error('GNOME overview could not be opened');
        Main.overview.searchEntry.set_text(query);
    }
}
