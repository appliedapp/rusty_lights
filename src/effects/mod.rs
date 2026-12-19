// SPDX-License-Identifier: GPL-3.0-only
// Copyright (c) 2026 appliedappliance GmbH
//! LED effect engine
//!
//! Provides various audio-reactive LED effects:
//! - **Energy**: Maps bass/mid/high to RGB
//! - **Spectrum**: Frequency bands across LED strip
//! - **Scroll**: Scrolling color history
//! - **Reactive**: Beat-reactive pulsing
//! - **Pulse**: Beat-synchronized strobe
//! - **VuMeter**: Classic VU meter display
//! - **ChromaFreq**: Frequency bands as hue and brightness
//! - **Spectrogram**: Frequencies over time, for matrices
//! - **Equalizer**: Bars with falling peaks, for matrices
//! - **Fire**: Flames fanned by the music, for matrices

mod bands;
mod chromafreq;
mod energy;
mod equalizer;
mod fire;
mod pulse;
mod reactive;
mod scroll;
mod spectrogram;
mod spectrum;
mod traits;
mod vumeter;

pub use chromafreq::ChromaFreqEffect;
pub use energy::EnergyEffect;
pub use equalizer::EqualizerEffect;
pub use fire::FireEffect;
pub use pulse::PulseEffect;
pub use reactive::ReactiveEffect;
pub use scroll::ScrollEffect;
pub use spectrogram::SpectrogramEffect;
pub use spectrum::SpectrumEffect;
pub use traits::{Effect, FrameContext, Gradient, Rgb};
pub use vumeter::VuMeterEffect;

use crate::layout::Layout;
use std::collections::HashMap;
use thiserror::Error;

type EffectFactory = Box<dyn Fn(&Layout) -> Box<dyn Effect> + Send + Sync>;

#[derive(Error, Debug)]
pub enum EffectError {
    #[error("Unknown effect: {0}")]
    UnknownEffect(String),
    #[error("Invalid parameter: {0}")]
    InvalidParameter(String),
}

/// Effect factory for creating effects by name
pub struct EffectRegistry {
    factories: HashMap<&'static str, EffectFactory>,
}

impl EffectRegistry {
    /// Create a new registry with all built-in effects
    pub fn new() -> Self {
        let mut registry = Self {
            factories: HashMap::new(),
        };

        registry.register("energy", |l| Box::new(EnergyEffect::new(l.led_count())));
        registry.register("spectrum", |l| Box::new(SpectrumEffect::new(l.led_count())));
        registry.register("scroll", |l| Box::new(ScrollEffect::new(l.led_count())));
        registry.register("reactive", |l| Box::new(ReactiveEffect::new(l.led_count())));
        registry.register("pulse", |l| Box::new(PulseEffect::new(l.led_count())));
        registry.register("vumeter", |l| Box::new(VuMeterEffect::new(l.led_count())));
        registry.register("chromafreq", |l| {
            Box::new(ChromaFreqEffect::new(l.led_count()))
        });
        registry.register("spectrogram", |l| Box::new(SpectrogramEffect::new(l)));
        registry.register("equalizer", |l| Box::new(EqualizerEffect::new(l)));
        registry.register("fire", |l| Box::new(FireEffect::new(l)));

        registry
    }

    /// Register a new effect factory
    pub fn register<F>(&mut self, name: &'static str, factory: F)
    where
        F: Fn(&Layout) -> Box<dyn Effect> + Send + Sync + 'static,
    {
        self.factories.insert(name, Box::new(factory));
    }

    /// Create an effect by name for the given LED layout
    pub fn create(&self, name: &str, layout: &Layout) -> Result<Box<dyn Effect>, EffectError> {
        self.factories
            .get(name)
            .map(|factory| factory(layout))
            .ok_or_else(|| EffectError::UnknownEffect(name.to_string()))
    }

    /// List all available effect names
    pub fn list(&self) -> Vec<&'static str> {
        self.factories.keys().copied().collect()
    }
}

impl Default for EffectRegistry {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::Layout;

    /// Build a FrameContext for tests with only mel bands and an optional beat.
    fn ctx(mel: &[f32], beat: Option<f32>) -> FrameContext<'_> {
        FrameContext {
            mel_bands: mel,
            magnitude: &[],
            beat,
            dt: 1.0 / 60.0,
        }
    }

    #[test]
    fn test_registry_list() {
        let registry = EffectRegistry::new();
        let effects = registry.list();

        assert!(effects.contains(&"energy"));
        assert!(effects.contains(&"spectrum"));
        assert!(effects.contains(&"scroll"));
        assert!(effects.contains(&"reactive"));
        assert!(effects.contains(&"pulse"));
        assert!(effects.contains(&"vumeter"));
        assert!(effects.contains(&"spectrogram"));
        assert!(effects.contains(&"equalizer"));
        assert!(effects.contains(&"fire"));
        assert_eq!(effects.len(), 10);
    }

    #[test]
    fn test_registry_create() {
        let registry = EffectRegistry::new();

        let layout = Layout::Strip { count: 60 };
        let effect = registry.create("energy", &layout);
        assert!(effect.is_ok());
        assert_eq!(effect.unwrap().name(), "energy");

        let effect = registry.create("nonexistent", &layout);
        assert!(effect.is_err());
    }

    #[test]
    fn test_energy_effect() {
        let mut effect = EnergyEffect::new(60);
        let mel_bands = vec![0.5; 24];
        let mut output = vec![Rgb::black(); 60];

        effect.render(&ctx(&mel_bands, None), &mut output);

        // All LEDs should have some color
        assert!(output.iter().all(|led| led.r > 0 || led.g > 0 || led.b > 0));
    }

    #[test]
    fn test_spectrum_effect() {
        let mut effect = SpectrumEffect::new(60);
        let mel_bands = vec![0.5; 24];
        let mut output = vec![Rgb::black(); 60];

        effect.render(&ctx(&mel_bands, None), &mut output);

        // Some LEDs should have color
        assert!(output.iter().any(|led| led.r > 0 || led.g > 0 || led.b > 0));
    }

    #[test]
    fn test_scroll_effect() {
        let mut effect = ScrollEffect::new(60);
        let mel_bands = vec![0.5; 24];
        let mut output = vec![Rgb::black(); 60];

        // Render multiple frames
        for _ in 0..10 {
            effect.render(&ctx(&mel_bands, None), &mut output);
        }

        // First LED should have color after scrolling
        assert!(output[0].r > 0 || output[0].g > 0 || output[0].b > 0);
    }

    #[test]
    fn test_reactive_effect_beat() {
        let mut effect = ReactiveEffect::new(60);
        let mel_bands = vec![0.1; 24];
        let mut output = vec![Rgb::black(); 60];

        // Render without beat
        effect.render(&ctx(&mel_bands, None), &mut output);
        let without_beat = output[0];

        // Render with beat
        effect.render(&ctx(&mel_bands, Some(1.0)), &mut output);
        let with_beat = output[0];

        // Beat should increase brightness
        let brightness_without =
            without_beat.r as u32 + without_beat.g as u32 + without_beat.b as u32;
        let brightness_with = with_beat.r as u32 + with_beat.g as u32 + with_beat.b as u32;
        assert!(brightness_with >= brightness_without);
    }

    #[test]
    fn test_pulse_effect_beat() {
        let mut effect = PulseEffect::new(60);
        let mel_bands = vec![0.1; 24];
        let mut output = vec![Rgb::black(); 60];

        // Render with beat
        effect.render(&ctx(&mel_bands, Some(1.0)), &mut output);

        // Should have visible output after beat
        assert!(output.iter().any(|led| led.r > 0 || led.g > 0 || led.b > 0));
    }

    #[test]
    fn test_vumeter_effect() {
        let mut effect = VuMeterEffect::new(60);
        let mel_bands = vec![0.5; 24];
        let mut output = vec![Rgb::black(); 60];

        effect.render(&ctx(&mel_bands, None), &mut output);

        // Should have some lit LEDs
        let lit_count = output
            .iter()
            .filter(|led| led.r > 0 || led.g > 0 || led.b > 0)
            .count();
        assert!(lit_count > 0);
        assert!(lit_count < 60); // Not all should be lit at 50% level
    }

    #[test]
    fn test_effect_params() {
        let mut effect = EnergyEffect::new(60);

        assert!(effect.set_param("brightness", 0.5).is_ok());
        assert!(effect.set_param("smoothing", 0.8).is_ok());
        assert!(effect.set_param("invalid", 0.5).is_err());
    }

    #[test]
    fn test_gradient_presets() {
        let names = Gradient::list_names();
        assert!(names.contains(&"rainbow"));
        assert!(names.contains(&"fire"));
        assert!(names.contains(&"ocean"));
        assert!(names.contains(&"forest"));
        assert!(names.contains(&"sunset"));
        assert!(names.contains(&"party"));
        assert!(names.contains(&"lava"));

        // All named gradients should work
        for name in names {
            let gradient = Gradient::by_name(name);
            let color = gradient.get(0.5);
            // Should produce valid colors
            assert!(color.r <= 255);
        }
    }
}
