//! Sends the same bytes to the page as base64 events, the way terminal output
//! travels, or as binary channel messages, so that the two can be compared.
//! Only built with the `ipc-bench` feature; see `scripts/native/README.md`.

use base64::Engine;
use tauri::Emitter;
use tauri::ipc::{Channel, InvokeResponseBody};

const MAX_BYTES: usize = 256 * 1024 * 1024;

#[tauri::command]
pub async fn ipc_bench(
    app: tauri::AppHandle,
    binary: bool,
    chunk: usize,
    total: usize,
    on_data: Channel<InvokeResponseBody>,
) -> Result<(), String> {
    if chunk == 0 || total > MAX_BYTES {
        return Err("Unsupported benchmark size".into());
    }
    tokio::task::spawn_blocking(move || {
        let data: Vec<u8> = (0..chunk).map(|i| (i % 251) as u8).collect();
        for sent in (0..total).step_by(chunk) {
            let part = &data[..chunk.min(total - sent)];
            if binary {
                on_data.send(InvokeResponseBody::Raw(part.to_vec()))
            } else {
                let encoded = base64::engine::general_purpose::STANDARD.encode(part);
                app.emit("ipc-bench", encoded)
            }
            .map_err(|error| error.to_string())?;
        }
        Ok(())
    })
    .await
    .map_err(|error| error.to_string())?
}
