// SPDX-License-Identifier: GPL-3.0-only
// Copyright (c) 2026 appliedappliance GmbH
//! Per-client WebSocket read/write loop

use std::net::TcpStream;
use std::sync::{Mutex, mpsc};

use tungstenite::WebSocket;
use tungstenite::protocol::Message;

use crate::engine::ConfigUpdateMsg;

use super::state::UiState;

/// Run a WebSocket client loop.
///
/// Reads incoming text messages (config changes) and forwards them.
/// Receives frame data on `frame_rx` and sends binary messages.
/// Exits when frame channel closes or WebSocket errors.
pub fn run_client(
    mut ws: WebSocket<&TcpStream>,
    frame_rx: mpsc::Receiver<Vec<u8>>,
    config_tx: mpsc::Sender<ConfigUpdateMsg>,
    state: &Mutex<UiState>,
) {
    // Send initial config state
    let initial_state = state.lock().unwrap().to_json();
    if ws.send(Message::Text(initial_state.into())).is_err() {
        return;
    }

    // Set non-blocking so we can interleave reads and frame sends
    if let Ok(stream) = ws.get_ref().try_clone() {
        let _ = stream.set_nonblocking(true);
    }

    loop {
        // Try to read incoming messages (non-blocking)
        match ws.read() {
            Ok(Message::Text(text)) => {
                if let Ok(request) = serde_json::from_str(&text) {
                    for message in state.lock().unwrap().update(&request) {
                        let _ = config_tx.send(message);
                    }
                }
            }
            Ok(Message::Close(_)) => break,
            Ok(Message::Ping(data)) => {
                let _ = ws.send(Message::Pong(data));
            }
            Ok(_) => {}
            Err(tungstenite::Error::Io(ref e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(_) => break,
        }

        // Try to receive and send a frame
        match frame_rx.recv_timeout(std::time::Duration::from_millis(16)) {
            Ok(data) => {
                if ws.send(Message::Binary(data.into())).is_err() {
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    let _ = ws.close(None);
}
