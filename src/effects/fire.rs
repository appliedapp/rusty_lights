// SPDX-License-Identifier: GPL-3.0-only
// Copyright (c) 2026 appliedappliance GmbH
//! Flames fanned by the music
//!
//! Heat is created in the bottom row, rises and cools down on its way. The bass
//! fans the whole fire, and the other frequencies fan the part above them, low
//! frequencies on the left. On a strip or ring, only the embers are visible.

use super::bands::BandLevels;
use super::{Effect, EffectError, FrameContext, Gradient, Rgb};
use crate::layout::Layout;

/// Seconds the heat takes from the bottom to the top at speed 1.0
const RISE_SECONDS: f32 = 0.4;

/// Heat of the bottom row without any accents in the music
const BASE_HEAT: f32 = 0.45;

/// Additional heat of the whole bottom row from the bass
const BASS_HEAT: f32 = 0.8;

/// Additional heat from the frequencies of a column
const BAND_HEAT: f32 = 0.7;

/// Time constant in seconds with which the fire starts and dies
const IGNITION_SECONDS: f32 = 0.7;

/// Matrix columns per frequency band
const COLUMNS_PER_BAND: usize = 3;

/// Flames fanned by the music
pub struct FireEffect {
    layout: Layout,
    bands: BandLevels,
    flames: Flames,
    /// Fraction of the next simulation step that has passed
    progress: f32,
    /// 0.0 = no music, 1.0 = burning
    ignition: f32,
    gradient: Gradient,
    speed: f32,
    brightness: f32,
}

impl FireEffect {
    /// Create a fire for the given layout
    pub fn new(layout: &Layout) -> Self {
        let num_bands = layout.width().div_ceil(COLUMNS_PER_BAND).max(1);
        Self {
            layout: *layout,
            bands: BandLevels::new(num_bands),
            flames: Flames::new(layout.width(), layout.height()),
            progress: 0.0,
            ignition: 0.0,
            gradient: Gradient::from_colors(
                &[
                    Rgb::new(0, 0, 0),
                    Rgb::new(110, 8, 0),
                    Rgb::new(225, 45, 0),
                    Rgb::new(255, 105, 0),
                    Rgb::new(255, 170, 10),
                    Rgb::new(255, 220, 70),
                ],
                256,
            ),
            speed: 1.0,
            brightness: 1.0,
        }
    }
}

/// Heat simulation, row by row from the bottom
struct Flames {
    width: usize,
    height: usize,
    /// Heat of every LED after the last step
    heat: Box<[f32]>,
    /// Heat before the last step
    previous: Box<[f32]>,
    /// State of the random number generator
    random: u32,
}

impl Flames {
    fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            heat: vec![0.0; width * height].into_boxed_slice(),
            previous: vec![0.0; width * height].into_boxed_slice(),
            random: 0x9E37_79B9,
        }
    }

    /// Let the heat rise by one row
    ///
    /// # Arguments
    /// * `levels` - Levels of the frequency bands, spread across the width
    /// * `ignition` - 0.0 = creates no new heat, 1.0 = burning
    fn step(&mut self, levels: &[f32], ignition: f32) {
        std::mem::swap(&mut self.heat, &mut self.previous);
        let (width, height) = (self.width, self.height);
        let last_band = levels.len() - 1;
        let mut random = self.random;

        for x in 0..width {
            // Blend between the centers of the bands
            let position = ((x as f32 + 0.5) / width as f32 * levels.len() as f32 - 0.5).max(0.0);
            let band = (position as usize).min(last_band);
            let next = (band + 1).min(last_band);
            let level = levels[band] + (levels[next] - levels[band]) * position.fract();

            let target = BASE_HEAT + BASS_HEAT * levels[0] + BAND_HEAT * level;
            let flicker = 0.6 + 0.6 * next_random(&mut random);
            self.heat[x] = (self.previous[x] * 0.3 + target * flicker * ignition * 0.7).min(1.3);
        }

        // On average, full heat is enough to reach the top
        let cooling = 1.0 / height as f32;
        for y in 1..height {
            for x in 0..width {
                let below = |x: usize| self.previous[(y - 1) * width + x];
                let rising =
                    (below(x.saturating_sub(1)) + 3.0 * below(x) + below((x + 1).min(width - 1)))
                        / 5.0;
                // Mostly little, sometimes strong cooling creates flame tips
                let cooled = cooling * 3.2 * next_random(&mut random).powi(2);
                self.heat[y * width + x] = (rising - cooled).max(0.0);
            }
        }
        self.random = random;
    }
}

/// Random number from 0.0 to 1.0 (xorshift)
fn next_random(state: &mut u32) -> f32 {
    *state ^= *state << 13;
    *state ^= *state >> 17;
    *state ^= *state << 5;
    *state as f32 / u32::MAX as f32
}

impl Effect for FireEffect {
    fn name(&self) -> &'static str {
        "fire"
    }

    fn render(&mut self, ctx: &FrameContext, output: &mut [Rgb]) {
        let levels = self.bands.update(ctx.magnitude, ctx.dt);
        let playing = levels.iter().any(|&level| level > 0.0);
        let target = if playing { 1.0 } else { 0.0 };
        let weight = 1.0 - (-ctx.dt / IGNITION_SECONDS).exp();
        self.ignition += (target - self.ignition) * weight;

        let (width, height) = (self.flames.width, self.flames.height);
        self.progress += height as f32 / RISE_SECONDS * self.speed * ctx.dt;
        for _ in 0..(self.progress as usize).min(height) {
            self.flames.step(levels, self.ignition);
        }
        self.progress = self.progress.fract();

        // Blend between the last two steps for smooth movement
        let Flames { heat, previous, .. } = &self.flames;
        for y in 0..height {
            for x in 0..width {
                let i = y * width + x;
                let heat = previous[i] + (heat[i] - previous[i]) * self.progress;
                if let Some(led) = output.get_mut(self.layout.index(x, height - 1 - y)) {
                    *led = self.gradient.get(heat.min(1.0)).scale(self.brightness);
                }
            }
        }
    }

    fn set_param(&mut self, name: &str, value: f32) -> Result<(), EffectError> {
        match name {
            "brightness" => {
                self.brightness = value.clamp(0.0, 1.0);
                Ok(())
            }
            "speed" => {
                self.speed = value.clamp(0.1, 10.0);
                Ok(())
            }
            _ => Err(EffectError::InvalidParameter(name.to_string())),
        }
    }

    fn reset(&mut self) {
        self.bands.reset();
        self.flames.heat.fill(0.0);
        self.flames.previous.fill(0.0);
        self.progress = 0.0;
        self.ignition = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAYOUT: Layout = Layout::Matrix {
        width: 32,
        height: 8,
        serpentine: true,
    };

    /// Play a spectrum and return the flame height of every column
    fn play(effect: &mut FireEffect, magnitude: &[f32], seconds: f32, fps: f32) -> Vec<usize> {
        let mut output = vec![Rgb::black(); LAYOUT.led_count()];
        for _ in 0..(seconds * fps) as usize {
            let ctx = FrameContext {
                mel_bands: &[],
                magnitude,
                beat: None,
                dt: 1.0 / fps,
            };
            effect.render(&ctx, &mut output);
        }
        (0..32)
            .map(|x| {
                (0..8)
                    .filter(|&y| output[LAYOUT.index(x, y)].r > 60)
                    .count()
            })
            .collect()
    }

    fn sum(heights: &[usize]) -> usize {
        heights.iter().sum()
    }

    #[test]
    fn bass_fans_the_whole_fire() {
        let mut effect = FireEffect::new(&LAYOUT);
        let quiet = play(&mut effect, &[0.01; 257], 5.0, 60.0);
        assert!(quiet.iter().all(|&height| height > 0), "{:?}", quiet);

        let mut magnitude = [0.01; 257];
        magnitude[1] = 0.2;
        let loud = play(&mut effect, &magnitude, 0.5, 60.0);
        for half in [0..16, 16..32] {
            let (quiet, loud) = (sum(&quiet[half.clone()]), sum(&loud[half]));
            assert!(loud > quiet + 16, "{} -> {}", quiet, loud);
        }
    }

    #[test]
    fn treble_fans_the_right_side() {
        let mut effect = FireEffect::new(&LAYOUT);
        play(&mut effect, &[0.01; 257], 5.0, 60.0);
        let mut magnitude = [0.01; 257];
        magnitude[100..170].fill(0.1);
        let heights = play(&mut effect, &magnitude, 0.5, 60.0);
        assert!(
            sum(&heights[24..]) > sum(&heights[..8]) + 8,
            "{:?}",
            heights
        );
    }

    #[test]
    fn fire_dies_in_silence() {
        let mut effect = FireEffect::new(&LAYOUT);
        assert!(sum(&play(&mut effect, &[0.1; 257], 2.0, 60.0)) > 0);

        let mut output = vec![Rgb::new(9, 9, 9); LAYOUT.led_count()];
        play(&mut effect, &[0.0; 257], 6.0, 60.0);
        let ctx = FrameContext {
            mel_bands: &[],
            magnitude: &[0.0; 257],
            beat: None,
            dt: 1.0 / 60.0,
        };
        effect.render(&ctx, &mut output);
        assert!(
            output
                .iter()
                .all(|led| led.r == 0 && led.g == 0 && led.b == 0)
        );
    }

    #[test]
    fn speed_does_not_depend_on_frame_rate() {
        // Heat reaches the upper half at the same time
        for (seconds, expected) in [(0.1, false), (1.5, true)] {
            for fps in [30.0, 120.0] {
                let mut effect = FireEffect::new(&LAYOUT);
                play(&mut effect, &[0.01; 257], 5.0, fps);
                let before = sum(&play(&mut effect, &[0.01; 257], 0.1, fps));
                let after = sum(&play(&mut effect, &[0.2; 257], seconds, fps));
                assert_eq!(
                    after > before + 64,
                    expected,
                    "{} fps: {} -> {}",
                    fps,
                    before,
                    after
                );
            }
        }
    }

    #[test]
    fn strip_shows_embers() {
        let mut effect = FireEffect::new(&Layout::Strip { count: 10 });
        let mut output = vec![Rgb::black(); 10];
        for _ in 0..60 {
            let ctx = FrameContext {
                mel_bands: &[],
                magnitude: &[0.1; 257],
                beat: None,
                dt: 1.0 / 60.0,
            };
            effect.render(&ctx, &mut output);
        }
        assert!(output.iter().all(|led| led.r > 0));
    }
}
