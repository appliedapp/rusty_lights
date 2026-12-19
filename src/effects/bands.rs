// SPDX-License-Identifier: GPL-3.0-only
// Copyright (c) 2026 appliedappliance GmbH
//! Frequency bands with balanced levels
//!
//! In music, the treble is far weaker than the bass, and most bands are never
//! silent. A display of the plain spectrum therefore shows a permanently lit
//! bass and hardly anything else. The levels computed here are logarithmic and
//! relative to the recent average and peak of the same band, so that every band
//! shows what currently stands out in it.

/// How far below its average a band has to fall to become dark, in dB
const MARGIN_DB: f32 = 3.0;

/// Minimum distance between the levels 0.0 and 1.0 in dB. Keeps steady sounds
/// from flickering.
const MIN_SPAN_DB: f32 = 20.0;

/// Time constant of the average in seconds
const AVERAGE_SECONDS: f32 = 4.0;

/// How fast the recent peak is forgotten, in dB per second
const PEAK_DECAY_DB: f32 = 1.0;

/// Everything that is this much weaker than the loudest band is dark, in dB
const VISIBLE_RANGE_DB: f32 = 50.0;

/// Magnitudes below this are silence. Tuned for the FFT's `1/fft_size` scaling.
const SILENCE_DB: f32 = -60.0;

/// Share of the spectrum that is used. There is hardly any music above 16 kHz.
const USED_SPECTRUM: f32 = 2.0 / 3.0;

/// Recent loudness of a band in dB
#[derive(Clone, Copy)]
struct Band {
    average: f32,
    peak: f32,
}

/// Splits the FFT magnitude spectrum into bands with levels from 0.0 to 1.0
pub(super) struct BandLevels {
    /// First FFT bin of each band, followed by the end of the last band
    edges: Vec<usize>,
    /// Spectrum length `edges` was computed for (0 = not computed yet)
    num_bins: usize,
    /// Recent loudness of each band
    bands: Box<[Band]>,
    /// Whether `bands` has been initialized from a sound
    started: bool,
    /// Levels of the current frame, lowest frequency first
    levels: Box<[f32]>,
}

impl BandLevels {
    pub fn new(num_bands: usize) -> Self {
        let silent = Band {
            average: SILENCE_DB,
            peak: SILENCE_DB,
        };
        Self {
            edges: Vec::with_capacity(num_bands + 1),
            num_bins: 0,
            bands: vec![silent; num_bands].into_boxed_slice(),
            started: false,
            levels: vec![0.0; num_bands].into_boxed_slice(),
        }
    }

    /// Process a spectrum and return the level of each band
    ///
    /// # Arguments
    /// * `magnitude` - FFT magnitude spectrum
    /// * `dt` - Time since the previous frame in seconds
    pub fn update(&mut self, magnitude: &[f32], dt: f32) -> &[f32] {
        if magnitude.len() < 3 {
            self.levels.fill(0.0);
            return &self.levels;
        }
        if self.num_bins != magnitude.len() {
            self.num_bins = magnitude.len();
            compute_edges(&mut self.edges, self.levels.len(), magnitude.len());
        }

        // Peak magnitude of each band in dB, kept in `levels` for now
        let mut loudest = f32::MIN;
        for (level, edges) in self.levels.iter_mut().zip(self.edges.windows(2)) {
            let end = edges[1].max(edges[0] + 1);
            let peak = magnitude[edges[0]..end].iter().copied().fold(0.0, f32::max);
            *level = 20.0 * peak.max(1e-5).log10();
            loudest = loudest.max(*level);
        }

        // Nothing is learned from silence, so that the levels are right from the
        // start when the music continues
        if loudest <= SILENCE_DB {
            self.levels.fill(0.0);
            return &self.levels;
        }

        let dt = dt.min(0.1);
        let weight = 1.0 - (-dt / AVERAGE_SECONDS).exp();
        let mut loudest_peak = SILENCE_DB;
        for (band, &db) in self.bands.iter_mut().zip(self.levels.iter()) {
            if !self.started {
                band.average = db;
            }
            band.average += (db - band.average) * weight;
            band.peak = (band.peak - PEAK_DECAY_DB * dt).max(db);
            loudest_peak = loudest_peak.max(band.peak);
        }
        self.started = true;

        for (level, band) in self.levels.iter_mut().zip(self.bands.iter()) {
            let dark = (band.average - MARGIN_DB).max(loudest_peak - VISIBLE_RANGE_DB);
            let span = (band.peak - dark).max(MIN_SPAN_DB);
            *level = ((*level - dark) / span).clamp(0.0, 1.0);
        }
        &self.levels
    }

    pub fn reset(&mut self) {
        self.started = false;
        for band in &mut self.bands {
            band.peak = SILENCE_DB;
        }
        self.levels.fill(0.0);
    }
}

/// Split the spectrum into bands that get wider towards high frequencies
///
/// The width grows by a constant factor, as on a logarithmic scale, but is at
/// least one FFT bin. Otherwise several low bands would show the same bin.
fn compute_edges(edges: &mut Vec<usize>, num_bands: usize, num_bins: usize) {
    const FIRST_BIN: usize = 1; // Skip DC
    let end = ((num_bins as f32 * USED_SPECTRUM) as usize).max(FIRST_BIN + 1);
    let available = end - FIRST_BIN;
    edges.clear();

    if num_bands >= available {
        edges.extend((0..=num_bands).map(|i| FIRST_BIN + i * available / num_bands));
        return;
    }

    // Find the growth factor with which the last band ends at `end`
    let next = |edge: f32, growth: f32| (edge * growth).max(edge + 1.0);
    let (mut low, mut high) = (1.0f32, end as f32);
    for _ in 0..40 {
        let growth = (low + high) / 2.0;
        let last = (0..num_bands).fold(FIRST_BIN as f32, |edge, _| next(edge, growth));
        if last < end as f32 {
            low = growth;
        } else {
            high = growth;
        }
    }

    let mut edge = FIRST_BIN as f32;
    for _ in 0..num_bands {
        edges.push((edge as usize).min(end - 1));
        edge = next(edge, low);
    }
    edges.push(end);
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f32 = 1.0 / 60.0;

    #[test]
    fn bands_cover_the_spectrum_without_overlap() {
        for num_bands in [1, 4, 8, 16, 32, 64, 128] {
            let mut edges = Vec::new();
            compute_edges(&mut edges, num_bands, 257);
            assert_eq!(edges.len(), num_bands + 1);
            assert_eq!((edges[0], edges[num_bands]), (1, 171));
            assert!(
                edges.windows(2).all(|e| e[0] < e[1]),
                "{} bands: {:?}",
                num_bands,
                edges
            );
        }
    }

    #[test]
    fn more_bands_than_bins() {
        let mut bands = BandLevels::new(300);
        let levels = bands.update(&[0.1; 257], DT);
        assert_eq!(levels.len(), 300);
        assert!(levels.iter().all(|&level| level == levels[0]));
    }

    /// Spectrum with bass and a treble that is 26 dB weaker
    fn bass_and_treble(volume: f32) -> [f32; 257] {
        let mut magnitude = [0.0; 257];
        magnitude[1] = volume;
        magnitude[150] = volume * 0.05;
        magnitude
    }

    #[test]
    fn beats_reach_the_full_level_in_every_band() {
        let mut bands = BandLevels::new(8);
        bands.update(&bass_and_treble(0.02), DT);
        let levels = bands.update(&bass_and_treble(0.2), DT);
        assert_eq!((levels[0], levels[7]), (1.0, 1.0));
        assert!(levels[1..7].iter().all(|&level| level == 0.0));

        // 10 dB weaker is somewhere in the middle
        let levels = bands.update(&bass_and_treble(0.063), DT);
        assert!((0.3..0.8).contains(&levels[0]), "{}", levels[0]);
        assert!((0.3..0.8).contains(&levels[7]), "{}", levels[7]);
    }

    #[test]
    fn steady_sound_is_dim_but_visible() {
        let mut bands = BandLevels::new(8);
        for _ in 0..600 {
            let levels = bands.update(&[0.1; 257], DT);
            assert!(levels.iter().all(|level| (0.1..0.3).contains(level)));
        }
    }

    #[test]
    fn bands_without_content_stay_dark() {
        let mut bands = BandLevels::new(8);
        let mut magnitude = [0.2 * 0.0005; 257]; // -66 dB
        magnitude[1] = 0.2;
        let levels = bands.update(&magnitude, DT);
        assert!(levels[2..].iter().all(|&level| level == 0.0));
    }

    #[test]
    fn silence_is_dark_and_changes_nothing() {
        let mut paused = BandLevels::new(8);
        let mut played = BandLevels::new(8);
        for bands in [&mut paused, &mut played] {
            bands.update(&bass_and_treble(0.02), DT);
            bands.update(&bass_and_treble(0.2), DT);
        }

        for _ in 0..1000 {
            let levels = paused.update(&[0.00001; 257], DT);
            assert!(levels.iter().all(|&level| level == 0.0));
        }
        let next = bass_and_treble(0.063);
        assert_eq!(paused.update(&next, DT), played.update(&next, DT));
    }
}
