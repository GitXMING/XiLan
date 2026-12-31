<div align="center">

<img src="./docs/images/icon.png" width="88" alt="XiLan Logo" />

# XiLan (息澜)

**An ultra-lightweight, zero-bloat liquid-glass Dynamic Island system monitor & memory cleaner for Windows 11 / 10**

[简体中文](./README.md) | English

[![Platform](https://img.shields.io/badge/Windows-11%20%7C%2010%2020H2%2B-0078D6?logo=windows)](https://github.com/GitXMING/XiLan/releases/latest)
[![Rust](https://img.shields.io/badge/Rust-Edition%202024-DEA584?logo=rust)](https://www.rust-lang.org/)
[![Release](https://img.shields.io/badge/Release-v1.0.3-2EA44F)](https://github.com/GitXMING/XiLan/releases/latest)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](./LICENSE)

</div>

XiLan combines real-time hardware and network monitoring with one-click deep physical memory cleanup inside a sleek liquid-glass desktop island. Built purely in Rust with native Win32 / WinRT APIs, it ships as a single portable executable with zero runtime dependencies, free horizontal top docking, and a three-state side dock (vertical summary, expanded detail, and floating bubble).

---

## Screenshots

### Top Compact Capsule (Dark / Light)

| Dark Mode | Light Mode |
| :---: | :---: |
| <img src="./docs/images/dark-compact.png" width="420" alt="Top Compact - Dark" /> | <img src="./docs/images/light-compact.png" width="420" alt="Top Compact - Light" /> |

### Top Expanded Panel (Dark / Light)

| Dark Mode | Light Mode |
| :---: | :---: |
| <img src="./docs/images/dark-expanded.png" width="420" alt="Top Expanded - Dark" /> | <img src="./docs/images/light-expanded.png" width="420" alt="Top Expanded - Light" /> |

### Side Docking Modes (Summary / Detail / Floating Bubble)

| Left Vertical Summary (Dark) | Right Vertical Summary (Light) | Side Expanded Detail (Dark) | Collapsed Bubble (Dark) |
| :---: | :---: | :---: | :---: |
| <img src="./docs/images/dark-side-summary.png" width="110" alt="Left Side Summary - Dark" /> | <img src="./docs/images/light-side-summary.png" width="110" alt="Right Side Summary - Light" /> | <img src="./docs/images/dark-side-detail.png" width="206" alt="Side Expanded Detail - Dark" /> | <img src="./docs/images/dark-bubble.png" width="78" alt="Collapsed Floating Bubble - Dark" /> |

---

## Key Features

### 1. Real-Time Hardware & Network Monitoring (1Hz Low-Overhead Sampling)

| Metric | Compact / Side Summary | Expanded Detail | Collection Method |
| --- | --- | --- | --- |
| **CPU Usage** | `CPU 18%` | Percentage + progress bar | Global utilization via `GetSystemTimes` delta |
| **Memory Usage** | `MEM 68%` | Percentage + progress bar + `Used / Total GB` | `GlobalMemoryStatusEx`, refreshed immediately after cleanup |
| **GPU Usage** | `GPU 34%` | Primary physical GPU + progress bar + dual-GPU breakdown | DXGI physical adapter filtering (excludes virtual/software drivers) + native **PerfLib v2** counters (with PDH fallback), supporting hybrid iGPU + dGPU systems |
| **Network Speed** | `↓2.4M ↑180K` | `↓ X.X MB/s` / `↑ XXX KB/s` | `GetIfTable2` aggregating active physical NICs while filtering loopback, disconnected, and virtual tunnel interfaces, with auto `B/s` / `KB/s` / `MB/s` scaling |

All live figures use tabular/monospace numerals with fixed slot widths to prevent layout jitter as digits change.

### 2. One-Click Deep Memory Cleanup

- **Unified Triggers**: Monochrome vector icon button inside the expanded panel and "Clean Memory" in the system tray context menu.
- **Six Native Cleanup Operations**: Executed asynchronously on a background thread via `ntdll.dll!NtSetSystemInformation`—emptying Working Sets, purging the System File Cache, flushing the Modified Page List, clearing the Standby List and Low-Priority Standby List, and triggering Combine Memory Lists.
- **Non-Blocking Background UX**: Clicking from the panel responds immediately and collapses right back to the compact bar or side summary without locking hover, dragging, or view switching (tray triggers preserve the current view). A subtle clock indicator marks the `MEM` area and floating bubble while running, followed by brief in-place feedback of freed memory (or status) and immediate memory readout refresh upon completion.

### 3. Liquid-Glass Visuals & Dynamic Island / Side-Dock UX

- **Real-Time Liquid Glass**: Combines `Windows.UI.Composition` live backdrop blur (`HostBackdropBrush`) with Direct2D dual-layer inner refraction highlights and soft ambient shadows for crisp translucency and legible metrics.
- **System Theme & Transparency Sync**: Automatically follows Windows light/dark theme (`SystemUsesLightTheme`) and transparency preferences (`EnableTransparency`).
- **Free Horizontal Top Dragging**: Hold any non-button region on the top capsule to drag horizontally anywhere along the screen top and automatically persist its position (`top_x_ratio`).
- **Three-State Side Docking**: Drag within `< 48 DIP` of the left or right screen edge—or click the left/right dock icon buttons—to snap to the edge. Side dock opens as a **vertical summary** (showing CPU, Memory, GPU, and live download/upload speeds), expands into a **full detail panel** on click, and can be **manually collapsed into a floating bubble** via the bottom minus button (click the bubble to restore).
- **Side Dragging and Snap-Back** — Drag any non-button area of the side panel or bubble by `4 DIP` to start moving it. Pull toward the center of the screen to reveal the rounded corners as the panel follows the pointer. Release to snap back, or grab it again mid-animation. Drag along the edge to save a new height. Press `Esc` to cancel.
- **Zero-Distraction Desktop Integration & Active Cache Reclamation**: **100% mouse click-through** outside the capsule bounds, **500ms** fullscreen game/video auto-hide, **on-demand rendering** that halts frame rendering completely when idle, and active Direct2D / DXGI idle graphics cache reclamation after a side snap-back or a top-bar, side-panel, or bubble collapse settles.

### 4. System Integration & Configuration

- **Single-Instance Guard**: Named Mutex prevents duplicate instances.
- **Minimalist Tray Menu**: Right-click the tray icon to dock Top / Left / Right, trigger memory cleanup, toggle fullscreen auto-hide, toggle silent admin autostart on boot, or exit.
- **UAC-Free Autostart**: Registers a `XiLanMonitor` Task Scheduler logon task running with highest privileges (and battery-friendly settings), starting silently without UAC prompts at sign-in.
- **Flexible Config & Portable Mode**: Persists dock state, display, position ratios, and preferences to `%APPDATA%\XiLan\config.toml` by default; automatically switches to **portable mode** whenever a `config.toml` file exists next to `xilan.exe`.

---

## Non-Goals

To stay focused, clean, and ultra-lightweight, XiLan intentionally does **not** include:

- Media playback controls, lyrics, or audio visualizers.
- Notification forwarding, clipboard history, file shelves, sticky notes, weather, Pomodoro timers, or AI quota trackers.
- Plugin marketplaces, third-party skin stores, or taskbar injection hacks.
- Scheduled or threshold-based automatic memory cleaning (cleanup is strictly manual).
- Hardware temperature or fan speed sensors (no kernel drivers such as WinRing0).
- Bloated multi-page settings dialogs.

---

## Measured Performance

File size is for the `v1.0.3` Windows x64 release. Memory and CPU figures come from an isolated Release build on Windows 11 at 150% scaling with 32 logical processors.

| Metric | Measured Result |
| --- | --- |
| **Binary Size** | Single portable `.exe` at **~663.5 KiB** (679,424 bytes), zero external DLL or runtime dependencies; embeds a 10-size (16–256px) icon, Windows **Segment Heap**, `PerMonitorV2` DPI awareness, and `requireAdministrator` manifest |
| **Resident Memory** | Median private working set at idle was **7.48 MiB** after launching the side panel, **8.55 MiB** after 8 drags and 4 expand/collapse cycles, and **7.64 MiB** in bubble mode |
| **Idle CPU Usage** | **< 0.05%** (stops frame loop at rest; 1Hz metric sampling only) |
| **Platform & Display** | Windows 11 / Windows 10 20H2+, full multi-monitor and high-DPI (100%–200%) support |

---

## Quick Start

### Download & Run

1. Download the standalone `xilan.exe` or `XiLan-v1.0.3-win64.zip` from [GitHub Releases](https://github.com/GitXMING/XiLan/releases/latest).
2. Run `xilan.exe` and accept the Windows UAC administrator prompt on first launch (required for native system memory cleanup).
3. To enable **portable mode**, create an empty `config.toml` file in the same folder as `xilan.exe`.
4. To start silently on boot without UAC prompts, right-click the system tray icon and enable **Silent Autostart (Admin)**.

---

## Build from Source

### 1. Toolchain Setup (PowerShell)

`Rustup` + `LLVM-MinGW (UCRT)` is recommended for a lightweight setup; `MSVC` is also fully supported:

```powershell
winget install -e --id MartinStorsjo.LLVM-MinGW.UCRT --accept-source-agreements --accept-package-agreements
winget install -e --id Rustlang.Rustup --accept-source-agreements --accept-package-agreements
# After reopening the terminal or refreshing PATH:
rustup default stable-x86_64-pc-windows-gnullvm
```

> If Visual Studio Build Tools are already installed, you can build directly with the `x86_64-pc-windows-msvc` target as well.

### 2. Compile & Test

```powershell
cargo build --release
cargo test --release --lib
```

The standalone executable will be generated at `target/release/xilan.exe`.

---

## Project Structure

```text
XiLan/
├── Cargo.toml
├── Cargo.lock
├── build.rs                      # Embeds app.manifest and multi-resolution icon resources
├── LICENSE
├── README.md                     # Simplified Chinese README
├── README_EN.md                  # English README
├── assets/
│   ├── app.ico                   # 10-size (16–256px) app & tray icon
│   ├── app.manifest              # PerMonitorV2 + SegmentHeap + requireAdministrator
│   └── app.rc                    # Win32 resource script
├── docs/
│   └── images/                   # Real-device screenshots and logo for README
└── src/
    ├── main.rs                   # Windows GUI entry point and startup error handling
    ├── lib.rs                    # Single-instance guard, WinRT init, and app loop
    ├── config.rs                 # TOML config persistence (%APPDATA% / portable mode)
    ├── state.rs                  # Dynamic Island and three-state side dock state machine
    ├── cleaner/
    │   └── mod.rs                # NtSetSystemInformation six-stage native memory cleaner
    ├── monitor/
    │   ├── mod.rs                # 1Hz background sampler thread and snapshots
    │   ├── cpu.rs                # GetSystemTimes global CPU utilization
    │   ├── memory.rs             # GlobalMemoryStatusEx physical memory stats
    │   ├── network.rs            # GetIfTable2 active physical NIC speed aggregation
    │   ├── gpu.rs                # DXGI physical GPU filtering and PDH fallback
    │   └── gpu/
    │       └── perflib.rs        # Native PerfLib v2 GPU Engine performance counters
    ├── render/
    │   ├── mod.rs                # On-demand rendering scheduler and idle frame halt
    │   ├── composition.rs        # Windows.UI.Composition live blur and clipping
    │   ├── d2d.rs                # D3D11 / Direct2D 1.1 / DirectWrite rendering engine
    │   ├── spring.rs             # Second-order damped spring physics interpolator
    │   └── theme.rs              # Windows theme & transparency reader and glass palette
    └── platform/
        ├── mod.rs
        ├── window.rs             # Borderless topmost transparent window, DPI, drag & click-through
        ├── fullscreen.rs         # 500ms foreground fullscreen detection and auto-hide
        ├── tray.rs               # Shell_NotifyIconW system tray icon and context menu
        └── autostart.rs          # Task Scheduler 2.0 silent admin logon autostart
```

---

## License

Licensed under the [MIT License](./LICENSE). See [LICENSE](./LICENSE) for details.
