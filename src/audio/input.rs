// SPDX-License-Identifier: GPL-3.0-only
// Copyright (c) 2026 appliedappliance GmbH
//! Input side of the ring buffer, used by the audio backends

use super::RingBuffer;
use std::sync::Arc;

/// Lowest rate that covers the audible range
const BASE_RATE: u32 = 44_100;

/// Writes mono samples to the ring buffer and publishes their sample rate
///
/// High sample rates are reduced to 44.1 or 48 kHz. Otherwise the FFT would
/// spend its resolution on frequencies nobody can hear.
pub(super) struct AudioInput {
    ring_buffer: Arc<RingBuffer<f32>>,
    /// Number of samples that are averaged into one
    factor: u32,
    sum: f32,
    count: u32,
}

impl AudioInput {
    pub fn new(ring_buffer: Arc<RingBuffer<f32>>, sample_rate: u32) -> Self {
        let mut input = Self {
            ring_buffer,
            factor: 1,
            sum: 0.0,
            count: 0,
        };
        input.set_sample_rate(sample_rate);
        input
    }

    /// Set the actual sample rate of the following samples
    pub fn set_sample_rate(&mut self, sample_rate: u32) {
        self.factor = (sample_rate / BASE_RATE).max(1);
        self.sum = 0.0;
        self.count = 0;
        self.ring_buffer.set_sample_rate(sample_rate / self.factor);
    }

    #[inline]
    pub fn push(&mut self, sample: f32) {
        self.sum += sample;
        self.count += 1;
        if self.count == self.factor {
            self.ring_buffer.push(self.sum / self.factor as f32);
            self.sum = 0.0;
            self.count = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn high_rates_are_reduced() {
        for (rate, expected) in [
            (22_050, 22_050),
            (44_100, 44_100),
            (48_000, 48_000),
            (88_200, 44_100),
            (96_000, 48_000),
            (192_000, 48_000),
        ] {
            let ring_buffer = Arc::new(RingBuffer::new(8192));
            let mut input = AudioInput::new(ring_buffer.clone(), rate);
            for _ in 0..rate / 100 {
                input.push(0.5);
            }
            assert_eq!(ring_buffer.sample_rate(), expected);
            assert_eq!(ring_buffer.len(), expected as usize / 100);
            assert_eq!(ring_buffer.pop(), Some(0.5));
        }
    }
}
