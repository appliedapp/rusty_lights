// SPDX-License-Identifier: GPL-3.0-only
// Copyright (c) 2026 appliedappliance GmbH
//! Output tests that check the packets on the wire
//!
//! Each test receives on its own loopback address, so they can run in parallel.

use rusty_lights::effects::Rgb;
use rusty_lights::output::create_output;
use std::net::UdpSocket;
use std::time::Duration;

const E131_PORT: u16 = 5568;
const E131_HEADER_SIZE: usize = 126;
const ARTNET_PORT: u16 = 6454;
const ARTNET_HEADER_SIZE: usize = 18;

fn receiver(ip: &str, port: u16) -> UdpSocket {
    let socket = UdpSocket::bind((ip, port)).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    socket
}

fn receive(socket: &UdpSocket) -> Vec<u8> {
    let mut buf = [0u8; 2048];
    let len = socket.recv(&mut buf).expect("no packet received");
    buf[..len].to_vec()
}

fn assert_no_more_packets(socket: &UdpSocket) {
    socket.set_nonblocking(true).unwrap();
    assert!(socket.recv(&mut [0u8; 2048]).is_err(), "unexpected packet");
}

/// Frame in which every LED has a different color
fn test_frame(num_leds: usize) -> Vec<Rgb> {
    (0..num_leds)
        .map(|i| Rgb {
            r: (i % 256) as u8,
            g: (i / 256) as u8,
            b: 255,
        })
        .collect()
}

fn to_bytes(leds: &[Rgb]) -> Vec<u8> {
    leds.iter().flat_map(|led| [led.r, led.g, led.b]).collect()
}

#[test]
fn test_e131_splits_across_universes() {
    let socket = receiver("127.0.0.51", E131_PORT);
    let mut output = create_output("e131", "127.0.0.51", 7, 300).unwrap();
    let leds = test_frame(300);

    for frame in 1..=2 {
        output.send(&leds).unwrap();
        let first = receive(&socket);
        let second = receive(&socket);

        assert_eq!(first[113..115], 7u16.to_be_bytes());
        assert_eq!(second[113..115], 8u16.to_be_bytes());

        // Property count includes the start code
        assert_eq!(first[123..125], 511u16.to_be_bytes());
        assert_eq!(second[123..125], 391u16.to_be_bytes());

        // Same source (CID), but each universe counts its own sequence
        assert_eq!(first[22..38], second[22..38]);
        assert_eq!((first[111], second[111]), (frame, frame));

        let data = [&first[E131_HEADER_SIZE..], &second[E131_HEADER_SIZE..]].concat();
        assert_eq!(data, to_bytes(&leds));
    }
    assert_no_more_packets(&socket);
}

#[test]
fn test_artnet_splits_across_universes() {
    let socket = receiver("127.0.0.52", ARTNET_PORT);
    let mut output = create_output("artnet", "127.0.0.52", 7, 300).unwrap();
    let leds = test_frame(300);

    output.send(&leds).unwrap();
    let first = receive(&socket);
    let second = receive(&socket);

    for packet in [&first, &second] {
        assert_eq!(packet[..8], *b"Art-Net\0");
        assert_eq!(packet[8..10], [0x00, 0x50], "OpCode must be OpDmx");
        let data_len = (packet.len() - ARTNET_HEADER_SIZE) as u16;
        assert_eq!(packet[16..18], data_len.to_be_bytes());
    }
    assert_eq!(first[14..16], 7u16.to_le_bytes());
    assert_eq!(second[14..16], 8u16.to_le_bytes());

    let data = [&first[ARTNET_HEADER_SIZE..], &second[ARTNET_HEADER_SIZE..]].concat();
    assert_eq!(data, to_bytes(&leds));
    assert_no_more_packets(&socket);
}

#[test]
fn test_artnet_data_length_is_even() {
    let socket = receiver("127.0.0.53", ARTNET_PORT);
    let mut output = create_output("artnet", "127.0.0.53", 1, 171).unwrap();
    let leds = test_frame(171);

    output.send(&leds).unwrap();
    receive(&socket);
    let second = receive(&socket);

    // One LED is left for the second universe: 3 bytes plus padding
    assert_eq!(second[16..18], 4u16.to_be_bytes());
    assert_eq!(second[ARTNET_HEADER_SIZE..], [170, 0, 255, 0]);
}

#[test]
fn test_single_universe_is_not_split() {
    for (protocol, port) in [("e131", E131_PORT), ("artnet", ARTNET_PORT)] {
        let socket = receiver("127.0.0.54", port);
        let mut output = create_output(protocol, "127.0.0.54", 1, 170).unwrap();

        output.send(&test_frame(170)).unwrap();
        receive(&socket);
        assert_no_more_packets(&socket);
    }
}
