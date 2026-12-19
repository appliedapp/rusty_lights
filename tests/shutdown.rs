// SPDX-License-Identifier: GPL-3.0-only
// Copyright (c) 2026 appliedappliance GmbH
//! Shutdown tests for the RustyLights binary
//!
//! The LEDs must be turned off when the process is told to stop, no matter
//! whether that happens via Ctrl+C, `systemctl stop` or a closed terminal.

use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::net::UdpSocket;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(10);
const DDP_PORT: u16 = 4048;
const DDP_HEADER_SIZE: usize = 10;

/// Running visualizer, killed and cleaned up on drop
struct App {
    child: Child,
    dir: PathBuf,
}

impl App {
    /// Start the binary with a FIFO as audio source and DDP output to `ip`
    fn start(name: &str, ip: &str) -> Self {
        let dir_name = format!("rusty_lights_shutdown_{}_{}", name, std::process::id());
        let dir = std::env::temp_dir().join(dir_name);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let fifo = dir.join("audio.fifo");
        let c_path = CString::new(fifo.as_os_str().as_bytes()).unwrap();
        // SAFETY: c_path is a valid NUL-terminated string
        let rc = unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) };
        assert_eq!(rc, 0, "mkfifo: {}", std::io::Error::last_os_error());

        // "pulse" has a background glow, so every rendered frame is non-black
        let config = format!(
            r#"
            [audio]
            backend = "fifo"
            fifo_path = "{}"
            [effect]
            name = "pulse"
            [output]
            protocol = "ddp"
            target = "{}"
            [output.leds]
            count = 10
            rgb_order = "RGB"
            "#,
            fifo.display(),
            ip
        );
        let config_path = dir.join("config.toml");
        fs::write(&config_path, config).unwrap();

        let child = Command::new(env!("CARGO_BIN_EXE_rusty_lights"))
            .arg("--quiet")
            .arg("--config")
            .arg(&config_path)
            .arg("run")
            .stdout(Stdio::null())
            .spawn()
            .unwrap();

        Self { child, dir }
    }

    fn send_signal(&self, signal: libc::c_int) {
        // SAFETY: the child has not been waited for, so its PID is still valid
        let rc = unsafe { libc::kill(self.child.id() as libc::pid_t, signal) };
        assert_eq!(rc, 0, "kill: {}", std::io::Error::last_os_error());
    }

    fn wait_for_exit(&mut self) -> ExitStatus {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status;
            }
            assert!(Instant::now() < deadline, "process did not exit");
            thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// Open the write end of the FIFO, waiting until the visualizer reads from it
fn connect_writer(fifo: &Path) -> File {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        match OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(fifo)
        {
            Ok(f) => return f,
            Err(e) => assert!(Instant::now() < deadline, "no reader on FIFO: {}", e),
        }
        thread::sleep(Duration::from_millis(5));
    }
}

/// Receive one DDP packet and return its RGB data
fn receive_frame(socket: &UdpSocket) -> std::io::Result<Vec<u8>> {
    let mut packet = [0u8; 1500];
    let len = socket.recv(&mut packet)?;
    Ok(packet[DDP_HEADER_SIZE..len].to_vec())
}

fn is_black(frame: &[u8]) -> bool {
    frame.iter().all(|&v| v == 0)
}

/// Each test uses its own loopback address because the DDP port is fixed
fn assert_leds_off_after(signal: libc::c_int, name: &str, ip: &str) {
    let socket = UdpSocket::bind((ip, DDP_PORT)).expect("DDP port in use");
    socket.set_read_timeout(Some(TIMEOUT)).unwrap();

    let mut app = App::start(name, ip);

    // 16 chunks of 512 stereo frames, less than the capacity of the pipe
    let mut writer = connect_writer(&app.dir.join("audio.fifo"));
    writer.write_all(&[0u8; 16 * 512 * 4]).unwrap();

    let mut last_frame = receive_frame(&socket).expect("no LED data received");
    assert!(!is_black(&last_frame), "LEDs should be on before shutdown");

    app.send_signal(signal);
    let status = app.wait_for_exit();

    // The process is gone, so everything it sent is already in the socket buffer
    socket.set_nonblocking(true).unwrap();
    while let Ok(frame) = receive_frame(&socket) {
        last_frame = frame;
    }

    assert!(is_black(&last_frame), "LEDs still on after shutdown");
    assert!(status.success(), "unclean exit: {}", status);
}

#[test]
fn test_sigint_turns_leds_off() {
    assert_leds_off_after(libc::SIGINT, "sigint", "127.0.0.2");
}

#[test]
fn test_sigterm_turns_leds_off() {
    assert_leds_off_after(libc::SIGTERM, "sigterm", "127.0.0.3");
}

#[test]
fn test_sighup_turns_leds_off() {
    assert_leds_off_after(libc::SIGHUP, "sighup", "127.0.0.4");
}
