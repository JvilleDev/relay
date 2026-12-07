#!/usr/bin/env bash
# Rebuild and restart the native desktop app when workspace source files change.
set -euo pipefail
cd "$(dirname "$0")"

if ! command -v python3 >/dev/null 2>&1; then
  echo "watch.sh requires Python 3 and the Rust toolchain." >&2
  exit 1
fi

exec python3 - "$@" <<'PY'
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import time

root = Path.cwd()
watched_roots = (root / "apps", root / "crates")
watched_files = (root / "Cargo.toml", root / "Cargo.lock", root / "rust-toolchain.toml")
app = None
stopping = False


def stop_handler(_signal, _frame):
    global stopping
    stopping = True


def snapshot():
    files = list(watched_files)
    for directory in watched_roots:
        if directory.exists():
            files.extend(p for p in directory.rglob("*") if p.is_file() and (p.suffix == ".rs" or p.name == "Cargo.toml"))
    state = []
    for path in sorted(files):
        try:
            stat = path.stat()
            state.append((str(path), stat.st_mtime_ns, stat.st_size))
        except FileNotFoundError:
            pass
    return tuple(state)


def stop_app():
    global app
    if app is not None and app.poll() is None:
        app.terminate()
        try:
            app.wait(timeout=5)
        except subprocess.TimeoutExpired:
            app.kill()
            app.wait()
    app = None


def build():
    print("\n[relay] Building desktop…", flush=True)
    try:
        process = subprocess.Popen(
            ["cargo", "build", "-p", "relay-desktop", "--message-format=json-render-diagnostics"],
            stdout=subprocess.PIPE, text=True, cwd=root,
        )
    except FileNotFoundError:
        print("[relay] cargo was not found; install Rust and ensure cargo is on PATH.", file=sys.stderr, flush=True)
        return None
    executable = None
    assert process.stdout is not None
    for line in process.stdout:
        try:
            message = json.loads(line)
        except json.JSONDecodeError:
            continue
        if message.get("reason") == "compiler-message":
            rendered = message.get("message", {}).get("rendered")
            if rendered:
                print(rendered, file=sys.stderr, end="", flush=True)
        if (message.get("reason") == "compiler-artifact" and
                message.get("target", {}).get("name") == "relay-desktop" and
                "bin" in message.get("target", {}).get("kind", [])):
            executable = message.get("executable")
    result = process.wait()
    if result != 0 or not executable:
        print("[relay] Build failed; watching for changes. The previous app remains open.", file=sys.stderr, flush=True)
        return None
    return executable


for sig in (signal.SIGINT, signal.SIGTERM):
    signal.signal(sig, stop_handler)

print("[relay] Watching apps, crates and Cargo files. Press Ctrl-C to stop.", flush=True)
previous = None
try:
    while not stopping:
        current = snapshot()
        if current != previous:
            previous = current
            executable = build()
            if executable and not stopping:
                stop_app()
                print("[relay] Starting desktop…", flush=True)
                try:
                    app = subprocess.Popen([executable, *sys.argv[1:]], cwd=root)
                except OSError as error:
                    print(f"[relay] Could not start desktop: {error}", file=sys.stderr, flush=True)
        time.sleep(1)
finally:
    stop_app()
    print("\n[relay] Watcher stopped.", flush=True)
PY
