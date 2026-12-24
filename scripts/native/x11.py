"""The few X11 calls the harness needs, through ctypes, so it needs no X tools.

Only ever used on the private Xvfb display: everything here injects input or
reads the screen.
"""

import ctypes as C
import ctypes.util
import os
import struct
import time
import zlib


class _ClientMessage(C.Structure):
    _fields_ = [
        ("type", C.c_int), ("serial", C.c_ulong), ("send_event", C.c_int),
        ("display", C.c_void_p), ("window", C.c_ulong), ("message_type", C.c_ulong),
        ("format", C.c_int), ("data", C.c_long * 5),
    ]


class _Event(C.Union):
    _fields_ = [("client", _ClientMessage), ("pad", C.c_long * 24)]


class _Attributes(C.Structure):
    _fields_ = [
        ("x", C.c_int), ("y", C.c_int), ("width", C.c_int), ("height", C.c_int),
        ("border_width", C.c_int), ("depth", C.c_int), ("visual", C.c_void_p),
        ("root", C.c_ulong), ("cls", C.c_int), ("bit_gravity", C.c_int),
        ("win_gravity", C.c_int), ("backing_store", C.c_int),
        ("backing_planes", C.c_ulong), ("backing_pixel", C.c_ulong),
        ("save_under", C.c_int), ("colormap", C.c_ulong), ("map_installed", C.c_int),
        ("map_state", C.c_int), ("all_event_masks", C.c_long),
        ("your_event_mask", C.c_long), ("do_not_propagate_mask", C.c_long),
        ("override_redirect", C.c_int), ("screen", C.c_void_p),
    ]


class _Image(C.Structure):
    _fields_ = [
        ("width", C.c_int), ("height", C.c_int), ("xoffset", C.c_int),
        ("format", C.c_int), ("data", C.c_void_p), ("byte_order", C.c_int),
        ("bitmap_unit", C.c_int), ("bitmap_bit_order", C.c_int),
        ("bitmap_pad", C.c_int), ("depth", C.c_int), ("bytes_per_line", C.c_int),
        ("bits_per_pixel", C.c_int),
    ]


class Display:
    def __init__(self):
        if os.environ.get("SLOP_NATIVE_INSIDE") != "1":
            raise RuntimeError("X11 helpers only run inside the harness sandbox")
        self.x = C.CDLL(ctypes.util.find_library("X11"))
        self.xtst = C.CDLL(ctypes.util.find_library("Xtst"))
        x = self.x
        x.XOpenDisplay.restype = C.c_void_p
        x.XOpenDisplay.argtypes = [C.c_char_p]
        x.XDefaultRootWindow.restype = C.c_ulong
        x.XDefaultRootWindow.argtypes = [C.c_void_p]
        x.XInternAtom.restype = C.c_ulong
        x.XInternAtom.argtypes = [C.c_void_p, C.c_char_p, C.c_int]
        x.XQueryTree.argtypes = [
            C.c_void_p, C.c_ulong, C.POINTER(C.c_ulong), C.POINTER(C.c_ulong),
            C.POINTER(C.POINTER(C.c_ulong)), C.POINTER(C.c_uint)]
        x.XFetchName.argtypes = [C.c_void_p, C.c_ulong, C.POINTER(C.c_char_p)]
        x.XGetWindowAttributes.argtypes = [C.c_void_p, C.c_ulong, C.POINTER(_Attributes)]
        x.XSendEvent.argtypes = [C.c_void_p, C.c_ulong, C.c_int, C.c_long, C.c_void_p]
        x.XFree.argtypes = [C.c_void_p]
        x.XFlush.argtypes = [C.c_void_p]
        x.XSync.argtypes = [C.c_void_p, C.c_int]
        x.XStringToKeysym.restype = C.c_ulong
        x.XStringToKeysym.argtypes = [C.c_char_p]
        x.XKeysymToKeycode.restype = C.c_ubyte
        x.XKeysymToKeycode.argtypes = [C.c_void_p, C.c_ulong]
        x.XGetImage.restype = C.POINTER(_Image)
        x.XGetImage.argtypes = [
            C.c_void_p, C.c_ulong, C.c_int, C.c_int, C.c_uint, C.c_uint, C.c_ulong, C.c_int]
        x.XKeycodeToKeysym.restype = C.c_ulong
        x.XKeycodeToKeysym.argtypes = [C.c_void_p, C.c_ubyte, C.c_int]
        x.XSetInputFocus.argtypes = [C.c_void_p, C.c_ulong, C.c_int, C.c_ulong]
        self.xtst.XTestFakeKeyEvent.argtypes = [C.c_void_p, C.c_uint, C.c_int, C.c_ulong]
        self.xtst.XTestFakeMotionEvent.argtypes = [C.c_void_p, C.c_int, C.c_int, C.c_int, C.c_ulong]
        self.xtst.XTestFakeButtonEvent.argtypes = [C.c_void_p, C.c_uint, C.c_int, C.c_ulong]
        self.display = x.XOpenDisplay(None)
        if not self.display:
            raise RuntimeError("cannot open the private X display")
        self.root = x.XDefaultRootWindow(self.display)

    def _children(self, window):
        root, parent = C.c_ulong(), C.c_ulong()
        children = C.POINTER(C.c_ulong)()
        count = C.c_uint()
        if not self.x.XQueryTree(self.display, window, C.byref(root), C.byref(parent),
                                 C.byref(children), C.byref(count)):
            return []
        found = [children[i] for i in range(count.value)]
        if found:
            self.x.XFree(children)
        return found

    def windows(self):
        """Mapped top-level windows as (id, title, (x, y, width, height))."""
        found = []
        for window in self._children(self.root):
            attributes = _Attributes()
            if not self.x.XGetWindowAttributes(self.display, window, C.byref(attributes)):
                continue
            if attributes.map_state != 2 or attributes.width < 50:
                continue
            name = C.c_char_p()
            self.x.XFetchName(self.display, window, C.byref(name))
            title = name.value.decode("utf-8", "replace") if name.value else ""
            if name.value:
                self.x.XFree(name)
            found.append((window, title, (attributes.x, attributes.y,
                                          attributes.width, attributes.height)))
        return found

    def main_window(self, title="SlopSSH"):
        return next((w for w in self.windows() if w[1] == title), None)

    def close_window(self, window):
        """What a window manager sends when the user presses the close button."""
        event = _Event()
        event.client.type = 33  # ClientMessage
        event.client.window = window
        event.client.message_type = self.x.XInternAtom(self.display, b"WM_PROTOCOLS", 0)
        event.client.format = 32
        event.client.data[0] = self.x.XInternAtom(self.display, b"WM_DELETE_WINDOW", 0)
        self.x.XSendEvent(self.display, window, 0, 0, C.byref(event))
        self.x.XFlush(self.display)

    def move(self, x, y):
        self.xtst.XTestFakeMotionEvent(self.display, -1, int(x), int(y), 0)
        self.x.XSync(self.display, 0)

    def click(self, x, y, button=1):
        self.move(x, y)
        self.xtst.XTestFakeButtonEvent(self.display, button, 1, 0)
        self.xtst.XTestFakeButtonEvent(self.display, button, 0, 20)
        self.x.XSync(self.display, 0)

    def _keycode(self, name):
        keysym = self.x.XStringToKeysym(name.encode())
        if not keysym:
            raise ValueError(f"unknown keysym {name}")
        return self.x.XKeysymToKeycode(self.display, keysym)

    def key(self, name, *modifiers):
        """Press one key by keysym name, e.g. key('c', 'Control_L')."""
        codes = [self._keycode(m) for m in modifiers] + [self._keycode(name)]
        for code in codes:
            self.xtst.XTestFakeKeyEvent(self.display, code, 1, 0)
        for code in reversed(codes):
            self.xtst.XTestFakeKeyEvent(self.display, code, 0, 0)
        self.x.XFlush(self.display)

    def type(self, text, interval=0.0):
        """Types ASCII text as separate key presses; '\n' is Return."""
        named = {"\n": 0xFF0D, "\t": 0xFF09, "\b": 0xFF08}
        shift = self._keycode("Shift_L")
        for char in text:
            keysym = named.get(char, ord(char))
            code = self.x.XKeysymToKeycode(self.display, keysym)
            if not code:
                raise ValueError(f"no key for {char!r}")
            shifted = char not in named and self.x.XKeycodeToKeysym(self.display, code, 0) != keysym
            if shifted:
                self.xtst.XTestFakeKeyEvent(self.display, shift, 1, 0)
            self.xtst.XTestFakeKeyEvent(self.display, code, 1, 0)
            self.xtst.XTestFakeKeyEvent(self.display, code, 0, 0)
            if shifted:
                self.xtst.XTestFakeKeyEvent(self.display, shift, 0, 0)
            self.x.XFlush(self.display)
            if interval:
                time.sleep(interval)

    def region(self, x, y, width, height):
        """Raw pixels of a part of the screen, cheap enough to poll."""
        image = self.x.XGetImage(self.display, self.root, x, y, width, height, 0xFFFFFFFF, 2)
        if not image:
            raise RuntimeError("XGetImage failed")
        info = image.contents
        data = C.string_at(info.data, info.bytes_per_line * height)
        self.x.XFree(info.data)
        self.x.XFree(image)
        return data

    def screenshot(self, path):
        attributes = _Attributes()
        self.x.XGetWindowAttributes(self.display, self.root, C.byref(attributes))
        width, height = attributes.width, attributes.height
        image = self.x.XGetImage(self.display, self.root, 0, 0, width, height, 0xFFFFFFFF, 2)
        if not image:
            raise RuntimeError("XGetImage failed")
        info = image.contents
        if info.bits_per_pixel != 32:
            raise RuntimeError(f"unexpected depth: {info.bits_per_pixel} bits per pixel")
        data = C.string_at(info.data, info.bytes_per_line * height)
        rows = bytearray()
        for y in range(height):
            row = data[y * info.bytes_per_line: y * info.bytes_per_line + width * 4]
            rgb = bytearray(width * 3)
            rgb[0::3], rgb[1::3], rgb[2::3] = row[2::4], row[1::4], row[0::4]
            rows += b"\0" + rgb
        write_png(path, width, height, bytes(rows))
        self.x.XFree(info.data)
        self.x.XFree(image)


def write_png(path, width, height, filtered_rows):
    def chunk(kind, body):
        return struct.pack(">I", len(body)) + kind + body + struct.pack(">I", zlib.crc32(kind + body))

    with open(path, "wb") as out:
        out.write(b"\x89PNG\r\n\x1a\n")
        out.write(chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)))
        out.write(chunk(b"IDAT", zlib.compress(filtered_rows, 6)))
        out.write(chunk(b"IEND", b""))
