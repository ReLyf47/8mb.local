# 8mb.local — Native Video Compressor (Linux, Windows & Android)

**8mb.local** is a native, GPU-accelerated target-size video compressor built for desktop and mobile — no Docker container, no browser/WebView wrapper, no Redis, and no HTTP upload copies:

- **Linux & Windows (`8mblocal`):** Written in pure Rust (`eframe`/`egui` + `wgpu` + Tokio) driving your local `ffmpeg` and `ffprobe` binaries directly.
- **Android:** Native Kotlin / Jetpack Compose app backed by AndroidX Media3 Transformer and platform `MediaCodec` hardware encoders ([`android/`](android/README.md)).

Drop a clip, pick a target size (e.g., `8 MB`, `19.7 MB`, `50 MB`, `100 MB`) or fixed bitrate, trim visually on a filmstrip timeline, and compress using **NVIDIA NVENC**, **Intel Quick Sync (QSV)**, **AMD AMF (Windows)**, **Windows Media Foundation**, **Linux VAAPI (AMD/Intel)**, or automatic **CPU software fallback (`libx264`, `libx265`, `libsvtav1`)**.

---

## Features

- **Native GPU-accelerated workstation UI**: Crisp 60 fps `wgpu` interface (Vulkan/GL on Linux, DirectX 12/Vulkan on Windows) with left navigation rail, live video preview & scrubbing, filmstrip trim timeline (`Space`, `I`, `O`, `←/→`), bitrate quality budget meter, and docked FFmpeg logs.
- **Zero-copy local I/O**: Reads and writes video files directly on disk (no temp HTTP upload staging).
- **Hardware validation probes**: Real 1-frame FFmpeg initialization probes for NVENC, Intel QSV, AMD AMF, Windows Media Foundation, VAAPI, and CPU encoders, plus optional hardware decoding with automatic software-decode and CPU fallback.
- **Target-size accuracy**: Empirically tuned VBV headroom, progressive audio budget down-stepping, bitrate-driven **Auto-resolution**, and up to 2 automatic size-overage retries.
- **Batch Queue & Adaptive Concurrency**: Compress multiple files concurrently with live VRAM/RAM-aware admission control.
- **Automated Folder Watch**: Background watcher for drop folders with file stability detection, post-encode `ffprobe` verification, and Keep / Move to `processed/` / Delete source policies.
- **Full CLI mode**: Same `8mblocal` binary supports headless automation (`compress`, `probe`, `hw`).

---

## Installation

### Linux (`x86_64` / `arm64`)

1. Download `8mblocal-v<version>-linux-<arch>.tar.gz` from [GitHub Releases](https://github.com/ReLyf47/8mb.local/releases).
2. Ensure `ffmpeg` and `ffprobe` are installed on your system:
   - **Arch Linux:** `sudo pacman -S ffmpeg`
   - **Ubuntu / Debian:** `sudo apt install ffmpeg`
   - **Fedora:** `sudo dnf install ffmpeg-free` (or full `ffmpeg` from RPM Fusion)
3. Extract and install to `~/.local` (desktop entry + icon + binary):

```bash
tar -xzf 8mblocal-v*-linux-*.tar.gz
cd 8mblocal-v*-linux-*
./install.sh
```

To uninstall:

```bash
./install.sh --uninstall
```

### Windows (`x86_64` / `arm64`)

1. Download `8mblocal-v<version>-windows-<arch>.zip` from [GitHub Releases](https://github.com/ReLyf47/8mb.local/releases) and extract it.
2. Ensure `ffmpeg` and `ffprobe` are available on `PATH` (or place `ffmpeg.exe` and `ffprobe.exe` next to `8mblocal.exe`):
   ```powershell
   winget install Gyan.FFmpeg
   ```
3. Launch `8mblocal.exe` for the GUI, or run CLI commands from PowerShell / Windows Terminal (`8mblocal.exe hw`, `8mblocal.exe compress clip.mp4 --size 8`).

---

## Building from Source

### Linux Prerequisites

- **Rust** `1.95+` (edition `2024`)
- **FFmpeg** & **ffprobe** on `$PATH`
- Linux desktop dev headers (Wayland/X11/fontconfig/xkbcommon):

```bash
# Ubuntu / Debian
sudo apt install ffmpeg pkg-config libxkbcommon-dev libwayland-dev \
  libfontconfig1-dev libfreetype6-dev libx11-dev libxcursor-dev libxrandr-dev libxi-dev

# Arch Linux
sudo pacman -S rust ffmpeg pkgconf libxkbcommon wayland fontconfig freetype2 libx11 libxcursor libxrandr libxi
```

#### Compile & Package (Linux)

```bash
cargo test --workspace --locked
cargo build --release --locked --bin 8mblocal
bash scripts/package-linux.sh
```

### Windows Prerequisites & Packaging

- **Rust** `1.95+` (MSVC toolchain + Visual Studio Build Tools C++ workload)
- **FFmpeg** & **ffprobe** on `PATH`

```powershell
cargo test --workspace --locked
cargo build --release --locked --bin 8mblocal
.\scripts\package-windows.ps1
```

---

## CLI Usage

```bash
# Launch native GUI
8mblocal

# Open directly with a video (or multiple videos for Batch mode)
8mblocal clip.mp4
8mblocal clip1.mp4 clip2.mp4

# Compress headlessly to 8 MB using best detected hardware encoder
8mblocal compress clip.mp4 --size 8

# Compress with explicit encoder, auto-resolution, and trim
8mblocal compress clip.mp4 --size 19.7 --codec av1_nvenc --auto-res --start 5 --end 35 -o out.mp4

# Inspect media metadata or hardware encoder probe report
8mblocal probe clip.mp4
8mblocal hw
```

---

## Keyboard Shortcuts (GUI)

| Shortcut | Action |
|----------|--------|
| `Ctrl+1` .. `Ctrl+5` | Switch between Compress, Batch, Queue, History, and Settings |
| `Ctrl+Enter` | Start compression on loaded video |
| `Space` | Play / pause inline video preview |
| `I` / `O` | Set trim start / end at playhead |
| `←` / `→` (`Shift`) | Seek backward / forward 1s (5s with `Shift`) |

---

## Android Companion App

The standalone Kotlin/Jetpack Compose Android app lives under [`android/`](android/README.md).

## Security & License

- All `ffmpeg` and `ffprobe` media invocations enforce `-protocol_whitelist file` and a strict self-contained demuxer `-format_whitelist` allowlist. See [`SECURITY.md`](SECURITY.md) and [`PRIVACY.md`](PRIVACY.md).
- Licensed under the [MIT License](LICENSE).
