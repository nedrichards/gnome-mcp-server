import Gio from 'gi://Gio';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';

const WORKSPACES_INTERFACE = `
<node>
  <interface name="org.gnome.Shell.Extensions.GnomeMcpWorkspaces1">
    <method name="GetWorkspaceState">
      <arg name="active_index" type="u" direction="out"/>
      <arg name="count" type="u" direction="out"/>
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
}
