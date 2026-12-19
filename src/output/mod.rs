// SPDX-License-Identifier: GPL-3.0-only
// Copyright (c) 2026 appliedappliance GmbH
//! LED output protocols (E1.31, DDP, Art-Net)
//!
//! Provides multiple protocols for sending LED data:
//! - **E1.31/sACN**: Industry standard, multicast support
//! - **DDP**: Simple protocol, good for WLED
//! - **Art-Net**: DMX over IP standard

mod artnet;
mod ddp;
mod e131;
mod ratelimit;

pub use artnet::ArtNetSender;
pub use ddp::DdpSender;
pub use e131::E131Sender;
pub use ratelimit::RateLimiter;

use crate::effects::Rgb;
use std::net::SocketAddr;
use thiserror::Error;

#[derive(Error, Debug)]
pub enum OutputError {
    #[error("IO error: {0}")]
    IoError(#[from] std::io::Error),
    #[error("Invalid address: {0}")]
    InvalidAddress(String),
    #[error("Send failed: {0}")]
    SendFailed(String),
    #[error("Unknown protocol: {0}")]
    UnknownProtocol(String),
    #[error("LEDs need universes up to {0}, but the protocol only allows {1}")]
    UniverseOutOfRange(usize, u16),
}

/// Common trait for LED output protocols
pub trait LedOutput: Send {
    /// Send LED data
    fn send(&mut self, leds: &[Rgb]) -> Result<(), OutputError>;

    /// Get target address
    fn target(&self) -> SocketAddr;
}

/// RGB LEDs per DMX universe (510 of 512 channels)
const LEDS_PER_UNIVERSE: usize = 170;

/// Highest valid E1.31 universe
const E131_MAX_UNIVERSE: u16 = 63999;

/// Highest valid Art-Net universe (15-bit port address)
const ARTNET_MAX_UNIVERSE: u16 = 32767;

/// Multi-universe output handler
///
/// Splits LED data across consecutive universes, 170 LEDs each.
pub struct MultiUniverseOutput {
    /// One sender per universe, never empty
    senders: Vec<Box<dyn LedOutput>>,
    base_universe: u16,
}

impl MultiUniverseOutput {
    /// Create a multi-universe E1.31 output
    ///
    /// # Arguments
    /// * `target` - Target address (multicast or unicast)
    /// * `base_universe` - Starting universe number
    /// * `num_leds` - Total number of LEDs
    pub fn e131(target: &str, base_universe: u16, num_leds: usize) -> Result<Self, OutputError> {
        Self::new(base_universe, num_leds, E131_MAX_UNIVERSE, |universe| {
            Ok(Box::new(E131Sender::new(target, universe)?))
        })
    }

    /// Create a multi-universe Art-Net output
    ///
    /// # Arguments
    /// * `target` - Target IP address
    /// * `base_universe` - Starting universe number
    /// * `num_leds` - Total number of LEDs
    pub fn artnet(target: &str, base_universe: u16, num_leds: usize) -> Result<Self, OutputError> {
        Self::new(base_universe, num_leds, ARTNET_MAX_UNIVERSE, |universe| {
            Ok(Box::new(ArtNetSender::new(target, universe)?))
        })
    }

    fn new(
        base_universe: u16,
        num_leds: usize,
        max_universe: u16,
        create_sender: impl Fn(u16) -> Result<Box<dyn LedOutput>, OutputError>,
    ) -> Result<Self, OutputError> {
        let num_universes = num_leds.div_ceil(LEDS_PER_UNIVERSE).max(1);
        let last_universe = base_universe as usize + num_universes - 1;
        if last_universe > max_universe as usize {
            return Err(OutputError::UniverseOutOfRange(last_universe, max_universe));
        }

        let senders = (base_universe..=last_universe as u16)
            .map(create_sender)
            .collect::<Result<Vec<_>, _>>()?;

        if num_universes > 1 {
            log::info!(
                "{} LEDs are split across universes {}-{}",
                num_leds,
                base_universe,
                last_universe
            );
        }

        Ok(Self {
            senders,
            base_universe,
        })
    }

    /// Get the base universe
    pub fn base_universe(&self) -> u16 {
        self.base_universe
    }

    /// Get the number of universes
    pub fn num_universes(&self) -> usize {
        self.senders.len()
    }
}

impl LedOutput for MultiUniverseOutput {
    fn send(&mut self, leds: &[Rgb]) -> Result<(), OutputError> {
        for (sender, chunk) in self.senders.iter_mut().zip(leds.chunks(LEDS_PER_UNIVERSE)) {
            sender.send(chunk)?;
        }
        Ok(())
    }

    /// Get target address of the first universe
    fn target(&self) -> SocketAddr {
        self.senders[0].target()
    }
}

/// Create an output sender by protocol name
///
/// # Arguments
/// * `protocol` - Protocol name: "e131", "ddp", or "artnet"
/// * `target` - Target address (IP or "multicast" for E1.31)
/// * `universe` - Starting universe number (for E1.31 and Art-Net)
/// * `num_leds` - Total number of LEDs, determines how many universes are used
pub fn create_output(
    protocol: &str,
    target: &str,
    universe: u16,
    num_leds: usize,
) -> Result<Box<dyn LedOutput>, OutputError> {
    match protocol.to_lowercase().as_str() {
        "e131" | "sacn" => {
            let output = MultiUniverseOutput::e131(target, universe, num_leds)?;
            Ok(Box::new(output))
        }
        "ddp" => {
            let sender = DdpSender::new(target)?;
            Ok(Box::new(sender))
        }
        "artnet" | "art-net" => {
            let output = MultiUniverseOutput::artnet(target, universe, num_leds)?;
            Ok(Box::new(output))
        }
        _ => Err(OutputError::UnknownProtocol(protocol.to_string())),
    }
}

/// List available output protocols
pub fn available_protocols() -> &'static [&'static str] {
    &["e131", "ddp", "artnet"]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_available_protocols() {
        let protocols = available_protocols();
        assert!(protocols.contains(&"e131"));
        assert!(protocols.contains(&"ddp"));
        assert!(protocols.contains(&"artnet"));
    }

    #[test]
    fn test_create_output_e131() {
        // Use unicast to avoid multicast setup issues in tests
        let output = create_output("e131", "127.0.0.1", 1, 60);
        assert!(output.is_ok());
    }

    #[test]
    fn test_create_output_ddp() {
        let output = create_output("ddp", "127.0.0.1", 1, 60);
        assert!(output.is_ok());
    }

    #[test]
    fn test_create_output_artnet() {
        let output = create_output("artnet", "127.0.0.1", 1, 60);
        assert!(output.is_ok());
    }

    #[test]
    fn test_create_output_unknown() {
        let output = create_output("unknown", "127.0.0.1", 1, 60);
        assert!(output.is_err());
    }

    #[test]
    fn test_multi_universe() {
        // 200 LEDs should require 2 universes (170 LEDs per universe)
        let output = MultiUniverseOutput::e131("127.0.0.1", 1, 200).unwrap();
        assert_eq!(output.num_universes(), 2);
        assert_eq!(output.base_universe(), 1);

        for (num_leds, expected) in [(1, 1), (170, 1), (171, 2), (340, 2), (341, 3)] {
            let e131 = MultiUniverseOutput::e131("127.0.0.1", 1, num_leds).unwrap();
            assert_eq!(e131.num_universes(), expected, "{} LEDs", num_leds);
            let artnet = MultiUniverseOutput::artnet("127.0.0.1", 1, num_leds).unwrap();
            assert_eq!(artnet.num_universes(), expected, "{} LEDs", num_leds);
        }
    }

    #[test]
    fn test_multi_universe_multicast() {
        // Every universe has its own multicast group
        let output = MultiUniverseOutput::e131("239.255.0.1", 1, 300).unwrap();
        let targets: Vec<String> = output
            .senders
            .iter()
            .map(|sender| sender.target().to_string())
            .collect();
        assert_eq!(targets, ["239.255.0.1:5568", "239.255.0.2:5568"]);
    }

    #[test]
    fn test_universe_out_of_range() {
        assert!(MultiUniverseOutput::e131("127.0.0.1", 63999, 170).is_ok());
        assert!(MultiUniverseOutput::e131("127.0.0.1", 63999, 171).is_err());
        assert!(MultiUniverseOutput::artnet("127.0.0.1", 32767, 170).is_ok());
        assert!(MultiUniverseOutput::artnet("127.0.0.1", 32767, 171).is_err());
        assert!(MultiUniverseOutput::e131("127.0.0.1", u16::MAX, 171).is_err());
    }

    #[test]
    fn test_rate_limiter() {
        let limiter = RateLimiter::new(60);
        assert_eq!(limiter.fps(), 60);
        assert_eq!(limiter.frame_count(), 0);
    }
}
