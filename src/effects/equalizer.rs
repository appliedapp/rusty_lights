// SPDX-License-Identifier: GPL-3.0-only
// Copyright (c) 2026 appliedappliance GmbH
//! Equalizer bars with falling peaks
//!
//! Every column of a matrix shows a frequency range, low frequencies on the
//! left. On a strip or ring, the level is shown as brightness instead.

use super::bands::BandLevels;
use super::{Effect, EffectError, FrameContext, Gradient, Rgb};
use crate::layout::Layout;

/// Seconds a bar takes to fall from the top to the bottom at speed 1.0
const FALL_SECONDS: f32 = 0.6;

/// Seconds a peak stays before it falls
const PEAK_HOLD_SECONDS: f32 = 0.4;

/// Seconds a peak takes to fall from the top to the bottom at speed 1.0
const PEAK_FALL_SECONDS: f32 = 1.6;

/// Color of the peaks
const PEAK_COLOR: Rgb = Rgb {
    r: 180,
    g: 180,
    b: 180,
};

/// Bar of one frequency range, heights from 0.0 to 1.0
#[derive(Clone, Default)]
struct Bar {
    height: f32,
    peak: f32,
    /// Seconds since the peak was reached
    peak_age: f32,
}

/// Equalizer bars with falling peaks
pub struct EqualizerEffect {
    layout: Layout,
    bands: BandLevels,
    bars: Box<[Bar]>,
    /// Colors from the bottom to the top
    gradient: Gradient,
    /// Speed multiplier for falling bars and peaks
    speed: f32,
    brightness: f32,
}

impl EqualizerEffect {
    /// Create an equalizer with one bar per column of the layout
    pub fn new(layout: &Layout) -> Self {
        let width = layout.width();
        Self {
            layout: *layout,
            bands: BandLevels::new(width),
            bars: vec![Bar::default(); width].into_boxed_slice(),
            gradient: Gradient::from_colors(
                &[
                    Rgb::new(0, 200, 40),
                    Rgb::new(80, 220, 0),
                    Rgb::new(255, 180, 0),
                    Rgb::new(255, 30, 0),
                ],
                256,
            ),
            speed: 1.0,
            brightness: 1.0,
        }
    }
}

impl Effect for EqualizerEffect {
    fn name(&self) -> &'static str {
        "equalizer"
    }

    fn render(&mut self, ctx: &FrameContext, output: &mut [Rgb]) {
        let height = self.layout.height();
        let rows = height as f32;
        let fall = ctx.dt * self.speed;

        let levels = self.bands.update(ctx.magnitude, ctx.dt);
        for (x, (bar, &level)) in self.bars.iter_mut().zip(levels).enumerate() {
            bar.height = (bar.height - fall / FALL_SECONDS).max(level);
            bar.peak_age += ctx.dt;
            if bar.peak_age > PEAK_HOLD_SECONDS {
                bar.peak -= fall / PEAK_FALL_SECONDS;
            }
            if bar.height >= bar.peak {
                bar.peak = bar.height;
                bar.peak_age = 0.0;
            }

            // The peak is the row above the bar, if there is one
            let peak_row = (bar.peak * rows).ceil() as usize;
            for row in 0..height {
                // The topmost LED of the bar is dimmed to show fractions
                let fill = (bar.height * rows - row as f32).clamp(0.0, 1.0);
                let mut color = self
                    .gradient
                    .get(row as f32 / (rows - 1.0).max(1.0))
                    .scale(fill);
                if height > 1 && fill == 0.0 && row + 1 == peak_row {
                    color = PEAK_COLOR;
                }
                if let Some(led) = output.get_mut(self.layout.index(x, height - 1 - row)) {
                    *led = color.scale(self.brightness);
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
        self.bars.fill(Bar::default());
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

    fn render(effect: &mut EqualizerEffect, magnitude: &[f32], frames: usize) -> Vec<Rgb> {
        let mut output = vec![Rgb::black(); effect.layout.led_count()];
        for _ in 0..frames {
            let ctx = FrameContext {
                mel_bands: &[],
                magnitude,
                beat: None,
                dt: 1.0 / 60.0,
            };
            effect.render(&ctx, &mut output);
        }
        output
    }

    /// Lit rows of a column, counted from the bottom
    fn lit_rows(output: &[Rgb], x: usize) -> Vec<usize> {
        (0..8)
            .filter(|&row| {
                let led = output[LAYOUT.index(x, 7 - row)];
                led.r > 0 || led.g > 0 || led.b > 0
            })
            .collect()
    }

    #[test]
    fn low_tone_is_on_the_left_and_high_tone_on_the_right() {
        for (bin, column) in [(1, 0), (170, 31)] {
            let mut effect = EqualizerEffect::new(&LAYOUT);
            let mut magnitude = [0.0; 257];
            magnitude[bin] = 0.02;
            render(&mut effect, &magnitude, 1);
            magnitude[bin] = 0.2;
            let output = render(&mut effect, &magnitude, 1);
            for x in 0..32 {
                let expected = if x == column { 8 } else { 0 };
                assert_eq!(lit_rows(&output, x).len(), expected, "column {}", x);
            }
        }
    }

    #[test]
    fn peak_stays_while_the_bar_falls() {
        let mut effect = EqualizerEffect::new(&LAYOUT);
        render(&mut effect, &[0.02; 257], 1);
        render(&mut effect, &[0.2; 257], 1);

        // After 0.3 s of silence the bar has fallen halfway, the peak not at all
        let output = render(&mut effect, &[0.0; 257], 18);
        assert_eq!(lit_rows(&output, 5), [0, 1, 2, 3, 7]);

        // After 3 s everything is dark
        let output = render(&mut effect, &[0.0; 257], 162);
        assert!(lit_rows(&output, 5).is_empty());
    }

    #[test]
    fn strip_shows_levels_as_brightness() {
        let mut effect = EqualizerEffect::new(&Layout::Strip { count: 10 });
        let mut magnitude = [0.0; 257];
        magnitude[1] = 0.2;
        let output = render(&mut effect, &magnitude, 1);
        assert!(output[0].g > 0);
        assert!(output[1..].iter().all(|led| led.g == 0));
    }
}
