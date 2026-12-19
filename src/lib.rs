// SPDX-License-Identifier: GPL-3.0-only
// Copyright (c) 2026 appliedappliance GmbH
//! RustyLights - Resource-efficient audio-to-LED visualization
//!
//! This crate provides real-time audio analysis and LED control via E1.31/sACN and DDP protocols.

pub mod audio;
pub mod config;
pub mod dsp;
pub mod effects;
pub mod engine;
pub mod layout;
pub mod output;
pub mod util;

#[cfg(feature = "wled")]
pub mod wled;

#[cfg(feature = "http")]
pub mod web;

pub use config::Config;
pub use dsp::{DspConfig, DspPipeline};
pub use effects::Rgb;
pub use engine::Engine;
