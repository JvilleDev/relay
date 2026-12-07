# Hardware observations and protocol references

On 2026-12-05, with the user's headset and mouse receivers connected and G HUB closed, Relay read:

- Logitech G733 headset, USB ID `046d:0b1f`, usage page `ff43`, usage `0202`: 4153 mV, charging. This is a voltage reading; the desktop estimates percentage from it.
- Logitech LIGHTSPEED receiver, USB ID `046d:c53f`, usage page `ff00`, usage `0001`: paired slot 1 name `G305`. Pairing metadata alone does not establish that the mouse is online.

These observations apply to this machine and unit, not all variants. HID interface IDs are ephemeral; obtain current IDs from `relay devices list`.

## Provenance

The headset report format, interface, request and voltage/state fields were independently implemented from the public [HeadsetControl G633-family device description](https://github.com/Sapd/HeadsetControl/blob/master/lib/devices/logitech_g633_g933_935.hpp) and its [HID++ protocol implementation](https://github.com/Sapd/HeadsetControl/blob/master/lib/devices/protocols/hidpp_protocol.hpp). That project is GPL-3.0; no source code or calibration curve was copied. This unit returned a long report. The desktop estimates percentage by linearly interpolating HeadsetControl’s conservative G633-family calibration points (which it also applies to G733). Voltage varies with charging, load, battery age and unit, so the estimate can differ materially from actual charge and is labeled accordingly. Known charging states are reported; unknown states remain unknown. Repeated readings and independent comparison against another meter have not been performed.

The receiver name register and response layout were independently implemented from [Solaar's receiver implementation](https://github.com/pwr-Solaar/Solaar/blob/master/lib/logitech_receiver/receiver.py), [register definitions](https://github.com/pwr-Solaar/Solaar/blob/master/lib/logitech_receiver/hidpp10_constants.py) and [HID++ 1.0 framing](https://github.com/pwr-Solaar/Solaar/blob/master/lib/logitech_receiver/hidpp10.py). Solaar is GPL-2.0; no source code was copied. This reads pairing metadata, not mouse telemetry.

These discovery/battery commands use HID output reports to request information but do not modify settings. Relay processes serialize queries through a shared advisory lock; unrelated applications do not honor this lock. Discovery and desktop startup do not send hardware commands; explicit CLI/GUI actions do.

## Hardware writes (Stage 2-4)
Relay now sends verified configuration writes, serialized per device + cross-process, matched responses, timeouts, readback verification where supported. See [device support matrix](DEVICE_SUPPORT.md). Verified on physical hardware this session: **G305 DPI read+write+restore**, **DPI list (200..=12000 step50)**, **polling read+write+restore [1000,500,250,125]**, **onboard `0x8100` read**. G733 feature discovery + battery preserved; G733 `0x8070` lighting + `0x8300` sidetone implemented to documented protocol but **this unit returned HID++ `0x05` on set; physical effect unconfirmed**. Nothing is written unless the operation is explicitly requested; no firmware updates.

## G305 live status

Relay now asks the paired receiver's slot 1 for a HID++ 2.0 ping, discovers the battery-status feature (`0x1000`) through the device's root feature, and reads the discovered feature index. On this Mac the G305 replied with protocol 4.2 and a 90% battery reading on 2026-12-05. The implementation validates response identifiers and ping marker. An unanswered ping is shown as unknown because a sleeping device, contention or transport failure can also cause a timeout. A zero battery level is treated as unknown, following Solaar's interpretation.

Protocol references: [Solaar ping](https://github.com/pwr-Solaar/Solaar/blob/master/lib/logitech_receiver/base.py), [feature lookup and battery decoding](https://github.com/pwr-Solaar/Solaar/blob/master/lib/logitech_receiver/hidpp20.py), and [feature identifiers](https://github.com/pwr-Solaar/Solaar/blob/master/lib/logitech_receiver/hidpp20_constants.py). No configuration changes are sent. The implementation is limited to the detected `c53f` receiver and a paired device identifying itself as G305; other hardware is not inferred to be compatible.

G733 percentage is derived from the [HeadsetControl calibration values](https://github.com/Sapd/HeadsetControl/blob/master/lib/devices/protocols/logitech_calibrations.hpp), not read as a percentage from the device. Relay uses linear interpolation, not the reference implementation’s spline. Values above 4100 mV are clamped to 100%; charging voltage can overestimate charge.
