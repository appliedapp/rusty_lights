// SPDX-License-Identifier: GPL-3.0-only
// Copyright (c) 2026 appliedappliance GmbH
//! Binary frame protocol for WebSocket communication

use crate::engine::FrameData;

/// Serialize frame data into compact binary format.
///
/// Format:
/// - byte 0: flags (bit 0 = beat active)
/// - byte 1: mel band count (N)
/// - bytes 2..2+N: mel bands quantized to 0-255
/// - for every output: LED count (u16, big endian), RGB data (3 bytes per LED)
pub fn encode_frame(frame: &FrameData, buf: &mut Vec<u8>) {
    let mel_bands = &frame.mel_bands;
    let mel_count = mel_bands.len().min(255);
    let leds: usize = frame.outputs.iter().map(|o| 2 + o.len() * 3).sum();
    let total = 2 + mel_count + leds;

    buf.clear();
    buf.reserve(total);

    // Flags
    let flags: u8 = if frame.beat.is_some() { 1 } else { 0 };
    buf.push(flags);

    // Mel band count
    buf.push(mel_count as u8);

    // Mel bands (f32 0.0-1.0 → u8 0-255)
    for &v in &mel_bands[..mel_count] {
        buf.push((v.clamp(0.0, 1.0) * 255.0) as u8);
    }

    // RGB data of every output
    for leds in &frame.outputs {
        let count = leds.len().min(u16::MAX as usize);
        buf.extend_from_slice(&(count as u16).to_be_bytes());
        for led in &leds[..count] {
            buf.extend_from_slice(&led.as_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effects::Rgb;

    #[test]
    fn encodes_all_outputs() {
        let frame = FrameData {
            outputs: vec![vec![Rgb::new(1, 2, 3)], vec![Rgb::new(4, 5, 6); 2]],
            mel_bands: vec![0.0, 1.0],
            beat: Some(0.5),
        };
        let mut buf = Vec::new();
        encode_frame(&frame, &mut buf);
        assert_eq!(buf, [1, 2, 0, 255, 0, 1, 1, 2, 3, 0, 2, 4, 5, 6, 4, 5, 6]);
    }
}
