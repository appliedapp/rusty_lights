// SPDX-License-Identifier: GPL-3.0-only
// Copyright (c) 2026 appliedappliance GmbH
//! FIFO audio backend for MPD and other players that output raw PCM to a named pipe

use super::input::AudioInput;
use super::{AudioBackend, AudioError, RingBuffer};
use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// Poll interval while no data is available
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// Delay before retrying after an open or read error
const RETRY_INTERVAL: Duration = Duration::from_secs(1);

/// FIFO audio backend
///
/// Reads raw PCM samples (S16LE stereo) from a named pipe, e.g. `/tmp/mpd.fifo`.
pub struct FifoCapture {
    sample_rate: u32,
    channels: u32,
    fifo_path: String,
    ring_buffer: Arc<RingBuffer<f32>>,
    running: Arc<AtomicBool>,
    thread_handle: Option<JoinHandle<()>>,
}

impl FifoCapture {
    /// Create a new FIFO capture instance
    ///
    /// # Arguments
    /// * `sample_rate` - Sample rate of the PCM data (must match MPD config)
    /// * `ring_buffer` - Shared ring buffer for audio samples
    /// * `fifo_path` - Path to the named pipe (e.g. "/tmp/mpd.fifo")
    pub fn new(
        sample_rate: u32,
        ring_buffer: Arc<RingBuffer<f32>>,
        fifo_path: &str,
    ) -> Result<Self, AudioError> {
        Ok(Self {
            sample_rate,
            channels: 2,
            fifo_path: fifo_path.to_string(),
            ring_buffer,
            running: Arc::new(AtomicBool::new(false)),
            thread_handle: None,
        })
    }
}

impl AudioBackend for FifoCapture {
    fn start(&mut self) -> Result<(), AudioError> {
        if self.running.load(Ordering::SeqCst) {
            return Ok(());
        }

        self.running.store(true, Ordering::SeqCst);

        let channels = self.channels;
        let input = AudioInput::new(self.ring_buffer.clone(), self.sample_rate);
        let running = self.running.clone();
        let fifo_path = self.fifo_path.clone();

        let handle = thread::Builder::new()
            .name("fifo-audio".to_string())
            .spawn(move || {
                if let Err(e) = run_capture_loop(channels, input, running, &fifo_path) {
                    log::error!("FIFO capture error: {}", e);
                }
            })
            .map_err(|e| AudioError::InitError(format!("Failed to spawn thread: {}", e)))?;

        self.thread_handle = Some(handle);

        log::info!(
            "FIFO capture started: {}Hz, {} channels, path: {}",
            self.sample_rate,
            self.channels,
            self.fifo_path
        );

        Ok(())
    }

    fn stop(&mut self) -> Result<(), AudioError> {
        if !self.running.load(Ordering::SeqCst) {
            return Ok(());
        }

        self.running.store(false, Ordering::SeqCst);

        if let Some(handle) = self.thread_handle.take() {
            handle
                .join()
                .map_err(|_| AudioError::StreamError("Thread join failed".to_string()))?;
        }

        log::info!("FIFO capture stopped");
        Ok(())
    }

    fn set_device(&mut self, device: &str) -> Result<(), AudioError> {
        self.fifo_path = device.to_string();
        Ok(())
    }

    fn sample_rate(&self) -> u32 {
        self.sample_rate
    }
}

impl Drop for FifoCapture {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

/// Check whether `path` now refers to a different file than the one we have open,
/// e.g. because the player deleted and re-created its FIFO.
fn fifo_was_replaced(file: &File, path: &str) -> bool {
    match (file.metadata(), fs::metadata(path)) {
        (Ok(open), Ok(current)) => open.dev() != current.dev() || open.ino() != current.ino(),
        _ => false,
    }
}

/// Read raw S16LE PCM from a named pipe and push mono f32 samples to the ring buffer
fn run_capture_loop(
    channels: u32,
    mut input: AudioInput,
    running: Arc<AtomicBool>,
    fifo_path: &str,
) -> Result<(), AudioError> {
    log::info!("Opening FIFO: {}", fifo_path);

    // Read size: 512 frames * 2 channels * 2 bytes = 2048 bytes
    let frame_bytes = channels as usize * std::mem::size_of::<i16>();
    let buf_frames = 512;
    let mut buf = vec![0u8; buf_frames * frame_bytes];

    // O_NONBLOCK so neither open() nor read() blocks indefinitely;
    // we poll for shutdown between attempts.
    while running.load(Ordering::Relaxed) {
        let mut file = match OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(fifo_path)
        {
            Ok(f) => f,
            Err(e) => {
                log::error!("Failed to open FIFO '{}': {}", fifo_path, e);
                thread::sleep(RETRY_INTERVAL);
                continue;
            }
        };

        log::info!("FIFO opened, waiting for PCM data");
        let mut receiving = false;

        while running.load(Ordering::Relaxed) {
            match file.read(&mut buf) {
                Ok(0) => {
                    // No writer connected (e.g. MPD stopped). With O_NONBLOCK this
                    // returns immediately, so we have to sleep between attempts.
                    // Keep the FIFO open meanwhile: closing it could break the pipe
                    // for a writer that has just connected.
                    if receiving {
                        log::debug!("FIFO EOF, waiting for writer to reconnect");
                        receiving = false;
                    }
                    if fifo_was_replaced(&file, fifo_path) {
                        log::debug!("FIFO was re-created, re-opening");
                        break;
                    }
                    thread::sleep(POLL_INTERVAL);
                }
                Ok(n) => {
                    if !receiving {
                        log::info!("FIFO connected, reading PCM data");
                        receiving = true;
                    }

                    let complete_bytes = n - (n % frame_bytes);
                    let samples = &buf[..complete_bytes];

                    for frame in samples.chunks_exact(frame_bytes) {
                        let mut mono: f32 = 0.0;
                        for ch in 0..channels as usize {
                            let offset = ch * 2;
                            let sample = i16::from_le_bytes([frame[offset], frame[offset + 1]]);
                            mono += sample as f32 / 32768.0;
                        }
                        mono /= channels as f32;
                        input.push(mono);
                    }
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(POLL_INTERVAL);
                }
                Err(e) => {
                    log::warn!("FIFO read error: {}, retrying", e);
                    thread::sleep(RETRY_INTERVAL);
                    break;
                }
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;
    use std::io::Write;
    use std::os::unix::ffi::OsStrExt;
    use std::path::{Path, PathBuf};
    use std::time::Instant;

    const TIMEOUT: Duration = Duration::from_secs(5);

    /// Named pipe in the temp directory, removed on drop
    struct TempFifo(PathBuf);

    impl TempFifo {
        fn new(name: &str) -> Self {
            let file_name = format!("rusty_lights_{}_{}.fifo", name, std::process::id());
            let path = std::env::temp_dir().join(file_name);
            let _ = fs::remove_file(&path);
            make_fifo(&path);
            Self(path)
        }

        fn path(&self) -> &str {
            self.0.to_str().unwrap()
        }
    }

    impl Drop for TempFifo {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }

    fn make_fifo(path: &Path) {
        let c_path = CString::new(path.as_os_str().as_bytes()).unwrap();
        // SAFETY: c_path is a valid NUL-terminated string
        let rc = unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) };
        assert_eq!(rc, 0, "mkfifo: {}", std::io::Error::last_os_error());
    }

    /// Open the write end, waiting until the capture thread has the read end open
    fn connect_writer(fifo: &TempFifo) -> File {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            match OpenOptions::new()
                .write(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(&fifo.0)
            {
                Ok(f) => return f,
                Err(e) => assert!(Instant::now() < deadline, "no reader on FIFO: {}", e),
            }
            thread::sleep(Duration::from_millis(1));
        }
    }

    /// Write stereo frames whose mono mix is 0.25 and check that they arrive
    fn assert_frames_arrive(writer: &mut File, ring_buffer: &RingBuffer<f32>) {
        const FRAMES: usize = 64;
        let mut pcm = Vec::new();
        for _ in 0..FRAMES {
            pcm.extend_from_slice(&16384i16.to_le_bytes());
            pcm.extend_from_slice(&0i16.to_le_bytes());
        }
        writer.write_all(&pcm).expect("write to FIFO failed");

        let deadline = Instant::now() + TIMEOUT;
        while ring_buffer.len() < FRAMES {
            assert!(Instant::now() < deadline, "samples did not arrive");
            thread::sleep(Duration::from_millis(1));
        }

        let mut samples = [0.0f32; FRAMES];
        assert_eq!(ring_buffer.pop_slice(&mut samples), FRAMES);
        assert!(samples.iter().all(|&s| s == 0.25));
    }

    fn start_capture(fifo: &TempFifo) -> (FifoCapture, Arc<RingBuffer<f32>>) {
        let ring_buffer = Arc::new(RingBuffer::new(1024));
        let mut capture = FifoCapture::new(48000, ring_buffer.clone(), fifo.path()).unwrap();
        capture.start().unwrap();
        (capture, ring_buffer)
    }

    /// CPU time consumed by the calling thread
    fn thread_cpu_time() -> Duration {
        let mut ts = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: ts is a valid, writable timespec
        let rc = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) };
        assert_eq!(rc, 0);
        Duration::new(ts.tv_sec as u64, ts.tv_nsec as u32)
    }

    #[test]
    fn test_no_busy_loop_without_writer() {
        let fifo = TempFifo::new("idle");
        let path = fifo.path().to_string();
        let input = AudioInput::new(Arc::new(RingBuffer::new(1024)), 48000);
        let running = Arc::new(AtomicBool::new(true));
        let thread_running = running.clone();

        let handle = thread::spawn(move || {
            run_capture_loop(2, input, thread_running, &path).unwrap();
            thread_cpu_time()
        });

        let idle = Duration::from_millis(500);
        thread::sleep(idle);
        running.store(false, Ordering::SeqCst);
        let cpu_time = handle.join().unwrap();

        assert!(
            cpu_time < idle / 5,
            "capture thread used {:?} CPU while idle for {:?}",
            cpu_time,
            idle
        );
    }

    #[test]
    fn test_writer_reconnect() {
        let fifo = TempFifo::new("reconnect");
        let (mut capture, ring_buffer) = start_capture(&fifo);

        for _ in 0..3 {
            let mut writer = connect_writer(&fifo);
            assert_frames_arrive(&mut writer, &ring_buffer);
            drop(writer);
            // Let the capture thread see the EOF
            thread::sleep(POLL_INTERVAL * 2);
        }

        capture.stop().unwrap();
    }

    #[test]
    fn test_fifo_recreated() {
        let fifo = TempFifo::new("recreated");
        let (mut capture, ring_buffer) = start_capture(&fifo);

        let mut writer = connect_writer(&fifo);
        assert_frames_arrive(&mut writer, &ring_buffer);
        drop(writer);

        fs::remove_file(&fifo.0).unwrap();
        thread::sleep(POLL_INTERVAL * 2);
        make_fifo(&fifo.0);

        let mut writer = connect_writer(&fifo);
        assert_frames_arrive(&mut writer, &ring_buffer);

        capture.stop().unwrap();
    }
}
