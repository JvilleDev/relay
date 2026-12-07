//! Microphone volume, mute and live-signal monitoring for a named audio device
//! (macOS CoreAudio). None of this is a HID++ feature of the headset.

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Level {
    /// 0..=1.
    pub volume: f32,
    /// `None` when the device has no mute switch.
    pub muted: Option<bool>,
}

/// What the microphone is delivering right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signal {
    Starting,
    /// Samples carry sound or at least noise.
    Live,
    /// Every sample is exactly zero, which is what the G733 sends while muted
    /// with its button. macOS also does this to apps without microphone access,
    /// so `heard_before` tells a mute apart from never having had a signal.
    Silent {
        heard_before: bool,
    },
}

/// How long the stream must be all zeros before it counts as silent.
const SILENCE_MS: u64 = 600;

fn classify(now_ms: u64, callbacks: u64, last_sound_ms: Option<u64>) -> Signal {
    match last_sound_ms {
        Some(at) if now_ms.saturating_sub(at) < SILENCE_MS => Signal::Live,
        Some(_) => Signal::Silent { heard_before: true },
        None if callbacks == 0 || now_ms < 2 * SILENCE_MS => Signal::Starting,
        None => Signal::Silent {
            heard_before: false,
        },
    }
}

/// Longest microphone test recording.
pub const MAX_RECORDING_SECONDS: f32 = 5.;

/// A microphone test recording: first input channel, held in memory only.
pub struct Recording {
    samples: Vec<f32>,
    rate: f64,
}

impl Recording {
    /// All zeros, as from a muted headset, or nothing at all.
    pub fn is_silent(&self) -> bool {
        self.samples.iter().all(|s| *s == 0.)
    }

    pub fn seconds(&self) -> f32 {
        (self.samples.len() as f64 / self.rate) as f32
    }
}

/// Linear resampling, for when microphone and headphones run at different rates.
fn resample(samples: &[f32], from: f64, to: f64) -> Vec<f32> {
    if samples.is_empty() || from == to {
        return samples.to_vec();
    }
    let len = (samples.len() as f64 * to / from) as usize;
    (0..len)
        .map(|i| {
            let at = i as f64 * from / to;
            let index = (at as usize).min(samples.len() - 1);
            let next = samples[(index + 1).min(samples.len() - 1)];
            samples[index] + (next - samples[index]) * (at - index as f64) as f32
        })
        .collect()
}

#[cfg(target_os = "macos")]
mod imp {
    use super::{Level, MAX_RECORDING_SECONDS, Recording, Signal, classify, resample};
    use std::{
        ffi::c_void,
        mem::size_of,
        ptr,
        sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering},
        time::Instant,
    };

    #[repr(C)]
    struct Address {
        selector: u32,
        scope: u32,
        element: u32,
    }

    #[link(name = "CoreAudio", kind = "framework")]
    unsafe extern "C" {
        fn AudioObjectHasProperty(id: u32, address: *const Address) -> u8;
        fn AudioObjectGetPropertyDataSize(
            id: u32,
            address: *const Address,
            qualifier_size: u32,
            qualifier: *const c_void,
            size: *mut u32,
        ) -> i32;
        fn AudioObjectGetPropertyData(
            id: u32,
            address: *const Address,
            qualifier_size: u32,
            qualifier: *const c_void,
            size: *mut u32,
            data: *mut c_void,
        ) -> i32;
        fn AudioObjectSetPropertyData(
            id: u32,
            address: *const Address,
            qualifier_size: u32,
            qualifier: *const c_void,
            size: u32,
            data: *const c_void,
        ) -> i32;
    }

    const SYSTEM_OBJECT: u32 = 1;
    const fn code(c: &[u8; 4]) -> u32 {
        u32::from_be_bytes(*c)
    }

    fn address(selector: &[u8; 4], scope: &[u8; 4], element: u32) -> Address {
        Address {
            selector: code(selector),
            scope: code(scope),
            element,
        }
    }

    const INPUT: &[u8; 4] = b"inpt";

    fn size_of_property(id: u32, a: &Address) -> u32 {
        let mut size = 0;
        // SAFETY: valid address and out-pointer; no qualifier.
        let status = unsafe { AudioObjectGetPropertyDataSize(id, a, 0, ptr::null(), &mut size) };
        if status == 0 { size } else { 0 }
    }

    fn read<T: Copy + Default>(id: u32, a: &Address, out: &mut [T]) -> Result<(), String> {
        let mut size = std::mem::size_of_val(out) as u32;
        // SAFETY: `out` is writable for `size` bytes and T is plain data.
        let status = unsafe {
            AudioObjectGetPropertyData(id, a, 0, ptr::null(), &mut size, out.as_mut_ptr().cast())
        };
        if status == 0 {
            Ok(())
        } else {
            Err(format!("CoreAudio read failed ({status})"))
        }
    }

    fn write<T: Copy>(id: u32, a: &Address, value: T) -> Result<(), String> {
        // SAFETY: `value` is plain data of exactly the size passed.
        let status = unsafe {
            AudioObjectSetPropertyData(
                id,
                a,
                0,
                ptr::null(),
                size_of::<T>() as u32,
                (&raw const value).cast(),
            )
        };
        if status == 0 {
            Ok(())
        } else {
            Err(format!("CoreAudio write failed ({status})"))
        }
    }

    fn has(id: u32, a: &Address) -> bool {
        // SAFETY: valid address pointer.
        unsafe { AudioObjectHasProperty(id, a) != 0 }
    }

    fn find(name: &str) -> Result<u32, String> {
        find_in(name, INPUT).ok_or_else(|| format!("macOS lists no {name} microphone"))
    }

    fn find_in(name: &str, scope: &[u8; 4]) -> Option<u32> {
        let list = address(b"dev#", b"glob", 0);
        let mut ids = vec![0u32; size_of_property(SYSTEM_OBJECT, &list) as usize / 4];
        read(SYSTEM_OBJECT, &list, &mut ids).ok()?;
        ids.into_iter().find(|&id| {
            // The headset appears twice: one device per direction.
            if size_of_property(id, &address(b"stm#", scope, 0)) == 0 {
                return false;
            }
            // Read as words so the buffer has a `Default`.
            let mut words = [0u32; 32];
            if read(id, &address(b"name", b"glob", 0), &mut words).is_err() {
                return false;
            }
            let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_ne_bytes()).collect();
            String::from_utf8_lossy(&bytes).contains(name)
        })
    }

    fn sample_rate(id: u32) -> Result<f64, String> {
        let mut rate = [0f64];
        read(id, &address(b"nsrt", b"glob", 0), &mut rate)?;
        if rate[0] > 0. {
            Ok(rate[0])
        } else {
            Err("the audio device reports no sample rate".into())
        }
    }

    /// Elements carrying a volume control: the main one, else each channel.
    fn volume_elements(id: u32) -> Vec<u32> {
        let present = |e: &u32| has(id, &address(b"volm", INPUT, *e));
        if present(&0) {
            vec![0]
        } else {
            [1, 2].into_iter().filter(present).collect()
        }
    }

    pub fn level(name: &str) -> Result<Level, String> {
        let id = find(name)?;
        let element = *volume_elements(id)
            .first()
            .ok_or("this microphone has no volume control")?;
        let mut volume = [0f32];
        read(id, &address(b"volm", INPUT, element), &mut volume)?;
        let mute = address(b"mute", INPUT, 0);
        let muted = if has(id, &mute) {
            let mut value = [0u32];
            read(id, &mute, &mut value)?;
            Some(value[0] != 0)
        } else {
            None
        };
        Ok(Level {
            volume: volume[0],
            muted,
        })
    }

    pub fn set_volume(name: &str, volume: f32) -> Result<Level, String> {
        let id = find(name)?;
        for element in volume_elements(id) {
            write(id, &address(b"volm", INPUT, element), volume.clamp(0., 1.))?;
        }
        level(name)
    }

    pub fn set_muted(name: &str, muted: bool) -> Result<Level, String> {
        let id = find(name)?;
        write(id, &address(b"mute", INPUT, 0), u32::from(muted))?;
        level(name)
    }

    #[repr(C)]
    struct Buffer {
        channels: u32,
        byte_size: u32,
        data: *const f32,
    }

    #[repr(C)]
    struct BufferList {
        count: u32,
        /// First of `count` buffers.
        buffers: [Buffer; 1],
    }

    type IoProc = unsafe extern "C" fn(
        u32,
        *const c_void,
        *const BufferList,
        *const c_void,
        *mut c_void,
        *const c_void,
        *mut c_void,
    ) -> i32;

    #[link(name = "CoreAudio", kind = "framework")]
    unsafe extern "C" {
        fn AudioDeviceCreateIOProcID(
            id: u32,
            proc_: IoProc,
            client: *mut c_void,
            out: *mut Option<IoProc>,
        ) -> i32;
        fn AudioDeviceDestroyIOProcID(id: u32, proc_: Option<IoProc>) -> i32;
        fn AudioDeviceStart(id: u32, proc_: Option<IoProc>) -> i32;
        fn AudioDeviceStop(id: u32, proc_: Option<IoProc>) -> i32;
    }

    /// A running device callback, stopped and removed on drop.
    struct Stream {
        id: u32,
        proc_id: Option<IoProc>,
    }

    impl Stream {
        /// # Safety
        /// `client` must stay valid, and be what `callback` expects, until the
        /// returned stream is dropped.
        unsafe fn start(id: u32, callback: IoProc, client: *mut c_void) -> Result<Self, String> {
            let mut stream = Self { id, proc_id: None };
            // SAFETY: the caller keeps `client` alive for the stream's lifetime.
            let status =
                unsafe { AudioDeviceCreateIOProcID(id, callback, client, &mut stream.proc_id) };
            if status != 0 {
                return Err(format!("could not open the audio device ({status})"));
            }
            // SAFETY: the proc id was just created for this device.
            let status = unsafe { AudioDeviceStart(id, stream.proc_id) };
            if status != 0 {
                return Err(format!("could not start the audio device ({status})"));
            }
            Ok(stream)
        }
    }

    impl Drop for Stream {
        fn drop(&mut self) {
            if self.proc_id.is_some() {
                // SAFETY: stops and removes the callback registered in `start`.
                unsafe {
                    AudioDeviceStop(self.id, self.proc_id);
                    AudioDeviceDestroyIOProcID(self.id, self.proc_id);
                }
            }
        }
    }

    struct Shared {
        started: Instant,
        callbacks: AtomicU64,
        /// Milliseconds after `started`, plus one; zero means never.
        last_sound: AtomicU64,
        /// Loudest sample since the last reading, as `f32` bits. For
        /// non-negative floats the bit patterns order like the values.
        peak: AtomicU32,
        recording: AtomicBool,
        recorded: AtomicUsize,
        /// Test recording storage, allocated up front.
        tape: Box<[AtomicU32]>,
    }

    /// Runs on CoreAudio's real-time thread: no allocation, no locks. Samples
    /// are only measured, and kept just while a test recording is running.
    unsafe extern "C" fn listen(
        _: u32,
        _: *const c_void,
        input: *const BufferList,
        _: *const c_void,
        _: *mut c_void,
        _: *const c_void,
        client: *mut c_void,
    ) -> i32 {
        // SAFETY: `client` is the `Shared` owned by the live `Monitor`, and
        // CoreAudio passes `count` valid buffers of `byte_size` bytes of f32.
        unsafe {
            let shared = &*client.cast::<Shared>();
            if input.is_null() {
                return 0;
            }
            let buffers =
                std::slice::from_raw_parts((*input).buffers.as_ptr(), (*input).count as usize);
            let mut peak = 0f32;
            for (index, b) in buffers.iter().enumerate() {
                if b.data.is_null() {
                    continue;
                }
                let samples = std::slice::from_raw_parts(b.data, b.byte_size as usize / 4);
                peak = samples.iter().fold(peak, |p, s| p.max(s.abs()));
                if index == 0 && shared.recording.load(Ordering::Acquire) {
                    let mut at = shared.recorded.load(Ordering::Relaxed);
                    for sample in samples.iter().step_by(b.channels.max(1) as usize) {
                        let Some(slot) = shared.tape.get(at) else {
                            break;
                        };
                        slot.store(sample.to_bits(), Ordering::Relaxed);
                        at += 1;
                    }
                    shared.recorded.store(at, Ordering::Release);
                }
            }
            if peak > 0. {
                let now = shared.started.elapsed().as_millis() as u64;
                shared.last_sound.store(now + 1, Ordering::Relaxed);
                shared.peak.fetch_max(peak.to_bits(), Ordering::Relaxed);
            }
            shared.callbacks.fetch_add(1, Ordering::Relaxed);
        }
        0
    }

    /// An open input stream; macOS shows its microphone indicator while it lives.
    pub struct Monitor {
        /// Dropped first, so the callback is gone before `shared` is freed.
        _stream: Stream,
        shared: Box<Shared>,
        rate: f64,
    }

    impl Monitor {
        pub fn start(name: &str) -> Result<Self, String> {
            let id = find(name)?;
            let rate = sample_rate(id)?;
            let capacity = (rate * f64::from(MAX_RECORDING_SECONDS)) as usize;
            let shared = Box::new(Shared {
                started: Instant::now(),
                callbacks: AtomicU64::new(0),
                last_sound: AtomicU64::new(0),
                peak: AtomicU32::new(0),
                recording: AtomicBool::new(false),
                recorded: AtomicUsize::new(0),
                tape: (0..capacity).map(|_| AtomicU32::new(0)).collect(),
            });
            let client = (&raw const *shared).cast_mut().cast();
            // SAFETY: the boxed `Shared` has a stable address and outlives the
            // stream, which is declared (and so dropped) before it.
            let stream = unsafe { Stream::start(id, listen, client)? };
            Ok(Self {
                _stream: stream,
                shared,
                rate,
            })
        }

        /// Loudest sample, 0..=1, since the previous call.
        pub fn take_peak(&self) -> f32 {
            f32::from_bits(self.shared.peak.swap(0, Ordering::Relaxed)).min(1.)
        }

        pub fn start_recording(&self) {
            self.shared.recording.store(false, Ordering::Release);
            self.shared.recorded.store(0, Ordering::Release);
            self.shared.recording.store(true, Ordering::Release);
        }

        pub fn recorded_seconds(&self) -> f32 {
            (self.shared.recorded.load(Ordering::Acquire) as f64 / self.rate) as f32
        }

        pub fn stop_recording(&self) -> Recording {
            self.shared.recording.store(false, Ordering::Release);
            let len = self.shared.recorded.load(Ordering::Acquire);
            let samples = self.shared.tape[..len.min(self.shared.tape.len())]
                .iter()
                .map(|s| f32::from_bits(s.swap(0, Ordering::Relaxed)))
                .collect();
            Recording {
                samples,
                rate: self.rate,
            }
        }

        pub fn signal(&self) -> Signal {
            classify(
                self.shared.started.elapsed().as_millis() as u64,
                self.shared.callbacks.load(Ordering::Relaxed),
                self.shared
                    .last_sound
                    .load(Ordering::Relaxed)
                    .checked_sub(1),
            )
        }
    }

    struct Playback {
        samples: Vec<f32>,
        position: AtomicUsize,
    }

    /// Real-time thread: copies the recording to every output channel.
    unsafe extern "C" fn play(
        _: u32,
        _: *const c_void,
        _: *const BufferList,
        _: *const c_void,
        output: *mut c_void,
        _: *const c_void,
        client: *mut c_void,
    ) -> i32 {
        // SAFETY: `client` is the `Playback` owned by the live `Player`, and
        // CoreAudio passes `count` writable buffers of `byte_size` bytes of f32.
        unsafe {
            let playback = &*client.cast::<Playback>();
            if output.is_null() {
                return 0;
            }
            let list = output.cast::<BufferList>();
            let buffers =
                std::slice::from_raw_parts((*list).buffers.as_ptr(), (*list).count as usize);
            let start = playback.position.load(Ordering::Relaxed);
            let mut frames = 0;
            for b in buffers {
                if b.data.is_null() {
                    continue;
                }
                let channels = b.channels.max(1) as usize;
                let samples =
                    std::slice::from_raw_parts_mut(b.data.cast_mut(), b.byte_size as usize / 4);
                for (i, frame) in samples.chunks_mut(channels).enumerate() {
                    frame.fill(playback.samples.get(start + i).copied().unwrap_or(0.));
                }
                frames = frames.max(samples.len() / channels);
            }
            playback.position.store(start + frames, Ordering::Relaxed);
        }
        0
    }

    /// Plays a [`Recording`] on the named device's output.
    pub struct Player {
        /// Dropped first, so the callback is gone before `playback` is freed.
        _stream: Stream,
        playback: Box<Playback>,
        started: Instant,
        seconds: f32,
    }

    impl Player {
        pub fn start(name: &str, recording: &Recording) -> Result<Self, String> {
            let id = find_in(name, b"outp")
                .ok_or_else(|| format!("macOS lists no {name} headphones"))?;
            let playback = Box::new(Playback {
                samples: resample(&recording.samples, recording.rate, sample_rate(id)?),
                position: AtomicUsize::new(0),
            });
            let client = (&raw const *playback).cast_mut().cast();
            // SAFETY: the boxed `Playback` has a stable address and outlives the
            // stream, which is declared (and so dropped) before it.
            let stream = unsafe { Stream::start(id, play, client)? };
            Ok(Self {
                _stream: stream,
                playback,
                started: Instant::now(),
                seconds: recording.seconds(),
            })
        }

        /// Samples handed to the device so far.
        pub fn position(&self) -> usize {
            self.playback.position.load(Ordering::Relaxed)
        }

        /// True once everything was handed over, or if the device stopped asking.
        pub fn finished(&self) -> bool {
            self.position() >= self.playback.samples.len()
                || self.started.elapsed().as_secs_f32() > self.seconds + 2.
        }
    }
}

#[cfg(target_os = "windows")]
#[path = "audio_windows.rs"]
mod imp;

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod imp {
    use super::{Level, Recording, Signal};
    const UNSUPPORTED: &str = "Microphone controls are only implemented on macOS";
    pub fn level(_: &str) -> Result<Level, String> {
        Err(UNSUPPORTED.into())
    }
    pub fn set_volume(_: &str, _: f32) -> Result<Level, String> {
        Err(UNSUPPORTED.into())
    }
    pub fn set_muted(_: &str, _: bool) -> Result<Level, String> {
        Err(UNSUPPORTED.into())
    }
    pub struct Monitor;
    impl Monitor {
        pub fn start(_: &str) -> Result<Self, String> {
            Err(UNSUPPORTED.into())
        }
        pub fn signal(&self) -> Signal {
            Signal::Starting
        }
        pub fn take_peak(&self) -> f32 {
            0.
        }
        pub fn start_recording(&self) {}
        pub fn recorded_seconds(&self) -> f32 {
            0.
        }
        pub fn stop_recording(&self) -> Recording {
            Recording {
                samples: Vec::new(),
                rate: 1.,
            }
        }
    }
    pub struct Player;
    impl Player {
        pub fn start(_: &str, _: &Recording) -> Result<Self, String> {
            Err(UNSUPPORTED.into())
        }
        pub fn position(&self) -> usize {
            0
        }
        pub fn finished(&self) -> bool {
            true
        }
    }
}

pub use imp::{Monitor, Player, level, set_muted, set_volume};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recording_resamples_and_detects_silence() {
        assert_eq!(resample(&[0., 1.], 1., 2.), vec![0., 0.5, 1., 1.]);
        assert_eq!(resample(&[1., 0., 1., 0.], 2., 1.), vec![1., 1.]);
        let mut recording = Recording {
            samples: vec![0.; 48_000],
            rate: 48_000.,
        };
        assert!(recording.is_silent());
        assert_eq!(recording.seconds(), 1.);
        recording.samples[7] = 0.1;
        assert!(!recording.is_silent());
    }

    #[test]
    fn silence_after_sound_is_a_mute() {
        assert_eq!(classify(100, 0, None), Signal::Starting);
        assert_eq!(classify(900, 40, Some(800)), Signal::Live);
        assert_eq!(
            classify(2000, 90, Some(800)),
            Signal::Silent { heard_before: true }
        );
        assert_eq!(
            classify(2000, 90, None),
            Signal::Silent {
                heard_before: false
            }
        );
    }
}
