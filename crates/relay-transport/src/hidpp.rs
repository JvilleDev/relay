//! Serialized HID++ 2.0 sessions over HIDAPI, plus a mock transport for tests.
//!
//! One [`HidppSession`] owns its transport end to end; commands are serialized
//! per session, across sessions with an in-process mutex, and across Relay
//! processes with the shared advisory file lock. Responses are matched to
//! requests (feature + function + software id + device index), HID++ error
//! frames are decoded, and every exchange has a timeout. Disconnects map to
//! [`HidppError::Disconnected`].
use relay_logitech::hidpp::{self, HidppError};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Default per-exchange timeout. Solaar uses 4 s for devices, 0.9 s for receivers;
/// we pick a middle ground because our calls are user-initiated and serialized.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_millis(1200);
/// How many unrelated reports we skip before failing one exchange.
const MAX_UNRELATED: usize = 32;

/// Bidirectional HID report transport. `read_report` returns `Ok(0)` on timeout.
pub trait HidppTransport {
    fn write_report(&mut self, data: &[u8]) -> Result<(), HidppError>;
    fn read_report(&mut self, buf: &mut [u8], timeout_ms: u32) -> Result<usize, HidppError>;
}

/// Serialized HID++ session bound to one device index on one transport.
pub struct HidppSession<T: HidppTransport> {
    transport: T,
    device_index: u8,
    timeout: Duration,
    features: HashMap<u16, Option<u8>>,
    long_only: bool,
    _guard: Option<CommandGuard>,
}

/// Owns both locks for the session lifetime.
pub struct CommandGuard {
    _process: std::sync::MutexGuard<'static, ()>,
    _file: Option<std::fs::File>,
}

static PROCESS_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn process_mutex() -> &'static Mutex<()> {
    PROCESS_LOCK.get_or_init(|| Mutex::new(()))
}

impl CommandGuard {
    /// Acquire before opening HID: some platforms open interfaces exclusively.
    pub fn acquire() -> Result<Self, HidppError> {
        let process = process_mutex()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let file = acquire_device_lock()?;
        Ok(Self {
            _process: process,
            _file: Some(file),
        })
    }
}

/// Cross-process advisory lock shared with the existing Relay read-only queries.
pub fn acquire_device_lock() -> Result<std::fs::File, HidppError> {
    use fs2::FileExt;
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(std::env::temp_dir().join("relay-hid-commands.lock"))
        .map_err(|e| HidppError::Transport(format!("could not open device lock: {e}")))?;
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match lock.try_lock_exclusive() {
            Ok(()) => return Ok(lock),
            Err(error)
                if error.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(error) => {
                return Err(HidppError::Transport(format!(
                    "could not acquire Relay device lock: {error}"
                )));
            }
        }
    }
}

impl<T: HidppTransport> HidppSession<T> {
    /// Wrap a transport. `device_index`: 0xff direct, 1 receiver slot 1.
    pub fn new(transport: T, device_index: u8) -> Self {
        Self {
            transport,
            device_index,
            timeout: DEFAULT_TIMEOUT,
            features: HashMap::new(),
            long_only: false,
            _guard: None,
        }
    }

    /// For devices that ignore short reports: discover features with long ones
    /// straight away instead of waiting for a short request to time out.
    pub fn long_only(mut self) -> Self {
        self.long_only = true;
        self
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Serialize this session in-process and across Relay processes.
    pub fn serialized(mut self) -> Result<Self, HidppError> {
        self._guard = Some(CommandGuard::acquire()?);
        Ok(self)
    }

    pub fn with_guard(mut self, guard: CommandGuard) -> Self {
        self._guard = Some(guard);
        self
    }

    pub fn device_index(&self) -> u8 {
        self.device_index
    }

    /// One serialized request/response round trip with matching + timeout.
    pub fn exchange(&mut self, request: &[u8]) -> Result<Vec<u8>, HidppError> {
        self.transport.write_report(request)?;
        let deadline = Instant::now() + self.timeout;
        let mut buf = [0u8; 64];
        let mut unrelated = 0usize;
        loop {
            let now = Instant::now();
            if now >= deadline {
                return Err(HidppError::Timeout);
            }
            let remaining_ms = (deadline - now).as_millis().min(u32::MAX as u128) as u32;
            let remaining_ms = remaining_ms.clamp(1, 250);
            let n = match self.transport.read_report(&mut buf, remaining_ms) {
                Ok(0) => continue, // read timeout slice; retry until deadline
                Ok(n) => n,
                Err(HidppError::Disconnected) => return Err(HidppError::Disconnected),
                Err(e) => return Err(e),
            };
            match hidpp::match_response(request, &buf[..n]) {
                Some(Ok(params)) => return Ok(params),
                Some(Err(e)) => return Err(e),
                None => {
                    unrelated += 1;
                    if unrelated >= MAX_UNRELATED {
                        return Err(HidppError::InvalidResponse(format!(
                            "too many unrelated reports ({MAX_UNRELATED}) without a matching response"
                        )));
                    }
                }
            }
        }
    }

    /// Resolve a HID++ feature id to its dynamically-assigned index (cached).
    /// `Ok(None)` = device explicitly reports the feature unsupported.
    pub fn feature(&mut self, feature_id: u16) -> Result<Option<u8>, HidppError> {
        if let Some(cached) = self.features.get(&feature_id) {
            return Ok(*cached);
        }
        // try short, fall back to long (some headsets accept only long reports)
        let long_req = hidpp::get_feature_request_long(self.device_index, feature_id);
        let params = if self.long_only {
            self.exchange(&long_req)?
        } else {
            let short_req = hidpp::get_feature_request(self.device_index, feature_id);
            match self.exchange(&short_req) {
                Ok(p) => p,
                Err(HidppError::Timeout) | Err(HidppError::InvalidResponse(_)) => {
                    self.exchange(&long_req)?
                }
                Err(e) => return Err(e),
            }
        };
        let index = hidpp::parse_feature_response(&params).map(|info| info.index);
        self.features.insert(feature_id, index);
        Ok(index)
    }

    /// Like [`Self::feature`] but errors `UnsupportedFeature` when absent.
    pub fn require_feature(&mut self, feature_id: u16) -> Result<u8, HidppError> {
        self.feature(feature_id)?
            .ok_or(HidppError::UnsupportedFeature(feature_id))
    }
}

/// HIDAPI-backed transport on a single HID interface.
pub struct HidapiTransport {
    device: crate::link::Link,
}

impl HidapiTransport {
    pub(crate) fn new(device: crate::link::Link) -> Self {
        Self { device }
    }
}

impl HidppTransport for HidapiTransport {
    fn write_report(&mut self, data: &[u8]) -> Result<(), HidppError> {
        let written = self
            .device
            .write(data)
            .map_err(|e| HidppError::Transport(e.to_string()))?;
        if !crate::complete_hid_write(written, data.len()) {
            return Err(HidppError::Transport(format!(
                "short HID write: {written}/{} bytes",
                data.len()
            )));
        }
        Ok(())
    }

    fn read_report(&mut self, buf: &mut [u8], timeout_ms: u32) -> Result<usize, HidppError> {
        self.device
            .read_timeout(buf, timeout_ms as i32)
            .map_err(|e| HidppError::Transport(e.to_string()))
    }
}

/// In-memory transport for protocol tests. Queued responses are consumed in
/// order; writes are recorded. A `None` entry means read timeout.
#[derive(Default)]
pub struct MockTransport {
    pub responses: std::collections::VecDeque<Option<Vec<u8>>>,
    pub written: Vec<Vec<u8>>,
    /// When true, next write returns Disconnected once.
    pub fail_write_once: bool,
}

impl MockTransport {
    pub fn new(responses: impl IntoIterator<Item = Vec<u8>>) -> Self {
        Self {
            responses: responses.into_iter().map(Some).collect(),
            ..Default::default()
        }
    }
    pub fn push(&mut self, response: Vec<u8>) {
        self.responses.push_back(Some(response));
    }
    pub fn push_timeout(&mut self) {
        self.responses.push_back(None);
    }
}

impl HidppTransport for MockTransport {
    fn write_report(&mut self, data: &[u8]) -> Result<(), HidppError> {
        if self.fail_write_once {
            self.fail_write_once = false;
            return Err(HidppError::Disconnected);
        }
        self.written.push(data.to_vec());
        Ok(())
    }
    fn read_report(&mut self, buf: &mut [u8], _timeout_ms: u32) -> Result<usize, HidppError> {
        match self.responses.pop_front() {
            Some(Some(data)) => {
                let n = data.len().min(buf.len());
                buf[..n].copy_from_slice(&data[..n]);
                Ok(n)
            }
            Some(None) => Ok(0),
            None => Ok(0),
        }
    }
}

/// Shared handle alias for app-level use.
pub type SharedSession<T> = Arc<Mutex<HidppSession<T>>>;

#[cfg(test)]
mod tests {
    use super::*;
    use relay_logitech::hidpp::{self as h, SW_ID};

    #[test]
    fn exchange_matches_and_skips_unrelated() {
        let req = h::short(1, 3, 0x10, [0, 0, 0]);
        let reply = vec![h::REPORT_LONG, 1, 3, 0x10 | SW_ID, 42, 0, 0];
        // unrelated notification first, then our response
        let noise = vec![h::REPORT_LONG, 1, 9, 0, 1, 2, 3];
        let mut session = HidppSession::new(MockTransport::new([noise, reply]), 1)
            .with_timeout(Duration::from_millis(200));
        let params = session.exchange(&req).unwrap();
        assert_eq!(params.first(), Some(&42));
        assert_eq!(session.transport.written, vec![req.to_vec()]);
    }

    #[test]
    fn exchange_decodes_hidpp_error_frames() {
        let req = h::short(1, 3, 0x30, [0, 0x03, 0x20]);
        let err_frame = vec![h::REPORT_SHORT, 1, 0xff, 3, 0x30 | SW_ID, 0x03];
        let mut session = HidppSession::new(MockTransport::new([err_frame]), 1);
        match session.exchange(&req) {
            Err(HidppError::Hidpp { feature, code, .. }) => {
                assert_eq!(feature, 3);
                assert_eq!(code, 0x03);
            }
            other => panic!("expected hidpp error, got {other:?}"),
        }
    }

    #[test]
    fn exchange_times_out() {
        let req = h::short(1, 0, 0x10, [0, 0, 0]);
        let mut session =
            HidppSession::new(MockTransport::default(), 1).with_timeout(Duration::from_millis(50));
        assert!(matches!(session.exchange(&req), Err(HidppError::Timeout)));
    }

    #[test]
    fn exchange_maps_disconnect() {
        let req = h::short(1, 0, 0x10, [0, 0, 0]);
        let mut transport = MockTransport::default();
        transport.fail_write_once = true;
        let mut session = HidppSession::new(transport, 1);
        assert!(matches!(
            session.exchange(&req),
            Err(HidppError::Disconnected)
        ));
    }

    #[test]
    fn feature_discovery_is_dynamic_and_cached() {
        // root getFeature(0x2201) -> index 7, type 0, version 1
        let reply = vec![h::REPORT_SHORT, 1, 0, SW_ID, 7, 0, 1];
        let mut session = HidppSession::new(MockTransport::new([reply]), 1);
        assert_eq!(
            session.feature(h::feature::ADJUSTABLE_DPI).unwrap(),
            Some(7)
        );
        // cached: no second exchange
        assert_eq!(
            session.feature(h::feature::ADJUSTABLE_DPI).unwrap(),
            Some(7)
        );
        assert_eq!(session.transport.written.len(), 1);
        let request = &session.transport.written[0];
        assert_eq!(request, &h::short(1, 0, 0x00, [0x22, 0x01, 0]).to_vec());
    }

    #[test]
    fn unsupported_feature_is_none() {
        let reply = vec![h::REPORT_SHORT, 1, 0, SW_ID, 0, 0, 0]; // index 0 = unsupported
        let mut session = HidppSession::new(MockTransport::new([reply]), 1);
        assert_eq!(session.feature(0x9999).unwrap(), None);
        assert!(matches!(
            session.require_feature(0x9999),
            Err(HidppError::UnsupportedFeature(0x9999))
        ));
    }
}
