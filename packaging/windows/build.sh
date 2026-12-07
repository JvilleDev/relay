#!/usr/bin/env bash
# Cross-compile Relay for Windows x64 and package the installer into dist/.
# Needs cargo-xwin, makensis and the x86_64-pc-windows-msvc rustup target.
set -euo pipefail
cd "$(dirname "$0")/../.."

target=x86_64-pc-windows-msvc
# gpui-pre-windows is patched to compile shaders at runtime (no fxc.exe on macOS).
patch='patch.crates-io.gpui-pre-windows.path="packaging/windows/gpui-pre-windows"'
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)

# The patch rewrites Cargo.lock; put the original back on exit.
lock=$(mktemp)
cp Cargo.lock "$lock"
trap 'cp "$lock" Cargo.lock; rm -f "$lock"' EXIT

# Static CRT: the target PC needs no Visual C++ redistributable.
export RUSTFLAGS="-C target-feature=+crt-static"

cargo xwin build --release --target "$target" --config "$patch" -p relay-cli -p relay-desktop

mkdir -p dist
bin="$PWD/target/$target/release"
# makensis on macOS crashes (std::bad_alloc) without a UTF-8 locale.
LC_ALL=en_US.UTF-8 makensis -V2 -DVERSION="$version" \
  -DGUI_EXE="$bin/relay-desktop.exe" -DCLI_EXE="$bin/relay.exe" \
  -DOUTFILE="$PWD/dist/Relay-Setup-x64.exe" packaging/windows/installer.nsi
