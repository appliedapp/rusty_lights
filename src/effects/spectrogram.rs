// SPDX-License-Identifier: GPL-3.0-only
// Copyright (c) 2026 appliedappliance GmbH
//! Scrolling spectrogram effect (2D waterfall).
//!
//! Renders a time-frequency display: the X axis is time (newest column on the
//! right, scrolling left), the Y axis is frequency (low at the bottom, high at
//! the top) on a log scale, and color/intensity encodes spectral energy.
//!
//! Uses the full FFT magnitude spectrum from [`FrameContext`], not the coarse
//! mel bands. On a non-matrix layout (height == 1) it degrades gracefully to a
//! single-row scroll driven by overall spectral energy.

use super::{Effect, EffectError, FrameContext, Gradient, Rgb};
use crate::layout::Layout;

/// Magnitudes below this (after the gain) are treated as silence and kept dark,
/// preventing per-column normalization from amplifying noise during quiet
/// passages. Tuned for the FFT's `1/fft_size` magnitude scaling.
const NOISE_FLOOR: f32 = 0.004;

/// Seconds a column takes to scroll across the full width at speed 1.0.
const SCROLL_SECONDS: f32 = 3.0;

/// Scrolling time-frequency spectrogram.
pub struct SpectrogramEffect {
    layout: Layout,
    width: usize,
    height: usize,
    /// Intensity grid, row-major `[y * width + x]`, y = 0 is the top (high freq).
    /// Values are normalized to roughly 0.0..=1.0.
    grid: Box<[f32]>,
    /// Color map applied to intensity.
    gradient: Gradient,
    /// Intensities of the current frame, one per row.
    column: Box<[f32]>,
    /// Speed multiplier, see [`SCROLL_SECONDS`].
    speed: f32,
    /// Fraction of a column scrolled since the last full step.
    scroll_pos: f32,
    /// Input gain applied before normalization.
    gain: f32,
    /// Brightness multiplier.
    brightness: f32,
}

impl SpectrogramEffect {
    /// Create a new spectrogram sized to the given layout.
    pub fn new(layout: &Layout) -> Self {
        let width = layout.width().max(1);
        let height = layout.height().max(1);
        Self {
            layout: *layout,
            width,
            height,
            grid: vec![0.0; width * height].into_boxed_slice(),
            gradient: Self::default_gradient(),
            column: vec![0.0; height].into_boxed_slice(),
            speed: 1.0,
            scroll_pos: 0.0,
            gain: 4.0,
            brightness: 1.0,
        }
    }

    /// Classic "inferno"-style heatmap: black through blue/purple/red/orange to
    /// near-white at the top of the intensity range.
    fn default_gradient() -> Gradient {
        Gradient::from_colors(
            &[
                Rgb::new(0, 0, 0),
                Rgb::new(20, 0, 60),
                Rgb::new(120, 0, 110),
                Rgb::new(220, 30, 60),
                Rgb::new(255, 120, 0),
                Rgb::new(255, 220, 60),
                Rgb::new(255, 255, 220),
            ],
            256,
        )
    }

    /// Set the color gradient by name (falls back to the default heatmap for
    /// the implicit "spectrogram" name).
    pub fn set_gradient(&mut self, name: &str) {
        self.gradient = match name {
            "spectrogram" | "heat" => Self::default_gradient(),
            other => Gradient::by_name(other),
        };
    }

    /// Compute the newest column of per-row intensities from the FFT magnitude,
    /// log-binning the spectrum into `height` rows (low freq at the bottom) and
    /// self-normalizing so the loudest row in the column reaches full scale.
    fn compute_column(&self, magnitude: &[f32], out: &mut [f32]) {
        let n = magnitude.len();
        if n < 2 {
            out.fill(0.0);
            return;
        }
        let max_bin = (n - 1) as f32;
        let height = self.height;

        // Log-spaced bin edges; bin index for fraction f in [0,1] is max_bin^f.
        let bin_at = |f: f32| -> usize { (max_bin.powf(f).round() as usize).clamp(1, n - 1) };

        let mut col_max = 0.0f32;
        for (y, slot) in out.iter_mut().enumerate().take(height) {
            // y = 0 is the top of the display = highest frequency.
            let row_from_bottom = height - 1 - y;
            let f0 = row_from_bottom as f32 / height as f32;
            let f1 = (row_from_bottom + 1) as f32 / height as f32;
            let lo = bin_at(f0);
            let hi = bin_at(f1).max(lo + 1).min(n);

            // Peak magnitude in this frequency slice.
            let mut peak = 0.0f32;
            for &m in &magnitude[lo..hi] {
                if m > peak {
                    peak = m;
                }
            }
            let v = peak * self.gain;
            *slot = v;
            if v > col_max {
                col_max = v;
            }
        }

        // Self-normalize against the column peak, but keep genuinely quiet
        // columns dark by flooring the divisor.
        let denom = col_max.max(NOISE_FLOOR);
        for v in out.iter_mut() {
            *v = (*v / denom).clamp(0.0, 1.0);
        }
    }
}

impl Effect for SpectrogramEffect {
    fn name(&self) -> &'static str {
        "spectrogram"
    }

    fn render(&mut self, ctx: &FrameContext, output: &mut [Rgb]) {
        if output.is_empty() || self.width == 0 || self.height == 0 {
            return;
        }

        let (width, height) = (self.width, self.height);

        // Build the newest column from the magnitude spectrum.
        let mut column = std::mem::take(&mut self.column);
        self.compute_column(ctx.magnitude, &mut column);

        // Scroll left at a speed that does not depend on the frame rate. Until
        // the next full step the right edge keeps the peak of all frames, so
        // that short beats are not lost.
        self.scroll_pos += width as f32 / SCROLL_SECONDS * self.speed * ctx.dt;
        let steps = (self.scroll_pos as usize).min(width);
        self.scroll_pos = self.scroll_pos.fract();
        for (row, &value) in self.grid.chunks_exact_mut(width).zip(column.iter()) {
            if steps > 0 {
                row.copy_within(steps.., 0);
                row[width - steps..].fill(value);
            } else {
                row[width - 1] = row[width - 1].max(value);
            }
        }
        self.column = column;

        // Render the grid to the LED buffer through the layout mapping.
        for y in 0..height {
            for x in 0..width {
                let intensity = self.grid[y * width + x];
                let color = self
                    .gradient
                    .get(intensity)
                    .scale(intensity.max(0.0) * self.brightness);
                let idx = self.layout.index(x, y);
                if let Some(led) = output.get_mut(idx) {
                    *led = color;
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
            "gain" => {
                self.gain = value.max(0.0);
                Ok(())
            }
            _ => Err(EffectError::InvalidParameter(name.to_string())),
        }
    }

    fn reset(&mut self) {
        self.grid.fill(0.0);
        self.scroll_pos = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx_with_magnitude(magnitude: &[f32]) -> FrameContext<'_> {
        FrameContext {
            mel_bands: &[],
            magnitude,
            beat: None,
            dt: 1.0 / 60.0,
        }
    }

    #[test]
    fn lights_up_on_a_matrix() {
        let layout = Layout::Matrix {
            width: 8,
            height: 8,
            serpentine: true,
        };
        let mut effect = SpectrogramEffect::new(&layout);
        let mut output = vec![Rgb::black(); layout.led_count()];

        // Energy concentrated in low bins -> bottom rows should light up.
        let mut magnitude = vec![0.0f32; 257];
        magnitude[1] = 1.0;
        magnitude[2] = 0.8;

        for _ in 0..8 {
            effect.render(&ctx_with_magnitude(&magnitude), &mut output);
        }

        assert!(output.iter().any(|p| p.r > 0 || p.g > 0 || p.b > 0));
    }

    #[test]
    fn newest_column_is_on_the_right_edge() {
        let layout = Layout::Matrix {
            width: 4,
            height: 4,
            serpentine: false,
        };
        let mut effect = SpectrogramEffect::new(&layout);
        let mut output = vec![Rgb::black(); layout.led_count()];

        let mut magnitude = vec![0.0f32; 257];
        magnitude[1] = 1.0; // low frequency -> bottom row (y = height-1)

        effect.render(&ctx_with_magnitude(&magnitude), &mut output);

        // Bottom-right cell (x = width-1, y = height-1) got the new energy.
        let right = layout.index(layout.width() - 1, layout.height() - 1);
        let left = layout.index(0, layout.height() - 1);
        let sum = |p: Rgb| p.r as u32 + p.g as u32 + p.b as u32;
        assert!(sum(output[right]) > 0);
        assert_eq!(sum(output[left]), 0);
    }

    #[test]
    fn degrades_to_single_row_on_strip() {
        let layout = Layout::Strip { count: 30 };
        let mut effect = SpectrogramEffect::new(&layout);
        assert_eq!(effect.height, 1);
        assert_eq!(effect.width, 30);
        let mut output = vec![Rgb::black(); 30];

        let mut magnitude = vec![0.0f32; 257];
        for (i, m) in magnitude.iter_mut().enumerate() {
            *m = if i > 0 { 0.5 } else { 0.0 };
        }
        for _ in 0..30 {
            effect.render(&ctx_with_magnitude(&magnitude), &mut output);
        }
        assert!(output.iter().any(|p| p.r > 0 || p.g > 0 || p.b > 0));
    }

    #[test]
    fn silence_stays_dark() {
        let layout = Layout::Matrix {
            width: 6,
            height: 6,
            serpentine: true,
        };
        let mut effect = SpectrogramEffect::new(&layout);
        let mut output = vec![Rgb::new(9, 9, 9); layout.led_count()];
        let magnitude = vec![0.0f32; 257];

        for _ in 0..6 {
            effect.render(&ctx_with_magnitude(&magnitude), &mut output);
        }
        assert!(output.iter().all(|p| p.r == 0 && p.g == 0 && p.b == 0));
    }

    #[test]
    fn scroll_speed_does_not_depend_on_frame_rate() {
        let layout = Layout::Matrix {
            width: 32,
            height: 8,
            serpentine: false,
        };
        // Column of the beat after `seconds`, None once it has left the matrix
        let beat_column = |fps: f32, speed: f32, seconds: f32| {
            let mut effect = SpectrogramEffect::new(&layout);
            effect.set_param("speed", speed).unwrap();
            let mut output = vec![Rgb::black(); layout.led_count()];
            let mut magnitude = vec![0.0f32; 257];
            magnitude[1] = 1.0; // beat in the first frame only
            for _ in 0..(fps * seconds) as usize {
                let ctx = FrameContext {
                    dt: 1.0 / fps,
                    ..ctx_with_magnitude(&magnitude)
                };
                effect.render(&ctx, &mut output);
                magnitude[1] = 0.0;
            }
            (0..32).find(|&x| output[layout.index(x, 7)].r > 0)
        };

        for fps in [30.0, 60.0, 120.0] {
            let half = beat_column(fps, 1.0, SCROLL_SECONDS / 2.0).expect("beat is lost");
            assert!((14..=17).contains(&half), "{} fps: column {}", fps, half);
            assert_eq!(beat_column(fps, 1.0, SCROLL_SECONDS * 1.1), None);
            assert_eq!(beat_column(fps, 2.0, SCROLL_SECONDS * 0.55), None);
        }
    }
}
