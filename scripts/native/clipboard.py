"""Another application that owns, or reads, the clipboard of the private display."""

import os
import sys

import gi

gi.require_version("Gtk", "3.0")
gi.require_version("Gdk", "3.0")
from gi.repository import Gdk, Gtk  # noqa: E402


def main():
    if os.environ.get("SLOP_NATIVE_INSIDE") != "1":
        sys.exit("clipboard only runs inside the harness sandbox")
    clipboard = Gtk.Clipboard.get(Gdk.SELECTION_CLIPBOARD)
    if sys.argv[1] == "set":
        clipboard.set_text(sys.argv[2], -1)
        print("ready", flush=True)
        Gtk.main()
    else:
        sys.stdout.write(clipboard.wait_for_text() or "")


if __name__ == "__main__":
    main()
