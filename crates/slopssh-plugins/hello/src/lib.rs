//! Example guest for plugin ABI 1. See `docs/plugins.md`.

use std::alloc::Layout;

use serde::{Deserialize, Serialize};

#[link(wasm_import_module = "slopssh")]
unsafe extern "C" {
    /// The host copies `len` bytes of JSON before returning. The guest keeps
    /// ownership of the buffer.
    fn notify(ptr: *const u8, len: usize) -> i32;
}

#[derive(Deserialize)]
struct Event {
    #[serde(rename = "type")]
    kind: String,
    state: String,
    profile: String,
}

#[derive(Serialize)]
struct Notification<'a> {
    title: &'a str,
    body: &'a str,
}

fn post(title: &str, body: &str) -> i32 {
    let Ok(json) = serde_json::to_vec(&Notification { title, body }) else {
        return 1;
    };
    // SAFETY: `json` stays alive and unchanged for the whole call.
    unsafe { notify(json.as_ptr(), json.len()) }
}

/// The host writes each input into a buffer obtained here and releases it with
/// `dealloc` after the handler returns.
#[unsafe(no_mangle)]
pub extern "C" fn alloc(len: usize) -> *mut u8 {
    match Layout::from_size_align(len, 1) {
        // SAFETY: the layout has a non-zero size.
        Ok(layout) if len > 0 => unsafe { std::alloc::alloc(layout) },
        _ => std::ptr::null_mut(),
    }
}

/// # Safety
/// `ptr` and `len` must come from one earlier `alloc` call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dealloc(ptr: *mut u8, len: usize) {
    if let Ok(layout) = Layout::from_size_align(len, 1) {
        // SAFETY: guaranteed by the caller.
        unsafe { std::alloc::dealloc(ptr, layout) }
    }
}

/// # Safety
/// `ptr` must point to `len` readable bytes that outlive the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn on_event(ptr: *const u8, len: usize) -> i32 {
    // SAFETY: guaranteed by the caller. The handler only borrows the buffer.
    let input = unsafe { std::slice::from_raw_parts(ptr, len) };
    match serde_json::from_slice::<Event>(input) {
        Ok(event) if event.kind == "connection" && event.state == "connected" => {
            post("Hello", &format!("Connected to {}", event.profile))
        }
        Ok(_) => 0,
        Err(_) => 1,
    }
}

/// # Safety
/// `ptr` must point to `len` readable bytes that outlive the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn run_command(ptr: *const u8, len: usize) -> i32 {
    // SAFETY: guaranteed by the caller.
    let command = unsafe { std::slice::from_raw_parts(ptr, len) };
    match command {
        b"greet" => post("Hello", "Hello from the example plugin"),
        _ => 1,
    }
}
