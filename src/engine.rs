// SPDX-License-Identifier: GPL-3.0-only
// Copyright (c) 2026 appliedappliance GmbH
//! Core visualizer engine
//!
//! Orchestrates the full audio-to-LED pipeline.

use crate::audio::{AudioBackend, RingBuffer, create_backend};
use crate::config::{Config, EffectParams, ResolvedOutput};
use crate::dsp::{DspConfig, DspPipeline};
use crate::effects::{Effect, EffectError, EffectRegistry, FrameContext, Rgb};
use crate::layout::Layout;
use crate::output::{LedOutput, OutputError, RateLimiter, create_output};
use crate::util::{RgbOrder, reorder_leds};

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use thiserror::Error;

/// Rendered frame for the web UI
pub struct FrameData {
    /// LED colors of every output, in the order of the configuration
    pub outputs: Vec<Vec<Rgb>>,
    pub mel_bands: Vec<f32>,
    pub beat: Option<f32>,
}

/// Config update messages from the web UI. Effect and brightness apply to the
/// output with the given index.
#[derive(Debug)]
pub enum ConfigUpdateMsg {
    SetEffect(usize, String),
    SetBrightness(usize, f32),
    SetSmoothing(f32),
    SetBeatSensitivity(f32),
}

#[derive(Error, Debug)]
pub enum EngineError {
    #[error("Audio error: {0}")]
    Audio(#[from] crate::audio::AudioError),
    #[error("DSP error: {0}")]
    Dsp(#[from] crate::dsp::DspError),
    #[error("Effect error: {0}")]
    Effect(#[from] crate::effects::EffectError),
    #[error("Output error: {0}")]
    Output(#[from] crate::output::OutputError),
    #[error("Thread error: {0}")]
    Thread(String),
}

/// Main visualizer engine
pub struct Engine {
    config: Config,
    running: Arc<AtomicBool>,
    audio_backend: Option<Box<dyn AudioBackend>>,
    ring_buffer: Arc<RingBuffer<f32>>,
    processing_thread: Option<JoinHandle<()>>,
    #[cfg(feature = "http")]
    web_thread: Option<JoinHandle<()>>,
}

impl Engine {
    /// Create a new engine from configuration
    pub fn new(config: Config) -> Result<Self, EngineError> {
        // Create ring buffer (8192 samples = ~170ms at 48kHz)
        let ring_buffer = Arc::new(RingBuffer::new(8192));

        Ok(Self {
            config,
            running: Arc::new(AtomicBool::new(false)),
            audio_backend: None,
            ring_buffer,
            processing_thread: None,
            #[cfg(feature = "http")]
            web_thread: None,
        })
    }

    /// Start the visualizer
    pub fn start(&mut self) -> Result<(), EngineError> {
        if self.running.load(Ordering::SeqCst) {
            return Ok(()); // Already running
        }

        self.running.store(true, Ordering::SeqCst);

        // Create and start audio backend
        let mut audio = create_backend(
            &self.config.audio.backend,
            self.config.audio.sample_rate,
            self.ring_buffer.clone(),
            self.config.audio.fifo_path.as_deref(),
        )?;

        // Set device if specified
        if self.config.audio.device != "auto" {
            audio.set_device(&self.config.audio.device)?;
        }

        audio.start()?;
        self.audio_backend = Some(audio);

        // Set up optional web server channels
        #[allow(unused_mut)]
        let mut frame_tx: Option<mpsc::Sender<FrameData>> = None;
        #[allow(unused_mut)]
        let mut config_rx: Option<mpsc::Receiver<ConfigUpdateMsg>> = None;

        #[cfg(feature = "http")]
        {
            if self.config.http.enabled {
                let (ftx, frx) = mpsc::channel();
                let (ctx, crx) = mpsc::channel();
                frame_tx = Some(ftx);
                config_rx = Some(crx);

                let web_handle = crate::web::start(
                    self.config.http.port,
                    frx,
                    ctx,
                    self.running.clone(),
                    crate::web::UiState::new(&self.config),
                )
                .map_err(|e| EngineError::Thread(e.to_string()))?;

                self.web_thread = Some(web_handle);
            }
        }

        // Start processing thread
        let config = self.config.clone();
        let ring_buffer = self.ring_buffer.clone();
        let running = self.running.clone();

        let handle = thread::Builder::new()
            .name("visualizer".to_string())
            .spawn(move || {
                if let Err(e) =
                    run_processing_loop(config, ring_buffer, running, frame_tx, config_rx)
                {
                    log::error!("Processing loop error: {}", e);
                }
            })
            .map_err(|e| EngineError::Thread(e.to_string()))?;

        self.processing_thread = Some(handle);

        log::info!("Engine started");
        Ok(())
    }

    /// Stop the visualizer
    pub fn stop(&mut self) -> Result<(), EngineError> {
        // Skip if already cleaned up (e.g. when Drop runs after explicit stop)
        let nothing_to_do = self.audio_backend.is_none() && self.processing_thread.is_none();
        #[cfg(feature = "http")]
        let nothing_to_do = nothing_to_do && self.web_thread.is_none();
        if nothing_to_do {
            return Ok(());
        }

        self.running.store(false, Ordering::SeqCst);

        // Stop audio backend
        if let Some(ref mut audio) = self.audio_backend {
            audio.stop()?;
        }
        self.audio_backend = None;

        // Wait for processing thread
        if let Some(handle) = self.processing_thread.take() {
            handle
                .join()
                .map_err(|_| EngineError::Thread("Thread join failed".to_string()))?;
        }

        // Wait for web server thread
        #[cfg(feature = "http")]
        {
            if let Some(handle) = self.web_thread.take() {
                let _ = handle.join();
            }
        }

        log::info!("Engine stopped");
        Ok(())
    }

    /// Check if engine is running
    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    /// Get the running flag for external shutdown
    pub fn running_flag(&self) -> Arc<AtomicBool> {
        self.running.clone()
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

/// Create an effect and apply the configured parameters
fn create_effect(
    registry: &EffectRegistry,
    name: &str,
    params: &EffectParams,
    layout: &Layout,
) -> Result<Box<dyn Effect>, EffectError> {
    let mut effect = registry.create(name, layout)?;
    if let Some(brightness) = params.brightness {
        let _ = effect.set_param("brightness", brightness);
    }
    if let Some(speed) = params.speed {
        let _ = effect.set_param("speed", speed);
    }
    Ok(effect)
}

/// LED device with its own effect, fed from the shared audio analysis
struct OutputChannel {
    config: ResolvedOutput,
    layout: Layout,
    rgb_order: RgbOrder,
    effect: Box<dyn Effect>,
    leds: Vec<Rgb>,
    /// None while the device is released due to silence
    sender: Option<Box<dyn LedOutput>>,
}

impl OutputChannel {
    fn new(config: ResolvedOutput, registry: &EffectRegistry) -> Result<Self, EngineError> {
        let layout = config.leds.layout();

        let effect = create_effect(
            registry,
            &config.effect.name,
            &config.effect.params,
            &layout,
        )?;

        let mut channel = Self {
            layout,
            rgb_order: RgbOrder::parse(config.leds.order()),
            effect,
            leds: vec![Rgb::black(); layout.led_count()],
            sender: None,
            config,
        };
        channel.connect()?;
        Ok(channel)
    }

    fn is_connected(&self) -> bool {
        self.sender.is_some()
    }

    fn connect(&mut self) -> Result<(), OutputError> {
        self.sender = Some(create_output(
            &self.config.protocol,
            &self.config.target,
            self.config.universe,
            self.layout.led_count(),
        )?);
        Ok(())
    }

    /// Switch to another effect, keeping the configured parameters
    fn set_effect(&mut self, registry: &EffectRegistry, name: &str) -> Result<(), EffectError> {
        self.effect = create_effect(registry, name, &self.config.effect.params, &self.layout)?;
        Ok(())
    }

    fn set_brightness(&mut self, brightness: f32) {
        self.config.effect.params.brightness = Some(brightness);
        let _ = self.effect.set_param("brightness", brightness);
    }

    fn render(&mut self, ctx: &FrameContext) {
        self.effect.render(ctx, &mut self.leds);
    }

    /// Send the rendered frame. Errors are only logged, so that one device
    /// cannot affect the others.
    fn send(&mut self) {
        reorder_leds(&mut self.leds, self.rgb_order);
        if let Some(ref mut sender) = self.sender
            && let Err(e) = sender.send(&self.leds)
        {
            log::warn!("Output to {} failed: {}", self.config.target, e);
        }
    }

    /// Turn off the LEDs and disconnect
    fn release(&mut self) {
        self.leds.fill(Rgb::black());
        self.send();
        self.sender = None;
    }
}

/// Main processing loop
fn run_processing_loop(
    config: Config,
    ring_buffer: Arc<RingBuffer<f32>>,
    running: Arc<AtomicBool>,
    frame_tx: Option<mpsc::Sender<FrameData>>,
    config_rx: Option<mpsc::Receiver<ConfigUpdateMsg>>,
) -> Result<(), EngineError> {
    // Initialize DSP pipeline
    let dsp_config = DspConfig {
        fft_size: config.dsp.fft_size,
        mel_bands: config.dsp.mel_bands,
        sample_rate: config.audio.sample_rate,
        freq_min: config.dsp.freq_min,
        freq_max: config.dsp.freq_max,
        smoothing: config.dsp.smoothing,
        beat_sensitivity: config.dsp.beat_sensitivity,
    };
    let mut dsp = DspPipeline::new(&dsp_config)?;

    // Initialize outputs, each with its own effect
    let registry = EffectRegistry::new();
    let mut channels = config
        .resolved_outputs()
        .into_iter()
        .map(|output| OutputChannel::new(output, &registry))
        .collect::<Result<Vec<_>, _>>()?;

    // Initialize rate limiter
    let mut rate_limiter = RateLimiter::new(config.output.fps);

    // Allocate buffers
    let fft_size = config.dsp.fft_size;
    let mut audio_buffer = vec![0.0f32; fft_size];

    let mut frame_count: u64 = 0;
    let idle_timeout = if config.output.idle_timeout > 0 {
        Some(std::time::Duration::from_secs(
            config.output.idle_timeout * 60,
        ))
    } else {
        None
    };
    let silence_threshold = config.output.silence_threshold.max(0.0);
    let mut last_audio_time = std::time::Instant::now();
    let mut last_frame_time = std::time::Instant::now();
    let mut idle = false;

    for channel in &channels {
        log::info!(
            "{} effect on {} LEDs at {}",
            channel.config.effect.name,
            channel.leds.len(),
            channel.config.target
        );
    }
    log::info!(
        "Processing loop started: {} output(s), {} FPS",
        channels.len(),
        config.output.fps
    );

    // Main loop
    while running.load(Ordering::Relaxed) {
        // Handle config updates from web UI
        if let Some(ref rx) = config_rx {
            while let Ok(msg) = rx.try_recv() {
                match msg {
                    ConfigUpdateMsg::SetEffect(index, name) => {
                        if let Some(channel) = channels.get_mut(index) {
                            match channel.set_effect(&registry, &name) {
                                Ok(()) => {
                                    log::info!("{}: effect {}", channel.config.target, name)
                                }
                                Err(e) => log::warn!("Failed to set effect '{}': {}", name, e),
                            }
                        }
                    }
                    ConfigUpdateMsg::SetBrightness(index, v) => {
                        if let Some(channel) = channels.get_mut(index) {
                            channel.set_brightness(v);
                        }
                    }
                    ConfigUpdateMsg::SetSmoothing(v) => {
                        dsp.set_smoothing(v);
                    }
                    ConfigUpdateMsg::SetBeatSensitivity(v) => {
                        dsp.set_beat_sensitivity(v);
                    }
                }
            }
        }

        // Read audio samples from ring buffer
        let samples_read = ring_buffer.pop_slice(&mut audio_buffer);

        if samples_read >= fft_size {
            // Gate on signal energy, not mere sample presence: a DAC or ALSA
            // loopback streams continuously even during silence, so keying the
            // idle timer off "samples arrived" would hold the channel forever.
            let active = rms(&audio_buffer[..fft_size]) >= silence_threshold;

            if active {
                last_audio_time = std::time::Instant::now();

                // Reconnect outputs if we were idle. Deliberately do NOT reset the
                // DSP/effects here: the AGC freezes its gain during silence (it
                // only adapts on peaks > 0.001), so the preserved gain lets the
                // strip light up at the correct level immediately on resume.
                // Resetting would drop the gain to 1.0 and leave low-energy bands
                // dark while the AGC slowly re-adapts.
                if idle {
                    log::info!("Audio resumed, reconnecting output");
                    idle = false;
                }
                for channel in channels.iter_mut().filter(|c| !c.is_connected()) {
                    if let Err(e) = channel.connect() {
                        log::warn!("Failed to reconnect {}: {}", channel.config.target, e);
                    }
                }
            }

            // While connected, keep processing — silent input renders to (near)
            // black and lets effects fade out naturally until the idle timeout.
            if !idle {
                // Process through DSP pipeline
                let sample_rate = ring_buffer.sample_rate();
                if sample_rate != 0 && sample_rate != dsp.sample_rate() {
                    log::info!("Analyzing audio at {}Hz", sample_rate);
                    dsp.set_sample_rate(sample_rate)?;
                }
                let dsp_result = dsp.process(&audio_buffer);

                // Render all outputs
                let dt = last_frame_time.elapsed().as_secs_f32();
                last_frame_time = std::time::Instant::now();
                let ctx = FrameContext {
                    mel_bands: dsp_result.mel_bands,
                    magnitude: dsp_result.magnitude,
                    beat: dsp_result.beat,
                    dt,
                };
                for channel in channels.iter_mut().filter(|c| c.is_connected()) {
                    channel.render(&ctx);
                }

                // Show all outputs in the web UI (~30fps: every other frame)
                if let Some(ref tx) = frame_tx
                    && frame_count.is_multiple_of(2)
                {
                    let _ = tx.send(FrameData {
                        outputs: channels.iter().map(|c| c.leds.clone()).collect(),
                        mel_bands: dsp_result.mel_bands.to_vec(),
                        beat: dsp_result.beat,
                    });
                }

                for channel in channels.iter_mut().filter(|c| c.is_connected()) {
                    channel.send();
                }

                frame_count += 1;
            }
        }

        // Release the output after sustained silence so a WLED controller can
        // revert to its normal lighting (it times out realtime mode on its own
        // once packets stop arriving).
        if let Some(timeout) = idle_timeout
            && !idle
            && last_audio_time.elapsed() >= timeout
        {
            log::info!(
                "No audio for {} min, releasing output connection",
                config.output.idle_timeout
            );
            channels.iter_mut().for_each(OutputChannel::release);
            idle = true;
        }

        // Rate limiting
        rate_limiter.wait();
    }

    // Turn off LEDs on shutdown
    channels.iter_mut().for_each(OutputChannel::release);

    log::info!(
        "Processing loop stopped. Frames: {}, Dropped: {}",
        rate_limiter.frame_count(),
        rate_limiter.dropped_frames()
    );

    Ok(())
}

/// Root-mean-square amplitude of a sample buffer, used to distinguish real
/// audio from a silent-but-still-streaming input.
fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f32 = samples.iter().map(|s| s * s).sum();
    (sum_sq / samples.len() as f32).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::UdpSocket;
    use std::time::Duration;

    const DDP_PORT: u16 = 4048;
    const DDP_HEADER_SIZE: usize = 10;

    fn receiver(ip: &str) -> UdpSocket {
        let socket = UdpSocket::bind((ip, DDP_PORT)).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        socket
    }

    /// LED data of the next DDP packet
    fn receive(socket: &UdpSocket) -> Vec<u8> {
        let mut buf = [0u8; 2048];
        let len = socket.recv(&mut buf).expect("no packet received");
        buf[DDP_HEADER_SIZE..len].to_vec()
    }

    fn is_black(data: &[u8]) -> bool {
        data.iter().all(|&v| v == 0)
    }

    #[test]
    fn outputs_show_their_own_effects() {
        let strip = receiver("127.0.0.81");
        let matrix = receiver("127.0.0.82");
        let config = Config::parse(
            r#"
            [effect]
            name = "pulse"
            [output]
            protocol = "ddp"
            [output.leds]
            rgb_order = "RGB"
            [[outputs]]
            target = "127.0.0.81"
            leds = { count = 10 }
            [[outputs]]
            target = "127.0.0.82"
            effect = "spectrogram"
            leds = { layout = "matrix", width = 8, height = 4, serpentine = false }
            "#,
        )
        .unwrap();

        let ring_buffer = Arc::new(RingBuffer::new(8192));
        let running = Arc::new(AtomicBool::new(true));
        let handle = {
            let (ring_buffer, running) = (ring_buffer.clone(), running.clone());
            thread::spawn(move || run_processing_loop(config, ring_buffer, running, None, None))
        };

        // Play a 100 Hz tone until both outputs have shown something
        let mut phase = 0.0f32;
        let (mut strip_frame, mut matrix_frame) = (Vec::new(), Vec::new());
        for _ in 0..30 {
            for _ in 0..512 {
                phase = (phase + 100.0 / 48000.0).fract();
                ring_buffer.push((phase * std::f32::consts::TAU).sin() * 0.5);
            }
            strip_frame = receive(&strip);
            matrix_frame = receive(&matrix);
        }
        running.store(false, Ordering::SeqCst);
        handle.join().unwrap().unwrap();

        // "pulse" lights the whole strip
        assert_eq!(strip_frame.len(), 10 * 3);
        assert!(strip_frame.chunks(3).all(|led| !is_black(led)));

        // The spectrogram shows the low tone in the bottom row only
        assert_eq!(matrix_frame.len(), 8 * 4 * 3);
        let rows: Vec<&[u8]> = matrix_frame.chunks(8 * 3).collect();
        assert!(is_black(rows[0]) && !is_black(rows[3]));

        // Both are turned off at the end
        assert!(is_black(&receive(&strip)));
        assert!(is_black(&receive(&matrix)));
    }

    #[test]
    fn released_output_can_reconnect() {
        let socket = receiver("127.0.0.83");
        let config = Config::parse(
            r#"
            [effect]
            name = "pulse"
            [output]
            protocol = "ddp"
            target = "127.0.0.83"
            [output.leds]
            count = 10
            "#,
        )
        .unwrap();
        let output = config.resolved_outputs().remove(0);
        let mut channel = OutputChannel::new(output, &EffectRegistry::new()).unwrap();
        let ctx = FrameContext {
            mel_bands: &[0.5; 24],
            magnitude: &[0.1; 257],
            beat: Some(1.0),
            dt: 1.0 / 60.0,
        };

        channel.render(&ctx);
        channel.send();
        assert!(!is_black(&receive(&socket)));

        channel.release();
        assert!(!channel.is_connected());
        assert!(is_black(&receive(&socket)));

        channel.connect().unwrap();
        channel.render(&ctx);
        channel.send();
        assert!(!is_black(&receive(&socket)));
    }

    #[test]
    fn rms_of_silence_is_zero() {
        assert_eq!(rms(&[0.0; 512]), 0.0);
        assert_eq!(rms(&[]), 0.0);
    }

    #[test]
    fn rms_of_full_scale_dc_is_one() {
        assert!((rms(&[1.0; 256]) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn quiet_signal_exceeds_default_threshold() {
        // A -40 dBFS sine (amplitude 0.01) sits well above the 0.001 default,
        // while a near-silent -80 dBFS floor stays below it.
        let quiet: Vec<f32> = (0..512).map(|i| 0.01 * (i as f32 * 0.3).sin()).collect();
        assert!(rms(&quiet) >= 0.001);

        let floor: Vec<f32> = (0..512).map(|i| 0.0001 * (i as f32 * 0.3).sin()).collect();
        assert!(rms(&floor) < 0.001);
    }
}
