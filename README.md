# RustyLights

[![CI](https://github.com/appliedapp/rusty_lights/actions/workflows/ci.yml/badge.svg)](https://github.com/appliedapp/rusty_lights/actions/workflows/ci.yml)
[![License: GPL v3](https://img.shields.io/badge/License-GPLv3-blue.svg)](https://www.gnu.org/licenses/gpl-3.0)

Resource-efficient audio-reactive LED visualizer written in Rust. Captures audio, processes it through a DSP pipeline, and outputs to LED strips via E1.31/sACN, DDP, or Art-Net.

Designed to run on a Raspberry Pi with sub-5% CPU usage.

## Features

- **Audio backends**: PipeWire, ALSA, FIFO (for MPD-based players)
- **DSP pipeline**: FFT, Mel filterbank, attack/release smoothing, AGC, beat detection
- **10 effects**: energy, spectrum, scroll, reactive, pulse, vumeter, chromafreq, spectrogram, equalizer, fire
- **LED layouts**: linear strip, 2D matrix (serpentine or progressive wiring), and ring
- **7 gradients**: rainbow, fire, ocean, forest, sunset, party, lava
- **Output protocols**: E1.31/sACN, DDP (WLED), Art-Net
- **Multi-universe**: auto-splits large LED arrays across universes
- **Multi-device**: drives several LED controllers at once, each with its own layout and effect
- **Web UI** (optional): live preview of all devices, with effect and brightness for each of them

## Quick Start

### Build

```bash
# Desktop (PipeWire, default)
cargo build --release

# For systems with ALSA only (e.g. moOde, Raspberry Pi), including the web UI
cargo build --release --no-default-features --features alsa,http

# FIFO-only (no audio library dependencies)
cargo build --release --no-default-features
```

### Run

```bash
# Start visualizer (auto-detects /etc/rusty_lights.conf or ./rusty_lights.toml)
rusty_lights run

# Use a specific config file
rusty_lights -c /path/to/config.toml run

# List audio devices
rusty_lights devices

# List available effects
rusty_lights effects

# Send test pattern to LEDs
rusty_lights test

# Verbose logging
rusty_lights run -vv
```

### Configuration

Without `-c`, the config file is resolved in order:

1. `/etc/rusty_lights.conf`
2. `./rusty_lights.toml`

If neither exists, built-in defaults are used.

```bash
# System-wide (recommended for Pi deployments)
sudo cp rusty_lights.example.toml /etc/rusty_lights.conf

# Or local
cp rusty_lights.example.toml rusty_lights.toml
```

```toml
[audio]
backend = "fifo"                # auto (default) | pipewire | alsa | fifo
fifo_path = "/tmp/mpd.fifo"    # for FIFO backend
sample_rate = 48000

[dsp]
smoothing = 0.6                 # 0.0-1.0 (release time, higher = slower fade)
beat_sensitivity = 1.5          # 1.0-3.0 (higher = fewer beats detected)

[effect]
name = "chromafreq"             # energy | spectrum | scroll | reactive | pulse | vumeter | chromafreq | spectrogram | equalizer | fire

[effect.params]
brightness = 1.0

[output]
protocol = "ddp"                # e131 | ddp | artnet
target = "192.168.1.100"        # IP of LED controller, "auto" for WLED mDNS discovery
fps = 60
idle_timeout = 1                # Minutes of silence before releasing the channel (0 = disabled)
silence_threshold = 0.001       # RMS level below which audio counts as silence (~-60 dBFS)

[output.leds]
count = 240                     # Optional with WLED — auto-detected from /json/info if omitted
# rgb_order = "GRB"             # Only for controllers that pass the data unchanged to the LEDs.
#                               # WLED and most others expect RGB (default) and reorder it themselves
layout = "strip"                # strip (default) | matrix | ring
# For layout = "matrix" the LED count is derived from width * height (count is ignored):
# layout = "matrix"
# width = 16                    # columns
# height = 16                   # rows
# serpentine = true             # odd rows wired right-to-left (default); false = progressive
#                               # WLED with its own 2D setup maps the wiring itself: use false
# For a ring, set layout = "ring" so ring-aware effects can use its continuous topology.

[http]
enabled = false                 # Web UI with live visualization and effect controls
port = 8080
```

### Several LED devices

Add one `[[outputs]]` block per device to show different effects at the same time. The audio is analyzed only once.

```toml
[output]
protocol = "ddp"
fps = 60

[[outputs]]                     # LED strip
target = "192.168.1.100"
effect = "chromafreq"
leds = { count = 240 }

[[outputs]]                     # 32x8 matrix
target = "192.168.1.101"
effect = "spectrogram"
params = { brightness = 0.8 }
leds = { layout = "matrix", width = 32, height = 8, serpentine = false }
```

- With `[[outputs]]`, the sections `[output]` and `[effect]` only provide defaults for `protocol`, `universe`, `effect`, `params` and `rgb_order`. The `target` in `[output]` is not used.
- `fps`, `idle_timeout` and `silence_threshold` apply to all devices and come from `[output]`.
- `target = "auto"` only works in `[output]`.
- With E1.31 multicast, give each device its own `universe` range.
- The web UI shows all devices, with effect and brightness for each of them.

### Web UI

The release binaries include a web UI, which is disabled by default. Enable it in the configuration and open `http://<address>:8080` in a browser:

```toml
[http]
enabled = true
port = 8080
```

- Changes made in the web UI apply until the next restart and are not written to the configuration.
- There is no login. Anyone who can reach the port can change the effects, so only enable it in a trusted network.
- When building from source, the web UI requires `--features http`.

## Cross-Compilation for Raspberry Pi

Cross-compilation uses [cross](https://github.com/cross-rs/cross) which handles all toolchains and libraries via containers. Works with Docker or Podman.

### Setup (once)

```bash
cargo install cross

# If using Podman instead of Docker:
export CROSS_CONTAINER_ENGINE=podman
```

### Raspberry Pi 4 / Pi 3B+ (64-bit, aarch64)

```bash
cross build --release --target aarch64-unknown-linux-gnu --no-default-features --features alsa,http
scp target/aarch64-unknown-linux-gnu/release/rusty_lights pi@<pi-ip>:~/
```

### Raspberry Pi 3 / Pi 2 / Pi Zero 2 W (32-bit, armv7)

```bash
cross build --release --target armv7-unknown-linux-gnueabihf --no-default-features --features alsa,http
scp target/armv7-unknown-linux-gnueabihf/release/rusty_lights pi@<pi-ip>:~/
```

### Raspberry Pi Zero / Zero W (armv6)

```bash
cross build --release --target arm-unknown-linux-gnueabihf --no-default-features --features alsa,http
scp target/arm-unknown-linux-gnueabihf/release/rusty_lights pi@<pi-ip>:~/
```

### Size-optimized build (for constrained devices)

Add `--profile release-small` to any of the above commands for a smaller binary (uses `opt-level = "s"` and fat LTO).

## Installation

### Quick install (Debian/Raspberry Pi OS)

```bash
curl -sSL https://raw.githubusercontent.com/appliedapp/rusty_lights/main/install.sh | sudo sh
```

This downloads the latest `.deb` package for your architecture, installs the binary, config, and systemd service. Then:

```bash
sudo nano /etc/rusty_lights.conf          # adjust to your setup
sudo systemctl enable --now rusty_lights
```

Pre-built `.deb` packages for amd64, arm64, and armhf are available on the [Releases](https://github.com/appliedapp/rusty_lights/releases) page. They support the ALSA and FIFO backends; for PipeWire, build from source.

For Fedora, RHEL 9 and compatible distributions, the page has `.rpm` packages for x86_64 and aarch64. Download the one for your system and install it with `sudo dnf install ./rusty_lights-*.rpm`.

### Manual install

Install the binary and config on your Pi, then create a service unit:

```bash
sudo cp rusty_lights /usr/local/bin/
sudo cp rusty_lights.example.toml /etc/rusty_lights.conf
# Edit /etc/rusty_lights.conf to match your setup
```

Create `/etc/systemd/system/rusty_lights.service`:

```ini
[Unit]
Description=RustyLights audio-reactive LED visualizer
After=network.target sound.target

[Service]
ExecStart=/usr/local/bin/rusty_lights run
Restart=on-failure
RestartSec=3

[Install]
WantedBy=multi-user.target
```

Enable and start:

```bash
sudo systemctl daemon-reload
sudo systemctl enable rusty_lights
sudo systemctl start rusty_lights

# Check status / logs
sudo systemctl status rusty_lights
journalctl -u rusty_lights -f
```

## MPD-Based Player Integration

The FIFO backend works with any audio player built on [MPD](https://www.musicpd.org/), including:

- [moOde Audio](https://moodeaudio.org/)
- [Volumio](https://volumio.com/)
- [RuneAudio](https://www.runeaudio.com/)
- [myMPD](https://jcorporation.github.io/myMPD/)
- Plain MPD installations

### Option A: MPD FIFO (MPD playback only)

Add to `/etc/mpd.conf`:

```
audio_output {
    type "fifo"
    name "Visualizer"
    path "/tmp/mpd.fifo"
    format "48000:16:2"
}
```

Restart MPD: `sudo systemctl restart mpd`

Config:
```toml
[audio]
backend = "fifo"
fifo_path = "/tmp/mpd.fifo"
sample_rate = 48000
```

### Option B: ALSA Loopback (all sources, moOde example)

This captures audio from all sources (MPD, Spotify, AirPlay, etc.) by routing through an ALSA loopback device. Shown here for moOde, but the principle applies to any ALSA-based setup.

1. Load the loopback module permanently:
   ```bash
   echo "snd-aloop" | sudo tee -a /etc/modules
   sudo modprobe snd-aloop
   ```

2. Enable **ALSA Loopback** in the moOde Web-UI under **System Config**.

3. Config:
   ```toml
   [audio]
   backend = "alsa"
   device = "hw:Loopback,1"
   sample_rate = 48000
   ```

Note: The ALSA backend requires the binary to be built with `--features alsa`.

## Architecture

### Thread model (3 threads)

1. **Main** — CLI (clap), config loading, signal handling
2. **Audio** — PipeWire/ALSA/FIFO callback writes to lock-free SPSC ring buffer
3. **Processing** — Reads ring buffer → DSP pipeline → effect render → protocol output

### Data flow per frame

```
Audio callback → RingBuffer(SPSC, 8192 samples)
    → FftProcessor(512-pt, Hanning window)
    → MelBank(24 bands, 20-18kHz)
    → Smoother(EMA) + BeatDetector(spectral flux)
    → Effect.render(mel_bands, beat) → RGB buffer
    → util::reorder_rgb() + gamma correction
    → E131/DDP/ArtNet sender (UDP)
```

### Design constraints

- Zero allocations per frame after initialization — reuse buffers
- Target: <5% CPU on RPi 4, <150µs per frame
- No async runtime — simple threading is sufficient
- Lock-free audio path — no mutexes between audio and processing threads

## Effects

| Effect | Description |
|--------|-------------|
| `energy` | Maps bass/mid/high energy to RGB across all LEDs |
| `spectrum` | Frequency bands mapped to LED positions, gradient-colored |
| `scroll` | Scrolling color history |
| `reactive` | Beat-triggered flash and decay |
| `pulse` | Beat-synchronized pulsing |
| `vumeter` | Classic VU meter display |
| `chromafreq` | Spectrum across LEDs, energy mapped to hue, attack controls brightness |
| `spectrogram` | Scrolling time-frequency waterfall using the full FFT; 2D on a `matrix` layout, degrades to a single-row scroll on a strip. Takes 3 s to scroll across at `speed = 1.0` |
| `equalizer` | One bar per column with falling peaks, for a `matrix` layout; shows the levels as brightness on a strip. `speed` controls how fast bars and peaks fall |
| `fire` | Flames for a `matrix` layout: bass fans the whole fire, other frequencies the part above them (low on the left); embers on a strip. `speed` controls how fast the flames rise |

## DSP Tuning

| Parameter | Effect | Range |
|-----------|--------|-------|
| `smoothing` | LED fade-out speed (release time) | 0.0 (instant) - 1.0 (very slow) |
| `beat_sensitivity` | Beat detection threshold | 1.0 (very sensitive) - 3.0 (only strong beats) |
| `brightness` | Overall LED brightness | 0.0 - 1.0 |
| `idle_timeout` | Close output after N minutes of silence | 0 (disabled) - any value in minutes |

## Roadmap

- **LED layouts** — ~~Support for matrix and ring arrangements with coordinate mapping (serpentine wiring)~~ via `layout = "matrix" | "ring"`. Remaining: custom/polar coordinate mappings.
- **Ring topology** — ~~Explicit `layout = "ring"` config~~. Remaining: ring-aware effects that exploit the continuous topology (radial beats, mirrored from a "top" position).
- **WLED auto-discovery** — ~~Find WLED controller via mDNS~~, ~~auto-configure LED count~~ from the WLED JSON API. ~~Zero-config setup with `target = "auto"`~~. Remaining: layout (strip/matrix) detection, multi-device discovery.
- **Spectrogram effect** — ~~Scrolling frequency-time display using full FFT resolution~~ (`spectrogram`)
- **Multi-band onset effect** — Independent beat detection per frequency region (kick, snare, hi-hat) using per-band spectral flux. Qualitative leap beyond single global beat triggers.
- **Performance optimizations** — ~~Bulk-copy ring buffer~~, ~~eliminate per-frame allocations in DDP sender~~, ~~remove redundant RGB↔DMX conversion in processing loop~~. Remaining: the web UI frame path still clones the LED and mel buffers per transmitted frame (`http` feature only, every second frame).
- **2D matrix effects** — Compute-intensive effects for LED matrices that go far beyond microcontroller capabilities (the `Layout` foundation and per-frame FFT access via `FrameContext` are now in place):
  - ~~*Equalizer* — Bars with falling peaks~~ (`equalizer`)
  - ~~*Fire* — Flames fanned by the music~~ (`fire`)
  - *Fluid Simulation* — 2D Navier-Stokes fluid dynamics, beats inject colored vortices, frequency bands control color and viscosity
  - *Shockwave Ripples* — Beat-triggered concentric waves with interference patterns, frequency maps to color
  - *Particle Fireworks* — Beat-spawned particles with gravity, bass creates explosions, hi-hat creates sparks
  - *Radial Spectrum* — Circular frequency display from center outward, beats pulse from the core
  - *Audio Terrain* — Perspective-rendered 3D heightmap of the frequency spectrum, slowly rotating
  - *Plasma Morph* — Classic plasma with all parameters modulated by audio analysis
  - *Matrix Rain* — Beat-triggered drops, tempo controls speed, frequency controls color
  - *Game of Life + Audio* — Cellular automata seeded by beats, frequency alters evolution rules
- **Windows and macOS** — Capture the system audio directly, without a virtual audio driver, using one [cpal](https://github.com/RustAudio/cpal) backend for both: WASAPI loopback on Windows, Core Audio on macOS 14.6 or later. The code already compiles for macOS; on Windows, only the FIFO backend has to be left out. macOS also needs an app bundle, so that it can ask for permission to record system audio.
- **Scenes/presets** — Save and recall effect + parameter combinations
- **Multi-device output** — ~~Drive multiple LED controllers simultaneously, each with its own layout and effect~~ via `[[outputs]]`. Remaining: **chain** (devices form one continuous strip), **segments** (manual LED-range-to-device mapping), and using all devices found by `target = "auto"`.

## License

This project is licensed under the [GNU General Public License v3.0](LICENSE).
