// SPDX-License-Identifier: GPL-3.0-only
// Copyright (c) 2026 appliedappliance GmbH
//! Core visualizer engine
//!
//! Orchestrates the full audio-to-LED pipeline.

use crate::audio::{AudioBackend, RingBuffer, create_backend};
use crate::config::Config;
use crate::dsp::{DspConfig, DspPipeline};
use crate::effects::{EffectRegistry, FrameContext, Rgb};
use crate::output::{RateLimiter, create_output};
use crate::util::{RgbOrder, reorder_leds};

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use thiserror::Error;

type FrameData = (Vec<Rgb>, Vec<f32>, Option<f32>);

/// Config update messages from the web UI
#[derive(Debug)]
pub enum ConfigUpdateMsg {
    SetEffect(String),
    SetBrightness(f32),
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
                    self.config.effect.name.clone(),
                    self.config.effect.params.brightness.unwrap_or(1.0),
                    self.config.dsp.smoothing,
                    self.config.dsp.beat_sensitivity,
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

    // Resolve LED layout (strip/matrix/ring) once; effects and buffers derive from it.
    let layout = config.output.leds.layout();

    // Initialize effect
    let registry = EffectRegistry::new();
    let mut effect = registry.create(&config.effect.name, &layout)?;

    // Apply effect parameters
    if let Some(brightness) = config.effect.params.brightness {
        let _ = effect.set_param("brightness", brightness);
    }
    if let Some(speed) = config.effect.params.speed {
        let _ = effect.set_param("speed", speed);
    }

    // Initialize output
    let output = create_output(
        &config.output.protocol,
        &config.output.target,
        config.output.universe,
        layout.led_count(),
    )?;

    // Initialize rate limiter
    let mut rate_limiter = RateLimiter::new(config.output.fps);

    // Allocate buffers
    let fft_size = config.dsp.fft_size;
    let num_leds = layout.led_count();
    let rgb_order = RgbOrder::parse(config.output.leds.order());

    let mut audio_buffer = vec![0.0f32; fft_size];
    let mut led_buffer = vec![Rgb::black(); num_leds];

    let mut frame_count: u64 = 0;
    let mut output: Option<Box<dyn crate::output::LedOutput>> = Some(output);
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

    log::info!(
        "Processing loop started: {} LEDs, {} FPS, {} effect",
        num_leds,
        config.output.fps,
        config.effect.name
    );

    // Main loop
    while running.load(Ordering::Relaxed) {
        // Handle config updates from web UI
        if let Some(ref rx) = config_rx {
            while let Ok(msg) = rx.try_recv() {
                match msg {
                    ConfigUpdateMsg::SetEffect(name) => match registry.create(&name, &layout) {
                        Ok(new_effect) => {
                            effect = new_effect;
                            log::info!("Effect changed to: {}", name);
                        }
                        Err(e) => log::warn!("Failed to set effect '{}': {}", name, e),
                    },
                    ConfigUpdateMsg::SetBrightness(v) => {
                        let _ = effect.set_param("brightness", v);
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

                // Reconnect output if we were idle
                if idle {
                    log::info!("Audio resumed, reconnecting output");
                    match create_output(
                        &config.output.protocol,
                        &config.output.target,
                        config.output.universe,
                        num_leds,
                    ) {
                        Ok(new_output) => {
                            output = Some(new_output);
                            idle = false;
                            // Deliberately do NOT reset the DSP/effect here: the
                            // AGC freezes its gain during silence (it only adapts
                            // on peaks > 0.001), so the preserved gain lets the
                            // strip light up at the correct level immediately on
                            // resume. Resetting would drop the gain to 1.0 and
                            // leave low-energy bands dark while the AGC slowly
                            // re-adapts.
                        }
                        Err(e) => log::warn!("Failed to reconnect output: {}", e),
                    }
                }
            }

            // While connected, keep processing — silent input renders to (near)
            // black and lets effects fade out naturally until the idle timeout.
            if !idle {
                // Process through DSP pipeline
                let dsp_result = dsp.process(&audio_buffer);

                // Render effect
                let dt = last_frame_time.elapsed().as_secs_f32();
                last_frame_time = std::time::Instant::now();
                let ctx = FrameContext {
                    mel_bands: dsp_result.mel_bands,
                    magnitude: dsp_result.magnitude,
                    beat: dsp_result.beat,
                    dt,
                };
                effect.render(&ctx, &mut led_buffer);

                // Send frame to web UI (~30fps: every other frame)
                if let Some(ref tx) = frame_tx
                    && frame_count.is_multiple_of(2)
                {
                    let _ = tx.send((
                        led_buffer.clone(),
                        dsp_result.mel_bands.to_vec(),
                        dsp_result.beat,
                    ));
                }

                // Apply RGB channel reordering directly on the Rgb slice
                reorder_leds(&mut led_buffer, rgb_order);

                // Send to output
                if let Some(ref mut out) = output
                    && let Err(e) = out.send(&led_buffer)
                {
                    log::warn!("Output send failed: {}", e);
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
            // Send a final black frame before disconnecting.
            if let Some(ref mut out) = output {
                led_buffer.fill(Rgb::black());
                let _ = out.send(&led_buffer);
            }
            output = None;
            idle = true;
        }

        // Rate limiting
        rate_limiter.wait();
    }

    // Turn off LEDs on shutdown
    led_buffer.fill(Rgb::black());
    if let Some(ref mut out) = output {
        let _ = out.send(&led_buffer);
    }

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
    use super::rms;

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
