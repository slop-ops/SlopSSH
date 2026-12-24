"""A stand-in for the tray of a desktop, on the harness's private bus only.

It accepts indicator registrations and says that a host shows them, which is all
the application asks before it hides to the tray instead of quitting.
"""

import os
import sys

from gi.repository import Gio, GLib

XML = """<node><interface name="org.kde.StatusNotifierWatcher">
  <method name="RegisterStatusNotifierItem"><arg type="s" direction="in"/></method>
  <method name="RegisterStatusNotifierHost"><arg type="s" direction="in"/></method>
  <property name="RegisteredStatusNotifierItems" type="as" access="read"/>
  <property name="IsStatusNotifierHostRegistered" type="b" access="read"/>
  <property name="ProtocolVersion" type="i" access="read"/>
</interface></node>"""

items = []


def method(bus, sender, path, interface, name, parameters, invocation):
    if name == "RegisterStatusNotifierItem":
        items.append(parameters.unpack()[0])
        print(f"registered {sender} {items[-1]}", flush=True)
    invocation.return_value(None)


def get(bus, sender, path, interface, name):
    return {
        "RegisteredStatusNotifierItems": GLib.Variant("as", items),
        "IsStatusNotifierHostRegistered": GLib.Variant("b", True),
        "ProtocolVersion": GLib.Variant("i", 0),
    }[name]


def main():
    if os.environ.get("SLOP_NATIVE_INSIDE") != "1":
        sys.exit("fake_tray only runs inside the harness sandbox")
    bus = Gio.bus_get_sync(Gio.BusType.SESSION)
    info = Gio.DBusNodeInfo.new_for_xml(XML).interfaces[0]
    bus.register_object("/StatusNotifierWatcher", info, method, get, None)
    Gio.bus_own_name_on_connection(
        bus, "org.kde.StatusNotifierWatcher", Gio.BusNameOwnerFlags.NONE,
        lambda *_: print("ready", flush=True), lambda *_: sys.exit("name taken"))
    GLib.MainLoop().run()


if __name__ == "__main__":
    main()
