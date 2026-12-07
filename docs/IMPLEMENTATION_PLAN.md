# Implementation plan

## Current session

1. Establish a Rust workspace with a GPUI Kit desktop shell and shared, UI-independent device models.
2. Enumerate HID interfaces without opening devices; provide diagnostic list, inspect, capabilities and doctor commands.
3. Show discovery results in the desktop, run discovery away from the UI thread, and report errors honestly.
4. Format, lint and test on the available macOS host; record what cannot be verified.

## Next milestones

- Replace one-shot enumeration with efficient OS hotplug notifications, a shared discovery service and explicit refresh/reconnect handling. Avoid conflating HID interfaces with physical peripherals.
- Identify the attached receiver's paired mouse via independently verified protocol references and device tests. Investigate the G733 headset separately; document report formats and permissions before implementing read-only operations.
- Add serialized per-device command ownership, backed by mock transports and protocol encoding/decoding tests, before introducing any operations. Cross-process ownership must be addressed before both applications send commands.
- Add only verified capabilities, followed by deliberate, tested configuration writes. Build persistence with versioned TOML in platform-specific directories.
- Add theme preferences, tray/menu bar and background mode incrementally. Validate packaging, behavior, accessibility and resource use on both Windows and macOS.
