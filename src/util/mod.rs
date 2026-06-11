// SPDX-License-Identifier: GPL-3.0-only
// Copyright (c) 2026 appliedappliance GmbH
//! Utility functions and SIMD helpers

#[cfg(feature = "simd")]
pub mod simd;

use crate::effects::Rgb;

/// LED RGB byte order
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RgbOrder {
    #[default]
    Rgb,
    Grb,
    Bgr,
    Rbg,
    Brg,
    Gbr,
}

impl RgbOrder {
    /// Parse from a string like "GRB" (case-insensitive). Unknown values fall back to RGB.
    pub fn parse(s: &str) -> Self {
        // ASCII-only: avoid heap allocation from to_uppercase()
        let mut buf = [0u8; 3];
        let bytes = s.as_bytes();
        if bytes.len() != 3 {
            return Self::Rgb;
        }
        for (i, b) in bytes.iter().enumerate() {
            buf[i] = b.to_ascii_uppercase();
        }
        match &buf {
            b"RGB" => Self::Rgb,
            b"GRB" => Self::Grb,
            b"BGR" => Self::Bgr,
            b"RBG" => Self::Rbg,
            b"BRG" => Self::Brg,
            b"GBR" => Self::Gbr,
            _ => Self::Rgb,
        }
    }
}

/// Reorder RGB channels in place on a slice of `Rgb` values.
///
/// Avoids the round trip through a flat `[u8]` DMX buffer that the old
/// byte-level `reorder_rgb` required.
#[inline]
pub fn reorder_leds(leds: &mut [Rgb], order: RgbOrder) {
    match order {
        RgbOrder::Rgb => {}
        RgbOrder::Grb => {
            for led in leds {
                std::mem::swap(&mut led.r, &mut led.g);
            }
        }
        RgbOrder::Bgr => {
            for led in leds {
                std::mem::swap(&mut led.r, &mut led.b);
            }
        }
        RgbOrder::Rbg => {
            for led in leds {
                std::mem::swap(&mut led.g, &mut led.b);
            }
        }
        RgbOrder::Brg => {
            // wire bytes [B, R, G] — fields become (r=b, g=r, b=g)
            for led in leds {
                let (r, g, b) = (led.r, led.g, led.b);
                led.r = b;
                led.g = r;
                led.b = g;
            }
        }
        RgbOrder::Gbr => {
            // wire bytes [G, B, R] — fields become (r=g, g=b, b=r)
            for led in leds {
                let (r, g, b) = (led.r, led.g, led.b);
                led.r = g;
                led.g = b;
                led.b = r;
            }
        }
    }
}

/// Pre-computed gamma correction lookup table (gamma = 2.2)
/// Generated at compile time
pub const GAMMA_LUT: [u8; 256] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 1, 1, 1, 2, 2, 2,
    2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 6, 6, 6, 7, 7, 8, 8, 8, 9, 9, 10, 10, 10, 11, 11, 12,
    12, 13, 13, 14, 14, 15, 15, 16, 16, 17, 17, 18, 18, 19, 19, 20, 21, 21, 22, 22, 23, 24, 24, 25,
    26, 26, 27, 28, 28, 29, 30, 30, 31, 32, 32, 33, 34, 35, 35, 36, 37, 38, 38, 39, 40, 41, 41, 42,
    43, 44, 45, 46, 46, 47, 48, 49, 50, 51, 52, 53, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63, 64,
    65, 66, 67, 68, 69, 70, 71, 72, 73, 74, 75, 76, 77, 78, 79, 80, 81, 82, 84, 85, 86, 87, 88, 89,
    90, 92, 93, 94, 95, 96, 98, 99, 100, 101, 103, 104, 105, 106, 108, 109, 110, 111, 113, 114,
    115, 117, 118, 119, 121, 122, 123, 125, 126, 127, 129, 130, 131, 133, 134, 136, 137, 138, 140,
    141, 143, 144, 146, 147, 149, 150, 152, 153, 155, 156, 158, 159, 161, 162, 164, 165, 167, 168,
    170, 171, 173, 175, 176, 178, 179, 181, 183, 184, 186, 188, 189, 191, 193, 194, 196, 198, 199,
    201, 203, 204, 206, 208, 209, 211, 213, 215, 216, 218, 220, 222, 223, 225, 227, 229, 231, 232,
    234, 236, 255,
];

/// Apply gamma correction using lookup table
#[inline]
pub fn gamma_correct(value: u8) -> u8 {
    GAMMA_LUT[value as usize]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_reorder_grb() {
        let mut leds = [Rgb::new(1, 2, 3), Rgb::new(4, 5, 6)];
        reorder_leds(&mut leds, RgbOrder::Grb);
        assert_eq!(leds, [Rgb::new(2, 1, 3), Rgb::new(5, 4, 6)]);
    }

    #[test]
    fn test_reorder_bgr() {
        let mut leds = [Rgb::new(1, 2, 3)];
        reorder_leds(&mut leds, RgbOrder::Bgr);
        assert_eq!(leds, [Rgb::new(3, 2, 1)]);
    }

    #[test]
    fn test_reorder_rbg() {
        let mut leds = [Rgb::new(1, 2, 3)];
        reorder_leds(&mut leds, RgbOrder::Rbg);
        assert_eq!(leds, [Rgb::new(1, 3, 2)]);
    }

    #[test]
    fn test_reorder_brg() {
        let mut leds = [Rgb::new(1, 2, 3)];
        reorder_leds(&mut leds, RgbOrder::Brg);
        assert_eq!(leds, [Rgb::new(3, 1, 2)]);
    }

    #[test]
    fn test_reorder_gbr() {
        let mut leds = [Rgb::new(1, 2, 3)];
        reorder_leds(&mut leds, RgbOrder::Gbr);
        assert_eq!(leds, [Rgb::new(2, 3, 1)]);
    }

    #[test]
    fn test_reorder_rgb_noop() {
        let mut leds = [Rgb::new(1, 2, 3)];
        reorder_leds(&mut leds, RgbOrder::Rgb);
        assert_eq!(leds, [Rgb::new(1, 2, 3)]);
    }

    #[test]
    fn test_rgb_order_parse() {
        assert_eq!(RgbOrder::parse("RGB"), RgbOrder::Rgb);
        assert_eq!(RgbOrder::parse("grb"), RgbOrder::Grb);
        assert_eq!(RgbOrder::parse("BgR"), RgbOrder::Bgr);
        assert_eq!(RgbOrder::parse("xyz"), RgbOrder::Rgb);
        assert_eq!(RgbOrder::parse(""), RgbOrder::Rgb);
        assert_eq!(RgbOrder::parse("RGBW"), RgbOrder::Rgb);
    }

    #[test]
    fn test_gamma_lut() {
        assert_eq!(GAMMA_LUT[0], 0);
        assert_eq!(GAMMA_LUT[255], 255);
        // Mid values should be lower due to gamma
        assert!(GAMMA_LUT[128] < 128);
    }
}
