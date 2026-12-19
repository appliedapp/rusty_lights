// SPDX-License-Identifier: GPL-3.0-only
// Copyright (c) 2026 appliedappliance GmbH
//! HTTP server with WebSocket upgrade and broadcast dispatcher

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;

use crate::engine::{ConfigUpdateMsg, FrameData};

use super::protocol::encode_frame;
use super::state::UiState;
use super::websocket::run_client;

const UI_HTML: &str = include_str!("ui.html");

/// Start the HTTP/WebSocket server.
pub fn start(
    port: u16,
    frame_rx: mpsc::Receiver<FrameData>,
    config_tx: mpsc::Sender<ConfigUpdateMsg>,
    running: Arc<AtomicBool>,
    state: UiState,
) -> std::io::Result<thread::JoinHandle<()>> {
    let listener = TcpListener::bind(format!("0.0.0.0:{}", port))?;
    listener.set_nonblocking(true)?;

    log::info!("Web UI available at http://localhost:{}", port);

    let handle = thread::Builder::new()
        .name("web-server".to_string())
        .spawn(move || {
            run_server(listener, frame_rx, config_tx, running, state);
        })
        .expect("Failed to spawn web server thread");

    Ok(handle)
}

fn run_server(
    listener: TcpListener,
    frame_rx: mpsc::Receiver<FrameData>,
    config_tx: mpsc::Sender<ConfigUpdateMsg>,
    running: Arc<AtomicBool>,
    state: UiState,
) {
    let (client_reg_tx, client_reg_rx) = mpsc::channel::<mpsc::SyncSender<Vec<u8>>>();

    let config_state = Arc::new(Mutex::new(state));

    // Spawn broadcast dispatcher thread
    let running_bc = running.clone();
    thread::Builder::new()
        .name("web-broadcast".to_string())
        .spawn(move || {
            run_broadcast(frame_rx, client_reg_rx, running_bc);
        })
        .expect("Failed to spawn broadcast thread");

    while running.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((stream, _addr)) => {
                let config_tx = config_tx.clone();
                let client_reg_tx = client_reg_tx.clone();
                let config_state = config_state.clone();

                thread::Builder::new()
                    .name("web-conn".to_string())
                    .spawn(move || {
                        handle_connection(stream, config_tx, client_reg_tx, config_state);
                    })
                    .ok();
            }
            Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(std::time::Duration::from_millis(50));
            }
            Err(e) => {
                log::warn!("TCP accept error: {}", e);
            }
        }
    }
}

fn handle_connection(
    stream: TcpStream,
    config_tx: mpsc::Sender<ConfigUpdateMsg>,
    client_reg_tx: mpsc::Sender<mpsc::SyncSender<Vec<u8>>>,
    config_state: Arc<Mutex<UiState>>,
) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));

    // Peek at the request line to determine if this is a WebSocket request
    // without consuming the bytes (so tungstenite can re-read them). The headers
    // are not checked, because they may be longer than the peeked part.
    let mut peek_buf = [0u8; 512];
    let n = match stream.peek(&mut peek_buf) {
        Ok(n) => n,
        Err(_) => return,
    };

    if peek_buf[..n].starts_with(b"GET /ws ") {
        // WebSocket upgrade — let tungstenite handle the full handshake
        let _ = stream.set_read_timeout(None);

        match tungstenite::accept(&stream) {
            Ok(ws) => {
                log::info!("WebSocket client connected");

                let (frame_tx, frame_rx) = mpsc::sync_channel::<Vec<u8>>(2);
                if client_reg_tx.send(frame_tx).is_err() {
                    return;
                }

                run_client(ws, frame_rx, config_tx, &config_state);

                log::info!("WebSocket client disconnected");
            }
            Err(e) => {
                log::warn!("WebSocket handshake failed: {}", e);
            }
        }
    } else {
        // Regular HTTP — serve the UI HTML
        if let Err(e) = serve_html(stream) {
            log::debug!("Failed to serve web UI: {}", e);
        }
    }
}

fn serve_html(mut stream: TcpStream) -> std::io::Result<()> {
    const MAX_REQUEST_SIZE: usize = 16 * 1024;

    // Read the whole request first: closing a socket with unread data resets the
    // connection, and the browser loses the rest of the page.
    let mut request = Vec::new();
    let mut buf = [0u8; 1024];
    while !request.windows(4).any(|w| w == b"\r\n\r\n") && request.len() < MAX_REQUEST_SIZE {
        match stream.read(&mut buf)? {
            0 => return Ok(()),
            n => request.extend_from_slice(&buf[..n]),
        }
    }

    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n{}",
        UI_HTML.len(),
        UI_HTML
    );
    stream.write_all(response.as_bytes())?;

    // Wait for the client to close the connection after it has read everything
    stream.shutdown(Shutdown::Write)?;
    while stream.read(&mut buf)? > 0 {}
    Ok(())
}

fn run_broadcast(
    frame_rx: mpsc::Receiver<FrameData>,
    client_reg_rx: mpsc::Receiver<mpsc::SyncSender<Vec<u8>>>,
    running: Arc<AtomicBool>,
) {
    let mut clients: Vec<mpsc::SyncSender<Vec<u8>>> = Vec::new();
    let mut encode_buf = Vec::with_capacity(2048);

    while running.load(Ordering::Relaxed) {
        while let Ok(sender) = client_reg_rx.try_recv() {
            clients.push(sender);
        }

        match frame_rx.recv_timeout(std::time::Duration::from_millis(50)) {
            Ok(frame) => {
                encode_frame(&frame, &mut encode_buf);

                clients.retain(|client| match client.try_send(encode_buf.clone()) {
                    Ok(_) => true,
                    Err(mpsc::TrySendError::Full(_)) => true,
                    Err(mpsc::TrySendError::Disconnected(_)) => false,
                });
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    /// Connect to a server that handles a single connection
    fn connect() -> TcpStream {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        client
            .set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .unwrap();
        let (stream, _) = listener.accept().unwrap();
        thread::spawn(move || {
            let (config_tx, _config_rx) = mpsc::channel();
            let (client_reg_tx, _client_reg_rx) = mpsc::channel();
            let state = Arc::new(Mutex::new(UiState::new(&Config::default())));
            handle_connection(stream, config_tx, client_reg_tx, state);
        });
        client
    }

    #[test]
    fn page_is_delivered_without_connection_reset() {
        let mut client = connect();
        client
            .write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .unwrap();

        let mut response = String::new();
        client.read_to_string(&mut response).unwrap();
        assert!(response.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(response.ends_with(UI_HTML));
    }

    #[test]
    fn websocket_is_recognized_with_long_headers() {
        let mut client = connect();
        let request = format!(
            "GET /ws HTTP/1.1\r\nHost: localhost\r\nCookie: {}\r\n\
             Connection: keep-alive, Upgrade\r\nUpgrade: websocket\r\n\
             Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n",
            "x".repeat(1000)
        );
        client.write_all(request.as_bytes()).unwrap();

        let mut status = [0u8; 12];
        client.read_exact(&mut status).unwrap();
        assert_eq!(&status, b"HTTP/1.1 101");
    }
}
