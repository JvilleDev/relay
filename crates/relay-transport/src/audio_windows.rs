//! Windows audio endpoints and WASAPI streams.
use super::{Level, MAX_RECORDING_SECONDS, Recording, Signal, classify, resample};
use cpal::{
    FromSample, Sample, SampleFormat, SizedSample,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering},
        mpsc,
    },
    time::Instant,
};
use windows::{
    Win32::{
        Media::Audio::{Endpoints::IAudioEndpointVolume, IMMDeviceEnumerator, MMDeviceEnumerator},
        System::Com::{
            CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
        },
    },
    core::HSTRING,
};

fn device(name: &str, input: bool) -> Result<cpal::Device, String> {
    let host = cpal::default_host();
    let devices = if input {
        host.input_devices()
    } else {
        host.output_devices()
    }
    .map_err(|e| e.to_string())?;
    devices
        .into_iter()
        .find(|d| {
            d.description()
                .is_ok_and(|desc| desc.name().to_lowercase().contains(&name.to_lowercase()))
        })
        .ok_or_else(|| {
            format!(
                "No {name} {} device found",
                if input { "microphone" } else { "headphones" }
            )
        })
}

fn endpoint(name: &str, change: Option<(Option<f32>, Option<bool>)>) -> Result<Level, String> {
    let id = device(name, true)?.id().map_err(|e| e.to_string())?;
    // COM interfaces are used and released on this thread before CoUninitialize.
    unsafe {
        let initialized = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let result = (|| -> windows::core::Result<Level> {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let endpoint = enumerator.GetDevice(&HSTRING::from(id.id()))?;
            let volume: IAudioEndpointVolume = endpoint.Activate(CLSCTX_ALL, None)?;
            if let Some((level, muted)) = change {
                if let Some(level) = level {
                    volume.SetMasterVolumeLevelScalar(level.clamp(0., 1.), std::ptr::null())?;
                }
                if let Some(muted) = muted {
                    volume.SetMute(muted, std::ptr::null())?;
                }
            }
            Ok(Level {
                volume: volume.GetMasterVolumeLevelScalar()?,
                muted: Some(volume.GetMute()?.as_bool()),
            })
        })()
        .map_err(|e| e.to_string());
        if initialized {
            CoUninitialize();
        }
        result
    }
}
pub fn level(name: &str) -> Result<Level, String> {
    endpoint(name, None)
}
pub fn set_volume(name: &str, volume: f32) -> Result<Level, String> {
    endpoint(name, Some((Some(volume), None)))
}
pub fn set_muted(name: &str, muted: bool) -> Result<Level, String> {
    endpoint(name, Some((None, Some(muted))))
}

struct Shared {
    started: Instant,
    callbacks: AtomicU64,
    last_sound: AtomicU64,
    peak: AtomicU32,
    recording: AtomicBool,
    recorded: AtomicUsize,
    tape: Box<[AtomicU32]>,
}
fn input_stream<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    shared: Arc<Shared>,
) -> Result<cpal::Stream, String>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let channels = config.channels as usize;
    device
        .build_input_stream(
            config.clone(),
            move |data: &[T], _| {
                let mut peak = 0f32;
                let recording = shared.recording.load(Ordering::Acquire);
                let mut at = shared.recorded.load(Ordering::Relaxed);
                for frame in data.chunks(channels) {
                    for &sample in frame {
                        peak = peak.max(f32::from_sample(sample).abs());
                    }
                    if recording && let Some(slot) = shared.tape.get(at) {
                        slot.store(f32::from_sample(frame[0]).to_bits(), Ordering::Relaxed);
                        at += 1;
                    }
                }
                if recording {
                    shared.recorded.store(at, Ordering::Release);
                }
                if peak > 0. {
                    shared.last_sound.store(
                        shared.started.elapsed().as_millis() as u64 + 1,
                        Ordering::Relaxed,
                    );
                    shared.peak.fetch_max(peak.to_bits(), Ordering::Relaxed);
                }
                shared.callbacks.fetch_add(1, Ordering::Relaxed);
            },
            |e| eprintln!("Audio input error: {e}"),
            None,
        )
        .map_err(|e| e.to_string())
}
fn worker<T: Send + 'static>(
    start: impl FnOnce() -> Result<(T, cpal::Stream), String> + Send + 'static,
) -> Result<(T, mpsc::Sender<()>), String> {
    let (tx, rx) = mpsc::sync_channel(1);
    let (stop, wait) = mpsc::channel();
    std::thread::spawn(move || match start() {
        Ok((value, stream)) => {
            if tx.send(Ok(value)).is_ok() {
                let _ = wait.recv();
            }
            drop(stream);
        }
        Err(e) => {
            let _ = tx.send(Err(e));
        }
    });
    Ok((rx.recv().map_err(|e| e.to_string())??, stop))
}
pub struct Monitor {
    shared: Arc<Shared>,
    rate: f64,
    _stop: mpsc::Sender<()>,
}
impl Monitor {
    pub fn start(name: &str) -> Result<Self, String> {
        let name = name.to_owned();
        let ((shared, rate), stop) = worker(move || {
            let dev = device(&name, true)?;
            let supported = dev.default_input_config().map_err(|e| e.to_string())?;
            let rate = supported.sample_rate() as f64;
            let config = supported.config();
            let shared = Arc::new(Shared {
                started: Instant::now(),
                callbacks: AtomicU64::new(0),
                last_sound: AtomicU64::new(0),
                peak: AtomicU32::new(0),
                recording: AtomicBool::new(false),
                recorded: AtomicUsize::new(0),
                tape: (0..(rate * MAX_RECORDING_SECONDS as f64) as usize)
                    .map(|_| AtomicU32::new(0))
                    .collect(),
            });
            let stream = match supported.sample_format() {
                SampleFormat::F32 => input_stream::<f32>(&dev, &config, shared.clone()),
                SampleFormat::I16 => input_stream::<i16>(&dev, &config, shared.clone()),
                SampleFormat::U16 => input_stream::<u16>(&dev, &config, shared.clone()),
                SampleFormat::I32 => input_stream::<i32>(&dev, &config, shared.clone()),
                f => Err(format!("Unsupported input sample format: {f:?}")),
            }?;
            stream.play().map_err(|e| e.to_string())?;
            Ok(((shared, rate), stream))
        })?;
        Ok(Self {
            shared,
            rate,
            _stop: stop,
        })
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
    pub fn take_peak(&self) -> f32 {
        f32::from_bits(self.shared.peak.swap(0, Ordering::Relaxed)).min(1.)
    }
    pub fn start_recording(&self) {
        self.shared.recording.store(false, Ordering::Release);
        self.shared.recorded.store(0, Ordering::Release);
        self.shared.recording.store(true, Ordering::Release);
    }
    pub fn recorded_seconds(&self) -> f32 {
        self.shared.recorded.load(Ordering::Acquire) as f32 / self.rate as f32
    }
    pub fn stop_recording(&self) -> Recording {
        self.shared.recording.store(false, Ordering::Release);
        let n = self
            .shared
            .recorded
            .load(Ordering::Acquire)
            .min(self.shared.tape.len());
        Recording {
            samples: self.shared.tape[..n]
                .iter()
                .map(|s| f32::from_bits(s.load(Ordering::Relaxed)))
                .collect(),
            rate: self.rate,
        }
    }
}
fn output_stream<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    samples: Arc<Vec<f32>>,
    position: Arc<AtomicUsize>,
) -> Result<cpal::Stream, String>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = config.channels as usize;
    device
        .build_output_stream(
            config.clone(),
            move |data: &mut [T], _| {
                let start = position.load(Ordering::Relaxed);
                let mut count = 0;
                for (i, frame) in data.chunks_mut(channels).enumerate() {
                    frame.fill(T::from_sample(
                        samples.get(start + i).copied().unwrap_or(0.),
                    ));
                    count = i + 1;
                }
                position.store(start + count, Ordering::Relaxed);
            },
            |e| eprintln!("Audio output error: {e}"),
            None,
        )
        .map_err(|e| e.to_string())
}
pub struct Player {
    position: Arc<AtomicUsize>,
    len: usize,
    started: Instant,
    seconds: f32,
    _stop: mpsc::Sender<()>,
}
impl Player {
    pub fn start(name: &str, recording: &Recording) -> Result<Self, String> {
        let name = name.to_owned();
        let input = recording.samples.clone();
        let rate = recording.rate;
        let seconds = recording.seconds();
        let ((position, len), stop) = worker(move || {
            let dev = device(&name, false)?;
            let supported = dev.default_output_config().map_err(|e| e.to_string())?;
            let config = supported.config();
            let samples = Arc::new(resample(&input, rate, supported.sample_rate() as f64));
            let len = samples.len();
            let position = Arc::new(AtomicUsize::new(0));
            let stream = match supported.sample_format() {
                SampleFormat::F32 => output_stream::<f32>(&dev, &config, samples, position.clone()),
                SampleFormat::I16 => output_stream::<i16>(&dev, &config, samples, position.clone()),
                SampleFormat::U16 => output_stream::<u16>(&dev, &config, samples, position.clone()),
                SampleFormat::I32 => output_stream::<i32>(&dev, &config, samples, position.clone()),
                f => Err(format!("Unsupported output sample format: {f:?}")),
            }?;
            stream.play().map_err(|e| e.to_string())?;
            Ok(((position, len), stream))
        })?;
        Ok(Self {
            position,
            len,
            started: Instant::now(),
            seconds,
            _stop: stop,
        })
    }
    pub fn position(&self) -> usize {
        self.position.load(Ordering::Relaxed)
    }
    pub fn finished(&self) -> bool {
        self.position() >= self.len || self.started.elapsed().as_secs_f32() > self.seconds + 2.
    }
}
