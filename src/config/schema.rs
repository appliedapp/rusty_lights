// SPDX-License-Identifier: GPL-3.0-only
// Copyright (c) 2026 appliedappliance GmbH
//! Configuration schema definitions

use crate::layout::Layout;
use serde::Deserialize;

/// Main configuration structure
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Config {
    pub audio: AudioConfig,
    pub dsp: DspConfig,
    pub effect: EffectConfig,
    pub output: OutputConfig,
    /// LED devices with their own effect. When present, `output` and `effect`
    /// only provide the defaults for them.
    pub outputs: Vec<DeviceConfig>,
    pub http: HttpConfig,
}

impl Config {
    /// All LED devices to drive, with defaults filled in. Never empty.
    ///
    /// Without `[[outputs]]` this is the single device from `[output]`, showing
    /// the effect from `[effect]`.
    pub fn resolved_outputs(&self) -> Vec<ResolvedOutput> {
        let default = ResolvedOutput {
            protocol: self.output.protocol.clone(),
            target: self.output.target.clone(),
            universe: self.output.universe,
            leds: self.output.leds.clone(),
            effect: self.effect.clone(),
        };
        if self.outputs.is_empty() {
            return vec![default];
        }

        self.outputs
            .iter()
            .map(|device| {
                let mut leds = device.leds.clone();
                leds.rgb_order = leds.rgb_order.or_else(|| default.leds.rgb_order.clone());
                ResolvedOutput {
                    protocol: device
                        .protocol
                        .clone()
                        .unwrap_or_else(|| default.protocol.clone()),
                    target: device.target.clone(),
                    universe: device.universe.unwrap_or(default.universe),
                    leds,
                    effect: EffectConfig {
                        name: device
                            .effect
                            .clone()
                            .unwrap_or_else(|| default.effect.name.clone()),
                        params: device.params.or(&default.effect.params),
                    },
                }
            })
            .collect()
    }
}

// Default is derived via serde(default) on all fields

/// Audio capture configuration
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct AudioConfig {
    /// Audio backend: "auto", "pipewire", "alsa", or "fifo". "auto" uses PipeWire
    /// if it is included in the build, otherwise ALSA.
    pub backend: String,
    /// Device name or "auto" for automatic selection
    pub device: String,
    /// Preferred sample rate in Hz. The actual rate of the device is detected,
    /// except for "fifo", where this has to match the player.
    pub sample_rate: u32,
    /// Audio chunk size in samples
    pub chunk_size: usize,
    /// Path to FIFO named pipe (used when backend = "fifo")
    pub fifo_path: Option<String>,
}

impl Default for AudioConfig {
    fn default() -> Self {
        Self {
            backend: "auto".to_string(),
            device: "auto".to_string(),
            sample_rate: 48000,
            chunk_size: 512,
            fifo_path: None,
        }
    }
}

/// DSP processing configuration
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct DspConfig {
    /// FFT size (256, 512, or 1024)
    pub fft_size: usize,
    /// Number of Mel frequency bands
    pub mel_bands: usize,
    /// Minimum frequency for Mel bank (Hz)
    pub freq_min: f32,
    /// Maximum frequency for Mel bank (Hz)
    pub freq_max: f32,
    /// Smoothing factor (0.0 - 1.0)
    pub smoothing: f32,
    /// Beat detection sensitivity (1.0 - 3.0, higher = fewer beats)
    pub beat_sensitivity: f32,
}

impl Default for DspConfig {
    fn default() -> Self {
        Self {
            fft_size: 512,
            mel_bands: 24,
            freq_min: 20.0,
            freq_max: 18000.0,
            smoothing: 0.7,
            beat_sensitivity: 1.5,
        }
    }
}

/// Effect configuration
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct EffectConfig {
    /// Effect name
    pub name: String,
    /// Effect-specific parameters
    pub params: EffectParams,
}

impl Default for EffectConfig {
    fn default() -> Self {
        Self {
            name: "spectrum".to_string(),
            params: EffectParams::default(),
        }
    }
}

/// Effect-specific parameters
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct EffectParams {
    /// Color gradient name
    pub gradient: Option<String>,
    /// Mirror the effect
    pub mirror: Option<bool>,
    /// Effect speed multiplier
    pub speed: Option<f32>,
    /// Brightness (0.0 - 1.0)
    pub brightness: Option<f32>,
}

impl EffectParams {
    /// Fill in parameters that are not set from `defaults`
    fn or(&self, defaults: &Self) -> Self {
        Self {
            gradient: self.gradient.clone().or_else(|| defaults.gradient.clone()),
            mirror: self.mirror.or(defaults.mirror),
            speed: self.speed.or(defaults.speed),
            brightness: self.brightness.or(defaults.brightness),
        }
    }
}

/// Output configuration
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct OutputConfig {
    /// Output protocol: "e131", "ddp", or "artnet"
    pub protocol: String,
    /// Target address (multicast or unicast IP)
    pub target: String,
    /// Starting universe number (for E1.31 and Art-Net). Every 170 LEDs take up
    /// one universe, so 300 LEDs starting at universe 1 use universes 1 and 2.
    pub universe: u16,
    /// Target frames per second
    pub fps: u32,
    /// Idle timeout in minutes (0 = disabled). Releases the output connection
    /// after the audio stays silent (RMS below `silence_threshold`) for this
    /// long, freeing the DDP/sACN channel so a WLED controller can revert to
    /// its normal lighting. Reconnects automatically when audio resumes.
    pub idle_timeout: u64,
    /// RMS amplitude (linear, 0.0–1.0) below which audio counts as silence for
    /// the idle timeout. Default ≈ -60 dBFS; raise it if a noisy DAC/loopback
    /// floor keeps the connection alive during true silence.
    pub silence_threshold: f32,
    /// LED configuration
    pub leds: LedConfig,
    /// Optional output segments for multi-controller setups
    #[serde(default)]
    pub segments: Vec<OutputSegment>,
}

impl Default for OutputConfig {
    fn default() -> Self {
        Self {
            protocol: "e131".to_string(),
            target: "239.255.0.1".to_string(),
            universe: 1,
            fps: 60,
            idle_timeout: 1,
            silence_threshold: 0.001,
            leds: LedConfig::default(),
            segments: Vec::new(),
        }
    }
}

/// LED device with its own effect (`[[outputs]]`)
///
/// Everything except `target` and `leds` falls back to `[output]` and `[effect]`.
#[derive(Debug, Clone, Deserialize)]
pub struct DeviceConfig {
    /// Target address (multicast or unicast IP)
    pub target: String,
    /// Output protocol: "e131", "ddp", or "artnet"
    pub protocol: Option<String>,
    /// Starting universe number (for E1.31 and Art-Net)
    pub universe: Option<u16>,
    /// Effect name
    pub effect: Option<String>,
    /// Effect-specific parameters
    #[serde(default)]
    pub params: EffectParams,
    /// LED configuration. Only `rgb_order` falls back to `[output.leds]`.
    #[serde(default)]
    pub leds: LedConfig,
}

/// LED device with all defaults filled in, see [`Config::resolved_outputs`]
#[derive(Debug, Clone)]
pub struct ResolvedOutput {
    pub protocol: String,
    pub target: String,
    pub universe: u16,
    pub leds: LedConfig,
    pub effect: EffectConfig,
}

/// LED strip configuration
///
/// Fields are optional so that values not explicitly set in the config
/// can be auto-detected from WLED devices.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct LedConfig {
    /// Total number of LEDs (auto-detected from WLED when absent).
    ///
    /// Ignored for `layout = "matrix"`, where the count is derived from
    /// `width * height`.
    pub count: Option<usize>,
    /// Order in which the colors are sent: "RGB" (default), "GRB", "BGR", etc.
    ///
    /// Only needed for controllers that pass the data unchanged to the LEDs.
    /// WLED and most others expect RGB and apply the order of the LEDs themselves.
    pub rgb_order: Option<String>,
    /// LED arrangement: "strip" (default), "matrix", or "ring".
    pub layout: Option<String>,
    /// Matrix width in LEDs (columns). Required for `layout = "matrix"`.
    pub width: Option<usize>,
    /// Matrix height in LEDs (rows). Required for `layout = "matrix"`.
    pub height: Option<usize>,
    /// Whether a matrix is wired in serpentine (boustrophedon) order, i.e. odd
    /// rows run right-to-left. Defaults to true, the most common panel wiring.
    pub serpentine: Option<bool>,
}

impl LedConfig {
    /// Resolved LED count, falling back to 300 if not configured.
    ///
    /// For a matrix this is `width * height`; otherwise the configured `count`.
    pub fn led_count(&self) -> usize {
        self.layout().led_count()
    }

    /// Resolved color order, "RGB" if not configured.
    pub fn order(&self) -> &str {
        self.rgb_order.as_deref().unwrap_or("RGB")
    }

    /// Resolve the physical LED [`Layout`] from the configured fields.
    ///
    /// A "matrix" layout without both `width` and `height` is invalid and
    /// falls back to a strip (a warning is logged) so a misconfiguration never
    /// panics the engine.
    pub fn layout(&self) -> Layout {
        let count = self.count.unwrap_or(300);
        match self
            .layout
            .as_deref()
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("matrix") => match (self.width, self.height) {
                (Some(width), Some(height)) => Layout::Matrix {
                    width,
                    height,
                    serpentine: self.serpentine.unwrap_or(true),
                },
                _ => {
                    log::warn!(
                        "layout = \"matrix\" requires both width and height; falling back to strip"
                    );
                    Layout::Strip { count }
                }
            },
            Some("ring") => Layout::Ring { count },
            _ => Layout::Strip { count },
        }
    }
}

/// HTTP server configuration
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct HttpConfig {
    /// Enable the HTTP/WebSocket server
    pub enabled: bool,
    /// Port to listen on
    pub port: u16,
}

impl Default for HttpConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            port: 8080,
        }
    }
}

/// Output segment for multi-controller setups
#[derive(Debug, Clone, Deserialize)]
pub struct OutputSegment {
    /// Target address for this segment
    pub target: String,
    /// Universe number
    pub universe: u16,
    /// Starting LED index
    pub start_led: usize,
    /// Ending LED index
    pub end_led: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_output_without_devices() {
        let config = Config::parse(
            r#"
            [effect]
            name = "pulse"
            [output]
            protocol = "ddp"
            target = "10.0.0.1"
            [output.leds]
            count = 42
            "#,
        )
        .unwrap();

        let outputs = config.resolved_outputs();
        assert_eq!(outputs.len(), 1);
        assert_eq!(outputs[0].protocol, "ddp");
        assert_eq!(outputs[0].target, "10.0.0.1");
        assert_eq!(outputs[0].leds.led_count(), 42);
        assert_eq!(outputs[0].effect.name, "pulse");
    }

    #[test]
    fn devices_override_defaults() {
        let config = Config::parse(
            r#"
            [effect]
            name = "chromafreq"
            [effect.params]
            brightness = 0.5
            [output]
            protocol = "ddp"
            target = "10.0.0.1"
            [output.leds]
            count = 42
            rgb_order = "RGB"

            [[outputs]]
            target = "10.0.0.2"
            leds = { count = 240 }

            [[outputs]]
            target = "10.0.0.3"
            protocol = "e131"
            universe = 5
            effect = "spectrogram"
            params = { speed = 2.0 }
            leds = { layout = "matrix", width = 32, height = 8, rgb_order = "BGR" }
            "#,
        )
        .unwrap();

        let outputs = config.resolved_outputs();
        assert_eq!(outputs.len(), 2, "[output] only provides defaults");

        let first = &outputs[0];
        assert_eq!((first.target.as_str(), first.universe), ("10.0.0.2", 1));
        assert_eq!(first.protocol, "ddp");
        assert_eq!(first.effect.name, "chromafreq");
        assert_eq!(first.effect.params.brightness, Some(0.5));
        assert_eq!(first.leds.led_count(), 240);
        assert_eq!(first.leds.order(), "RGB");

        let second = &outputs[1];
        assert_eq!((second.target.as_str(), second.universe), ("10.0.0.3", 5));
        assert_eq!(second.protocol, "e131");
        assert_eq!(second.effect.name, "spectrogram");
        assert_eq!(second.effect.params.speed, Some(2.0));
        assert_eq!(second.effect.params.brightness, Some(0.5));
        assert_eq!(second.leds.led_count(), 256);
        assert_eq!(second.leds.order(), "BGR");
    }

    #[test]
    fn colors_are_sent_as_rgb_by_default() {
        // WLED expects RGB and applies the order of the LEDs itself
        let config = Config::parse("[[outputs]]\ntarget = \"10.0.0.2\"").unwrap();
        assert_eq!(config.resolved_outputs()[0].leds.order(), "RGB");
        assert_eq!(Config::default().resolved_outputs()[0].leds.order(), "RGB");
    }

    #[test]
    fn led_count_is_not_inherited() {
        let config =
            Config::parse("[output.leds]\ncount = 42\n[[outputs]]\ntarget = \"10.0.0.2\"").unwrap();
        assert_eq!(config.resolved_outputs()[0].leds.count, None);
    }

    #[test]
    fn device_needs_target() {
        assert!(Config::parse("[[outputs]]\neffect = \"pulse\"").is_err());
    }

    #[test]
    fn example_config_is_valid() {
        let example = include_str!("../../rusty_lights.example.toml");
        let config = Config::parse(example).unwrap();
        assert_eq!(config.resolved_outputs().len(), 1);
        // Not every build includes every backend
        assert_eq!(config.audio.backend, "auto");

        // The commented-out devices at the end must work as well
        let (_, devices) = example.split_once("# [[outputs]]").unwrap();
        let devices = format!("[[outputs]]{}", devices.replace("\n# ", "\n"));
        let outputs = Config::parse(&devices).unwrap().resolved_outputs();
        assert_eq!(outputs.len(), 2);
        assert!(outputs.iter().all(|output| output.protocol == "ddp"));
    }
}
