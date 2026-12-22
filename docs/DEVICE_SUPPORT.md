# Relay device support matrix

Targets: **Logitech G733 LIGHTSPEED Wireless Gaming Headset** (`046d:0b1f`, vendor interface `ff43/0x0202`, HID++ 4.2, device index `0xff`) and **Logitech G305 LIGHTSPEED Wireless Gaming Mouse** (`046d:4074` direct, or paired slot 1 on a Logitech receiver `046d:c53f` `ff00/0x0001`, HID++ 4.2, device index `1`; slot count/pairing read via HID++1.0 `0x83 0xb5 0x40`).

Transport: native HID (`hidapi`), no G HUB, no cloud. HID++ 2.0 short `0x10`/long `0x11`; request id `(feature_index<<8)|function`, address byte `function<<4|software_id`; **feature indexes resolved dynamically** via root `0x0000` fn `0x00` (short→long fallback); HID++ error frames `0xff`/`0x8f` + error codes `0x01..0x09`; per-device + cross-process serialization; timeouts; readback verification; matching. Some G305 `0x8060`/`0x8100` ops and all G733 `0x8070`/`0x8300` sets require **bare address (no software id)** on this firmware. G733 accepts **long reports only**. Protocol research (no code copied): Solaar (GPL-2.0-or-later), libratbag (MIT), HeadsetControl (GPL-3.0), logiops (GPL-3.0), OpenRGB (GPL-2.0-or-later); Relay is MIT OR Apache-2.0 and re-implements only documented byte layouts.

## Classification legend
- **VERIFIED** = verified on physical hardware this session.
- **AWAITING-HW** = implemented to documented protocol + mock-transport tests; physical verification pending/failed on available unit.
- **PROTOCOL** = supported by documented protocol; not implemented in Relay.
- **OS** = requires operating-system integration.
- **RESEARCH** = requires further research.
- **UNSUPPORTED** = device/firmware does not expose it.

## G733 — Lighting (0x8070 COLOR LED EFFECTS, idx 4 V3)
| Feature | Status | Notes |
|---|---|---|
| Feature discovery | VERIFIED | root getFeature returns idx 4. |
| Enable/disable RGB | VERIFIED-READBACK | `fn0x30` effect 0 / other; long reports only. |
| Custom RGB color | VERIFIED-READBACK | fixed `[zone,1,r,g,b]`; there is no brightness byte, so Relay dims the color. |
| Brightness | VERIFIED-READBACK | Breathing byte `[8]`, cycle byte `[9]`. On the tested G733, animated brightness is quantized down to multiples of 10; sending zero reads back as 100. Relay offers 10–100 in 10% steps and uses Off to turn the lights off. |
| Effects: Off/Fixed/Breathing/Cycle | VERIFIED-READBACK | effect indexes 0-3 (ids `0x00/0x01/0x0A/0x03`); breathing period `[5..7]`, cycle period `[7..9]`. |
| Lighting zones | VERIFIED | `fn0x00/0x10/0x20`: 2 zones (locations `0x0002`, `0x0001`), 4 effects each. Which physical strip each is: not checked by eye. |
| Zone sync | VERIFIED-READBACK | apply to every zone. |
| Readback current lighting | VERIFIED | getZoneCurrentEffect `fn0xE0`. |
| Visual confirmation | AWAITING-HW | every check above is the headset's own report; nobody watched the LEDs. |
| Screen sampler | OS | G HUB host-side effect; needs screen capture. Not implemented. |
| Per-key RGB / virtual effects | UNSUPPORTED | G733 is zone lighting, not per-key. |

## G733 — Microphone (0x8300 SIDETONE idx7, ADC 0x1F20 idx8)
| Feature | Status | Notes |
|---|---|---|
| Sidetone native | VERIFIED | `0x8300` idx 7: `fn0` read and `fn1` set, level 0-100, **long reports only** (short reads time out); set 40, read back, restored. NOT software loopback. Audible only while the host has the microphone stream open. |
| Mic hardware gain | UNSUPPORTED | no mic-gain feature discovered; distinct from OS input volume. |
| Mic mute button status | VERIFIED (via audio) | button sends no HID report and leaves CoreAudio mute unchanged; while muted the input stream is exact digital zeros. Read-only. |
| Real-time mic input level | OS | CoreAudio peak meter in the Microphone tab. |
| Microphone test (record, play back) | OS | CoreAudio on macOS; WASAPI on Windows. Up to 5 s kept in memory. Windows runtime and device behavior require testing. |
| Battery | VERIFIED | `0x1F20`/legacy `0x08` `fn0` `[0x11 ff 08 0a]`, voltage BE mV + state byte; **4153 mV charging** read; estimated %; preserved. |
| Blue VO!CE / advanced mic processing | RESEARCH | future; not prioritized. |

## G733 — Audio
| Feature | Status | Notes |
|---|---|---|
| Input volume and mute | OS | CoreAudio on macOS and Windows audio endpoint volume on the G733 microphone; not HID++. Windows behavior requires testing. |
| Hardware EQ (0x8310 EQUALIZER V0) | VERIFIED-READ | idx 6: 10 bands 32 Hz-16 kHz, ±12 dB, gains read; `fn3` set returns `0x02` for prefixes 0-3; **not implemented**; no fake EQ shown. |
| EQ presets Flat/FPS/Music/Bass/Voice/Custom | RESEARCH | only if hardware EQ verified. |
| Virtual surround | RESEARCH | future. |
| Sleep/wake state | RESEARCH | not reliably detectable; not claimed. |

## G733 — Power
| Feature | Status | Notes |
|---|---|---|
| Battery % | VERIFIED | voltage-derived estimate; `~`; charging state. |
| Charging | VERIFIED | state byte `3`=charging; unknown otherwise. |
| Auto shutdown timeout | VERIFIED | `0x1F20` v4: `fn0x10` read, `fn0x20` set, minutes (0 = never, per Solaar); read 30 matching G HUB, set 45/15, restored. Actual power-off not timed. |
| Firmware version | VERIFIED | `0x0003 fn0x10`: `U2 00.09`. |
| Time remaining | ESTIMATE | battery % of Logitech's rated 20 h (lighting) / 29 h (off). |
| Low battery notifications | OS | app-level on battery %; OS notification = OS. |

## G733 — Compared with G HUB (macOS, 2026-12-05)
G HUB options Relay does not offer:
| G HUB option | Why not |
|---|---|
| Headphone volume | the headset wheel and macOS already set it. |
| Blue VO!CE filters and presets | G HUB processes the audio itself; would need a virtual audio device. |
| Screen sampler lighting | needs screen capture and a process that keeps writing. |
| G button assignments | needs a background process, and diverting the button would change how muting behaves. |
| Startup lighting effect, battery voice prompts and language | protocol not identified. |
| Low battery lighting mode | needs Relay running in the background. |
| Per-app profiles | not wanted; Relay has no profiles of its own. |

G HUB showed no equalizer for this headset. When it starts, G HUB writes its own profile to the headset (it set sidetone to 0 here).

## G305 — Sensitivity (0x2201 ADJUSTABLE DPI idx?, v1; 0x8060 REPORT RATE v0)
| Feature | Status | Notes |
|---|---|---|
| Read current DPI | VERIFIED | `fn0x20`, current+default; **2900 / default 800** read. |
| Set DPI | VERIFIED | `fn0x30`, validated vs `fn0x10` list, **readback verified**, restored; physical sensitivity changes. |
| Discover DPI range/increments | VERIFIED | `fn0x00` sensors + `fn0x10` list; **1 sensor; 237 values; 200..=12000; step 50**; range markers `>=0xE000`. |
| Multiple DPI stages | VERIFIED-READ / AWAITING-HW | stages in onboard profile `0x8100` (**5/stage, G900 fmt**); read; editing unverified. |
| DPI kept in the profile | AWAITING-HW | In onboard mode the chosen DPI is written to the default stage (or the stage already holding it becomes the default), so it survives sleep and power cycles. |
| Active DPI stage | VERIFIED-READ / AWAITING-HW | `0x8100 fn0xB0` read=1; `fn0xC0` set + readback implemented; physical set unverified. |
| Default DPI stage | AWAITING-HW | onboard `default_dpi_index`. |
| Add/remove/edit stages | AWAITING-HW | onboard profile write + CRC-CCITT implemented; **not physically verified**; hardware-limited. |
| Polling rate read | VERIFIED | `0x8060 fn0x10`, ms→Hz; **1000 Hz**. |
| Polling rate list | VERIFIED | `fn0x00` bitmask; **[1000,500,250,125]**. |
| Polling rate set | AWAITING-HW | In onboard mode the rate is written to the profile (byte 0) and the profile reloaded, so button assignments keep working. In host mode `fn0x20` ms, validated, readback (verified). |
| Performance mode | RESEARCH | `0x8090 MODE STATUS v1` present; semantics unknown; nothing applied. |
| OS cursor acceleration | n/a | untouched; hardware DPI only. |

## G305 — Onboard memory (0x8100 ONBOARD PROFILES v0)
| Feature | Status | Notes |
|---|---|---|
| Read descriptor | VERIFIED | `fn0x00`; **mem_model=1, profile_format=3 (G900), 1 profile, 6 sectors, sector_size=255, 6 buttons, onboard mode=1**. |
| Onboard vs host mode | VERIFIED-READ / AWAITING-HW | `fn0x20` read=1; `fn0x10` set implemented; **switching tested; restored**. |
| Raw profile sector read | AWAITING-HW | `fn0x50`, 16B chunks, final re-read `sector_size-16`, sector `0x0100` ROM fallback on `0x02`; raw dump OK. |
| Profile name / DPI table parse | AWAITING-HW | layout fmt-dependent; "Wireless Gaming Mouse" seen; field parsing lenient. |
| CRC-16 verify | AWAITING-HW | CRC-16/CCITT-FALSE; not yet verified against a live sector. |
| Profile write + save onboard | AWAITING-HW | Button shortcut writes preserve existing bytes, require a valid directory and profile, and verify readback. Hardware behavior has not yet been tested. |
| Restore defaults | AWAITING-HW | onboard ROM restore not physically verified. |
| Active profile `fn0x30/0x40` | PROTOCOL | `0x8100`; single profile here. |

## G305 — Buttons (P1)
| Feature | Status | Notes |
|---|---|---|
| Six buttons listed | VERIFIED | profile order assumed left, right, middle, back (rear side), forward (front side), DPI; button_count=6 verified, order not verified on hardware. |
| Keyboard shortcuts | AWAITING-HW | Onboard profile keyboard bindings, with modifiers, for existing valid writable profiles; requires onboard mode and hardware validation. |
| Multimedia/DPI-switch/disable | RESEARCH | protocol-level via onboard; not implemented. |
| Host software remapping | OS | separate platform API; not mixed with hardware. |

## G305 — Power / Battery
| Feature | Status | Notes |
|---|---|---|
| Battery % | VERIFIED | `0x1000 BATTERY STATUS` v0; ~90% read; **replaceable AA; no charging**; charging labels removed. |
| Sleep/wake | RESEARCH | `0x1D4B WIRELESS DEVICE STATUS`; not claimed. |
| Auto shutdown | UNSUPPORTED | not on G305. |

## Application-level (not hardware)
Hardware-state model `relay-core::{HardwareState,WriteOnlyState}`: Unknown/Unsupported/Requested/Pending/Applied/Verified/Failed; write-only = last-applied ≠ verified.

## Blockers on available hardware
- G733 lighting writes read back correctly; the LEDs themselves have not been checked by eye.
- G733 EQ `0x8310` writes and mic gain: not working; not presented as working.
- G305 onboard profile CRC + profile-format field offsets + physical stage/onboard write: raw read works; write not verified.
- G305 performance mode `0x8090`: presence verified; semantics unknown.
- Windows not tested. macOS (ARM64) tested. No fabricated values in production.

## Technical references
- HID++ 1.0/2.0 framing, errors, `0x0000`/`0x0001`: Solaar `logitech_receiver/base.py`, `hidpp20.py`, `hidpp20_constants.py`, `hidpp10*.py`.
- DPI `0x2201`: libratbag `hidpp20.c`, logiops `AdjustableDPI`, Solaar `settings_templates`.
- Report rate `0x8060`: libratbag `hidpp20.c`, Solaar.
- Onboard `0x8100` + CRC + G305 quirk: libratbag `hidpp20.c/.h`.
- G733 `0x0b1f` + `0x8070`/`0x8300`/`0x1F20`: HeadsetControl `logitech_g633_g933_935`, `hidpp_protocol`, Solaar G733 dumps, OpenRGB `LogitechControllerDetect`/`LogitechLightspeed`.
- Existing Relay battery (preserved): HeadsetControl G633 calibration; Solaar. See docs/HARDWARE.md.
