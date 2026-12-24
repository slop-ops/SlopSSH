//! Whether anything on this desktop shows tray icons. Creating one succeeds
//! either way, and a window hidden to a tray nobody shows cannot be got back.

/// Asked when the window is closed, because trays come and go.
#[cfg(target_os = "linux")]
pub fn present() -> bool {
    status_notifier_host() || xembed_tray()
}

#[cfg(not(target_os = "linux"))]
pub fn present() -> bool {
    true
}

/// KDE, XFCE, waybar and GNOME with the AppIndicator extension.
#[cfg(target_os = "linux")]
fn status_notifier_host() -> bool {
    use gtk::gio;
    use gtk::glib::{VariantTy, variant::ToVariant};

    const WATCHER: &str = "org.kde.StatusNotifierWatcher";
    let Ok(bus) = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) else {
        return false;
    };
    let reply = bus.call_sync(
        Some(WATCHER),
        "/StatusNotifierWatcher",
        "org.freedesktop.DBus.Properties",
        "Get",
        Some(&(WATCHER, "IsStatusNotifierHostRegistered").to_variant()),
        VariantTy::new("(v)").ok(),
        gio::DBusCallFlags::NO_AUTO_START,
        500,
        gio::Cancellable::NONE,
    );
    reply
        .ok()
        .and_then(|reply| reply.child_value(0).as_variant())
        .and_then(|value| value.get::<bool>())
        .unwrap_or(false)
}

/// Older X11 panels (i3bar, tint2), which the indicator library falls back to.
#[cfg(target_os = "linux")]
fn xembed_tray() -> bool {
    let Ok(xlib) = x11_dl::xlib::Xlib::open() else {
        return false;
    };
    // SAFETY: the display is checked before use and closed before returning.
    unsafe {
        let display = (xlib.XOpenDisplay)(std::ptr::null());
        if display.is_null() {
            return false;
        }
        let screen = (xlib.XDefaultScreen)(display);
        let owned =
            std::ffi::CString::new(format!("_NET_SYSTEM_TRAY_S{screen}")).is_ok_and(|name| {
                let atom = (xlib.XInternAtom)(display, name.as_ptr(), x11_dl::xlib::True);
                atom != 0 && (xlib.XGetSelectionOwner)(display, atom) != 0
            });
        (xlib.XCloseDisplay)(display);
        owned
    }
}
