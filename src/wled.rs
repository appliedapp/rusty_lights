// SPDX-License-Identifier: GPL-3.0-only
// Copyright (c) 2026 appliedappliance GmbH
//! WLED device auto-configuration
//!
//! Discovers WLED controllers via mDNS and fetches the LED count from the JSON
//! API. Only fills in values not explicitly set in the local config.
//!
//! The color order of the LEDs is deliberately not used: WLED applies it itself
//! and expects RGB, so reordering here would swap colors.

use crate::config::LedConfig;
use serde::Deserialize;
use std::time::Duration;

const MDNS_SERVICE_TYPE: &str = "_wled._tcp.local.";
const MDNS_BROWSE_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Deserialize)]
struct WledInfo {
    leds: WledInfoLeds,
}

#[derive(Debug, Deserialize)]
struct WledInfoLeds {
    count: usize,
}

/// Discover a WLED device via mDNS and return its IP address.
///
/// Browses for `_wled._tcp.local.` services and returns the first
/// device found within the timeout period.
pub fn discover_wled() -> Option<String> {
    use mdns_sd::{ServiceDaemon, ServiceEvent};

    log::info!("Searching for WLED devices via mDNS ({MDNS_BROWSE_TIMEOUT:?} timeout)...");

    let mdns = match ServiceDaemon::new() {
        Ok(d) => d,
        Err(e) => {
            log::warn!("Could not start mDNS daemon: {e}");
            return None;
        }
    };

    let receiver = match mdns.browse(MDNS_SERVICE_TYPE) {
        Ok(r) => r,
        Err(e) => {
            log::warn!("Could not browse for WLED services: {e}");
            let _ = mdns.shutdown();
            return None;
        }
    };

    let mut seen = std::collections::HashSet::new();
    let mut devices: Vec<(String, String)> = Vec::new();

    loop {
        match receiver.recv_timeout(MDNS_BROWSE_TIMEOUT) {
            Ok(ServiceEvent::ServiceResolved(info)) => {
                if let Some(addr) = info.get_addresses().iter().next() {
                    let ip = addr.to_string();
                    if seen.insert(ip.clone()) {
                        devices.push((info.get_fullname().to_string(), ip));
                    }
                }
            }
            Ok(_) => continue,
            Err(_) => break,
        }
    }

    let _ = mdns.shutdown();

    if devices.is_empty() {
        log::warn!("No WLED devices found on the network");
        return None;
    }

    for (name, ip) in &devices {
        log::info!("Found WLED device \"{name}\" at {ip}");
    }

    if devices.len() > 1 {
        log::info!("Using first device, {} others available", devices.len() - 1);
    }

    Some(devices.into_iter().next().unwrap().1)
}

/// Fetch device info from a WLED controller and merge into `led_config`.
///
/// Only fills in fields that are `None` (not explicitly configured).
/// Returns `true` if any values were auto-detected.
pub fn apply_wled_config(target: &str, led_config: &mut LedConfig) -> bool {
    let mut changed = false;

    if led_config.count.is_none() {
        match fetch_json::<WledInfo>(&format!("http://{target}/json/info")) {
            Ok(info) => {
                log::info!("Auto-detected LED count from WLED: {}", info.leds.count);
                led_config.count = Some(info.leds.count);
                changed = true;
            }
            Err(e) => log::warn!("Could not fetch WLED info from {target}: {e}"),
        }
    }

    changed
}

fn fetch_json<T: serde::de::DeserializeOwned>(url: &str) -> Result<T, Box<dyn std::error::Error>> {
    let result: T = ureq::get(url)
        .header("Accept", "application/json")
        .call()?
        .body_mut()
        .read_json()?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    /// WLED with 42 GRB LEDs that answers one request
    fn fake_wled() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.read(&mut [0u8; 1024]);
            let body = r#"{"leds":{"count":42},"hw":{"led":{"ins":[{"order":0}]}}}"#;
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
        });
        address
    }

    #[test]
    fn detects_the_led_count_but_not_the_color_order() {
        let mut leds = LedConfig::default();
        assert!(apply_wled_config(&fake_wled(), &mut leds));
        assert_eq!(leds.count, Some(42));
        assert_eq!(leds.rgb_order, None);
        assert_eq!(leds.order(), "RGB");
    }
}
