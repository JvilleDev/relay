# Relay

> **Personal project, for my own use.** It is public so my computers can update themselves. It is built and checked only against my hardware, with no support and no guarantees; running it is at your own risk. Not affiliated with or endorsed by Logitech. Product names and images belong to their owners.

## Install and update

Download from the [latest release](https://github.com/JvilleDev/relay/releases/latest):

- **Windows (x64):** run `Relay-Setup-x64.exe`.
- **macOS (Apple Silicon):** unzip `Relay-macos-arm64.zip` and move `Relay.app` to Applications. The app is not notarized: if macOS blocks it, allow it under System Settings → Privacy & Security.

Installed copies check for a new release at startup and every six hours, and show an **Update to vX.Y.Z** button in the sidebar. `relay-desktop --update` does the same without a window.

To publish a version, commit your changes and run `scripts/release.sh X.Y.Z` on the Mac: it builds the macOS app there, waits for GitHub to build the Windows installer and publishes both.

## Usage

Relay is a native Rust (GPUI + gpui-kit) peripheral control application. It discovers supported peripherals, reports status, and applies **verified hardware configuration** to a Logitech **G305** mouse (DPI, polling rate, onboard profiles) and **G733** headset (native sidetone, RGB lighting, battery). No G HUB, no cloud. See [device support matrix](docs/DEVICE_SUPPORT.md).

```sh
# hardware control (see docs/DEVICE_SUPPORT.md for verified vs awaiting-hardware)
cargo run -p relay-cli -- mouse dpi get
cargo run -p relay-cli -- mouse dpi list
cargo run -p relay-cli -- mouse dpi set 800
cargo run -p relay-cli -- mouse polling-rate get
cargo run -p relay-cli -- mouse polling-rate set 1000
cargo run -p relay-cli -- mouse onboard info
cargo run -p relay-cli -- headset lighting on
cargo run -p relay-cli -- headset lighting off
cargo run -p relay-cli -- headset lighting color '#8B5CF6'
cargo run -p relay-cli -- headset lighting zones
cargo run -p relay-cli -- headset sidetone set 30
cargo run -p relay-cli -- headset battery <g733-interface-id>

# read-only discovery / diagnostics
cargo run -p relay-cli -- devices list
cargo run -p relay-cli -- --json devices list
cargo run -p relay-cli -- devices inspect <interface-id>
cargo run -p relay-cli -- devices capabilities <interface-id>
cargo run -p relay-cli -- doctor
cargo run -p relay-cli -- receiver paired <receiver-interface-id>
cargo run -p relay-desktop
```

On macOS and Windows, closing the window leaves Relay running behind its menu bar or notification-area icon; use that menu to reopen or quit it. Windows behavior still needs runtime testing.

While it runs, Relay announces when a device connects or disconnects (on the overlay on Windows) and when a battery reaches 20% and 10% (Windows notifications; on macOS both go through `osascript`, so they appear as Script Editor's). Windows only:

- The tray icon's tooltip and menu list devices and batteries, and offer the system microphone mute, the mouse DPI and pending updates.
- An overlay names the G305 side buttons, DPI changes and buttons assigned to shortcuts. It reads them with Raw Input and ignores every other device. Exclusive fullscreen games cover it.
- The same overlay shows a crossed-out microphone when the G733 is muted and a microphone when it is back. The headset button is only visible in the audio, so Relay keeps the microphone open and Windows shows it as in use. A switched-off headset is just as silent, so Relay asks it first: if it does not answer, it is announced as disconnected.

Each of these can be switched off in Settings.

For desktop development, run `./watch.sh`. It builds and opens Relay, then rebuilds and restarts it after Rust or Cargo files change. The previous window stays open if a rebuild fails. Press Ctrl-C to stop the watcher and close the app. The script requires Python 3 and Cargo.

IDs identify OS interfaces, not physical devices, and may change after reconnect. Several entries may represent one device. The desktop gear overview groups the G733 headset and charger endpoints under one model and shows each other Logitech USB product ID separately. Select a tile to inspect its interfaces, or select Rescan to refresh discovery. The product illustrations are representative, and a tile identifies a model reported by the OS. The G305 reports battery percentage; the G733 reports battery voltage and charge state; Relay displays a voltage-derived estimated percentage. Receiver pairing metadata can be queried on the matching c53f interface. Other interfaces remain unsupported. CLI hardware queries are serialized among Relay processes; third-party tools do not participate in that lock.

See [hardware observations](docs/HARDWARE.md), [architecture](docs/ARCHITECTURE.md) and [implementation plan](docs/IMPLEMENTATION_PLAN.md). The workspace pins Rust nightly 2026-12-05 because GPUI Kit 0.12 requires a `str` API unavailable in the installed Rust 1.99 stable; rustup installs the pinned toolchain automatically. Desktop builds also need the native toolchain described in the upstream GPUI Kit documentation. Windows has not been tested on real hardware.
