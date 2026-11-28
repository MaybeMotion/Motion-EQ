//! The live settings block shared by the MotionEQ app (writer) and the APO
//! inside the audio engine (reader).
//!
//! It is a small file, `C:\ProgramData\MotionEQ\engine\live.bin`, that both
//! processes map into memory. A file (rather than a named `Global\` section)
//! needs no special privileges, works across sessions, and keeps the last
//! settings on disk: when the app isn't running, the engine still finds them.
//!
//! Updates use a seqlock per slot. The writer makes the counter odd, writes,
//! then makes it even. The reader (on the real-time audio thread) checks the
//! counter once per block and copies the settings only when it has changed,
//! is even, and didn't move while copying. It never waits, allocates or
//! makes a system call; a torn read is simply retried on the next block.
//!
//! The engine writes back per-device feedback (heartbeat, format, output
//! peak, clipped frames) for the app's status line and clipping indicator.

use crate::Settings;
use motioneq_dsp::filter::{FilterKind, FilterParams};
use motioneq_dsp::MAX_FILTERS;
use std::cell::UnsafeCell;
use std::sync::atomic::{fence, AtomicU32, Ordering};
use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, GetFileSizeEx, SetEndOfFile, SetFilePointerEx, FILE_ATTRIBUTE_NORMAL, FILE_BEGIN, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, OPEN_ALWAYS, OPEN_EXISTING,
};
use windows::Win32::System::Memory::{
    CreateFileMappingW, FlushViewOfFile, MapViewOfFile, UnmapViewOfFile, VirtualLock, FILE_MAP_READ, FILE_MAP_WRITE,
    MEMORY_MAPPED_VIEW_ADDRESS, PAGE_READONLY, PAGE_READWRITE,
};
use windows_core::{HSTRING, PCWSTR};

/// "MEQL" in little-endian.
pub const MAGIC: u32 = 0x4C51_454D;
/// Bump when the layout changes; readers ignore other versions.
pub const LAYOUT_VERSION: u32 = 1;
/// Settings slots: 0 applies to every device; 1.. are per-device (Stage 6).
pub const SLOTS: usize = 9;
/// Devices the engine can report feedback for.
pub const FEEDBACK_SLOTS: usize = 8;
/// The file is this big (room to grow).
pub const FILE_SIZE: usize = 16 * 1024;
/// Length of an endpoint id field ("{guid}" is 38 characters).
pub const ENDPOINT_CHARS: usize = 40;

/// One filter as stored in the file.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WireFilter {
    pub kind: u8,
    pub enabled: u8,
    pub _pad: [u8; 2],
    pub freq_hz: f32,
    pub gain_db: f32,
    pub q: f32,
}

/// One complete EQ setting as stored in the file.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WireSettings {
    pub preamp_db: f32,
    pub bypass: u8,
    pub limiter: u8,
    pub filter_count: u8,
    pub _pad: u8,
    pub filters: [WireFilter; MAX_FILTERS],
}

impl WireSettings {
    pub fn from_settings(s: &Settings) -> Self {
        let mut w = WireSettings {
            preamp_db: s.preamp_db,
            bypass: s.bypass as u8,
            limiter: s.limiter as u8,
            filter_count: s.filter_count.min(MAX_FILTERS) as u8,
            _pad: 0,
            filters: [WireFilter::default(); MAX_FILTERS],
        };
        for (wf, f) in w.filters.iter_mut().zip(s.filters.iter()) {
            *wf = WireFilter {
                kind: f.kind as u8,
                enabled: f.enabled as u8,
                _pad: [0; 2],
                freq_hz: f.freq_hz,
                gain_db: f.gain_db,
                q: f.q,
            };
        }
        w
    }

    /// Back to engine settings. Unknown filter types become disabled peaks;
    /// the processor sanitises every value again anyway.
    pub fn to_settings(&self) -> Settings {
        let mut s = Settings::FLAT;
        s.preamp_db = self.preamp_db;
        s.bypass = self.bypass != 0;
        s.limiter = self.limiter != 0;
        s.filter_count = (self.filter_count as usize).min(MAX_FILTERS);
        for (f, wf) in s.filters.iter_mut().zip(self.filters.iter()) {
            *f = match FilterKind::from_u8(wf.kind) {
                Some(kind) => FilterParams { kind, freq_hz: wf.freq_hz, gain_db: wf.gain_db, q: wf.q, enabled: wf.enabled != 0 },
                None => FilterParams::default(),
            };
        }
        s
    }
}

#[repr(C)]
pub struct Slot {
    /// Seqlock counter: odd while being written.
    pub seq: AtomicU32,
    /// Device this slot is for (UTF-16 "{guid}", zero-padded); empty = all.
    endpoint: UnsafeCell<[u16; ENDPOINT_CHARS]>,
    params: UnsafeCell<WireSettings>,
}

/// What the engine reports about one device.
#[repr(C)]
pub struct Feedback {
    /// 0 = free, 1 = being claimed, 2 = in use.
    pub state: AtomicU32,
    endpoint: UnsafeCell<[u16; ENDPOINT_CHARS]>,
    /// Counts processed blocks (wraps).
    pub heartbeat: AtomicU32,
    pub sample_rate: AtomicU32,
    pub channels: AtomicU32,
    /// Highest output level before clipping protection, in thousandths of
    /// full scale. The app reads and resets it (swap to 0).
    pub peak_milli: AtomicU32,
    /// Frames that would have clipped without protection (the app resets it).
    pub over_frames: AtomicU32,
    /// The settings counter the engine last applied.
    pub applied_seq: AtomicU32,
}

#[repr(C)]
pub struct Shared {
    pub magic: AtomicU32,
    pub version: AtomicU32,
    pub size: AtomicU32,
    _reserved: AtomicU32,
    pub slots: [Slot; SLOTS],
    pub feedback: [Feedback; FEEDBACK_SLOTS],
}

const _: () = assert!(std::mem::size_of::<Shared>() <= FILE_SIZE);

/// A mapped live settings file.
pub struct LiveFile {
    view: *mut Shared,
    mapping: HANDLE,
    file: HANDLE,
    writable: bool,
}

// The mapping is shared memory accessed only through atomics and the
// seqlock protocol, so it can be used from any thread.
unsafe impl Send for LiveFile {}
unsafe impl Sync for LiveFile {}

/// The live file's path (`MOTIONEQ_LIVE_FILE` overrides it for tests).
pub fn live_path() -> std::path::PathBuf {
    std::env::var_os("MOTIONEQ_LIVE_FILE")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(crate::LIVE_FILE))
}

impl LiveFile {
    /// Opens (and if `create`, creates and initialises) the live file.
    /// The engine opens it with `create = false`; if it can only read it,
    /// it still gets settings but writes no feedback.
    pub fn open(create: bool) -> Result<Self, String> {
        let path = live_path();
        let wide = HSTRING::from(path.as_os_str());
        unsafe {
            let share = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
            let disposition = if create { OPEN_ALWAYS } else { OPEN_EXISTING };
            let (file, writable) = match CreateFileW(
                &wide,
                (GENERIC_READ | GENERIC_WRITE).0,
                share,
                None,
                disposition,
                FILE_ATTRIBUTE_NORMAL,
                None,
            ) {
                Ok(h) => (h, true),
                Err(e) if !create => match CreateFileW(&wide, GENERIC_READ.0, share, None, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, None) {
                    Ok(h) => (h, false),
                    Err(_) => return Err(format!("can't open {}: {e}", path.display())),
                },
                Err(e) => return Err(format!("can't open {}: {e}", path.display())),
            };

            if writable && create {
                // New files start empty: grow to full size. Never resize an
                // existing full-size file (the audio engine may have it
                // mapped, and Windows refuses size changes on mapped files).
                let mut size = 0i64;
                let _ = GetFileSizeEx(file, &mut size);
                if size < FILE_SIZE as i64 {
                    let ok = SetFilePointerEx(file, FILE_SIZE as i64, None, FILE_BEGIN).is_ok() && SetEndOfFile(file).is_ok();
                    if !ok {
                        let _ = CloseHandle(file);
                        return Err(format!("can't size {}", path.display()));
                    }
                }
            }

            let protect = if writable { PAGE_READWRITE } else { PAGE_READONLY };
            let mapping = match CreateFileMappingW(file, None, protect, 0, FILE_SIZE as u32, PCWSTR::null()) {
                Ok(m) => m,
                Err(e) => {
                    let _ = CloseHandle(file);
                    return Err(format!("can't map {}: {e}", path.display()));
                }
            };
            let access = if writable { FILE_MAP_READ | FILE_MAP_WRITE } else { FILE_MAP_READ };
            let view: MEMORY_MAPPED_VIEW_ADDRESS = MapViewOfFile(mapping, access, 0, 0, FILE_SIZE);
            if view.Value.is_null() {
                let _ = CloseHandle(mapping);
                let _ = CloseHandle(file);
                return Err(format!("can't map a view of {}", path.display()));
            }
            let live = LiveFile { view: view.Value as *mut Shared, mapping, file, writable };
            if create && writable {
                live.initialise_if_needed();
            }
            Ok(live)
        }
    }

    fn shared(&self) -> &Shared {
        unsafe { &*self.view }
    }

    pub fn is_writable(&self) -> bool {
        self.writable
    }

    /// True when the file has the expected header.
    pub fn is_valid(&self) -> bool {
        let s = self.shared();
        s.magic.load(Ordering::Acquire) == MAGIC && s.version.load(Ordering::Relaxed) == LAYOUT_VERSION
    }

    /// A fresh (or foreign) file gets a header and Flat in every slot.
    fn initialise_if_needed(&self) {
        if self.is_valid() {
            return;
        }
        unsafe { std::ptr::write_bytes(self.view as *mut u8, 0, FILE_SIZE) };
        let flat = Settings::FLAT;
        for i in 0..SLOTS {
            self.publish(i, &flat);
        }
        let s = self.shared();
        s.size.store(FILE_SIZE as u32, Ordering::Relaxed);
        s.version.store(LAYOUT_VERSION, Ordering::Relaxed);
        s.magic.store(MAGIC, Ordering::Release);
    }

    /// Keeps the view in RAM so the audio thread never page-faults on it
    /// (best effort: Windows may refuse, which is harmless).
    pub fn lock_in_memory(&self) {
        unsafe {
            let _ = VirtualLock(self.view as *const _, FILE_SIZE);
        }
    }

    // ---------------------------------------------------------------- writer (app)

    /// Publishes new settings to a slot. Only one writer (the app) at a time.
    pub fn publish(&self, slot: usize, settings: &Settings) {
        if !self.writable || slot >= SLOTS {
            return;
        }
        let s = &self.shared().slots[slot];
        let wire = WireSettings::from_settings(settings);
        let mut seq = s.seq.load(Ordering::Relaxed);
        if seq & 1 == 1 {
            seq = seq.wrapping_add(1); // a writer died mid-update: start clean
        }
        s.seq.store(seq.wrapping_add(1), Ordering::Relaxed);
        fence(Ordering::Release);
        unsafe { std::ptr::write_volatile(s.params.get(), wire) };
        fence(Ordering::Release);
        s.seq.store(seq.wrapping_add(2), Ordering::Release);
    }

    /// The per-device slot for `endpoint`, setting one up if needed (slots
    /// 1..). Returns None when all are taken. Publish the device's settings
    /// to the slot *before* the engine next starts a stream on the device:
    /// it picks its slot when audio starts.
    pub fn assign_slot(&self, endpoint: &str) -> Option<usize> {
        if !self.writable || endpoint.is_empty() {
            return None;
        }
        let shared = self.shared();
        for (i, s) in shared.slots.iter().enumerate().skip(1) {
            if read_endpoint(unsafe { &*s.endpoint.get() }).eq_ignore_ascii_case(endpoint) {
                return Some(i);
            }
        }
        for (i, s) in shared.slots.iter().enumerate().skip(1) {
            if read_endpoint(unsafe { &*s.endpoint.get() }).is_empty() {
                unsafe { write_endpoint(&mut *s.endpoint.get(), &endpoint.to_ascii_lowercase()) };
                return Some(i);
            }
        }
        None
    }

    /// Frees per-device slots whose device isn't in `keep` (they fall back
    /// to slot 0).
    pub fn release_slots_except(&self, keep: &[String]) {
        if !self.writable {
            return;
        }
        for s in self.shared().slots.iter().skip(1) {
            let ep = read_endpoint(unsafe { &*s.endpoint.get() });
            if !ep.is_empty() && !keep.iter().any(|k| k.eq_ignore_ascii_case(&ep)) {
                unsafe { write_endpoint(&mut *s.endpoint.get(), "") };
            }
        }
    }

    /// Asks Windows to write the file to disk now (otherwise it happens
    /// lazily). The app calls this a moment after the last change.
    pub fn flush(&self) {
        unsafe {
            let _ = FlushViewOfFile(self.view as *const _, FILE_SIZE);
        }
    }

    // ---------------------------------------------------------------- reader (engine)

    /// The slot for `endpoint`: its own slot if one is set up, else slot 0.
    pub fn slot_for(&self, endpoint: &str) -> usize {
        if !endpoint.is_empty() {
            for (i, s) in self.shared().slots.iter().enumerate().skip(1) {
                if read_endpoint(unsafe { &*s.endpoint.get() }).eq_ignore_ascii_case(endpoint) {
                    return i;
                }
            }
        }
        0
    }

    /// Real-time safe: if the slot changed since `last_seq`, copies the new
    /// settings into `out`, updates `last_seq` and returns true.
    #[inline]
    pub fn read_if_changed(&self, slot: usize, last_seq: &mut u32, out: &mut WireSettings) -> bool {
        if slot >= SLOTS || !self.is_valid() {
            return false;
        }
        let s = &self.shared().slots[slot];
        let before = s.seq.load(Ordering::Acquire);
        if before == *last_seq || before & 1 == 1 {
            return false;
        }
        let copy = unsafe { std::ptr::read_volatile(s.params.get()) };
        fence(Ordering::Acquire);
        if s.seq.load(Ordering::Relaxed) != before {
            return false; // torn: try again next block
        }
        *out = copy;
        *last_seq = before;
        true
    }

    /// Reads a slot's settings, retrying briefly if a write is in progress
    /// (not for the audio thread).
    pub fn read_now(&self, slot: usize) -> Option<(Settings, u32)> {
        for _ in 0..100 {
            let mut last = u32::MAX;
            let mut wire = WireSettings::from_settings(&Settings::FLAT);
            if self.read_if_changed(slot, &mut last, &mut wire) {
                return Some((wire.to_settings(), last));
            }
            std::thread::yield_now();
        }
        None
    }

    // ---------------------------------------------------------------- feedback

    /// The engine's feedback record for a device, claiming a free one if
    /// needed (not for the audio thread). None when the file is read-only
    /// or all records are taken.
    pub fn claim_feedback(&self, endpoint: &str) -> Option<usize> {
        if !self.writable || !self.is_valid() {
            return None;
        }
        if let Some(i) = self.find_feedback(endpoint) {
            return Some(i);
        }
        for (i, f) in self.shared().feedback.iter().enumerate() {
            if f.state.compare_exchange(0, 1, Ordering::AcqRel, Ordering::Relaxed).is_ok() {
                unsafe { write_endpoint(&mut *f.endpoint.get(), endpoint) };
                f.state.store(2, Ordering::Release);
                return Some(i);
            }
        }
        None
    }

    pub fn find_feedback(&self, endpoint: &str) -> Option<usize> {
        if !self.is_valid() {
            return None;
        }
        self.shared().feedback.iter().position(|f| {
            f.state.load(Ordering::Acquire) == 2 && read_endpoint(unsafe { &*f.endpoint.get() }).eq_ignore_ascii_case(endpoint)
        })
    }

    pub fn feedback(&self, index: usize) -> Option<&Feedback> {
        self.shared().feedback.get(index)
    }
}

impl Drop for LiveFile {
    fn drop(&mut self) {
        unsafe {
            let _ = UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: self.view as *mut _ });
            let _ = CloseHandle(self.mapping);
            let _ = CloseHandle(self.file);
        }
    }
}

fn read_endpoint(chars: &[u16; ENDPOINT_CHARS]) -> String {
    let len = chars.iter().position(|c| *c == 0).unwrap_or(ENDPOINT_CHARS);
    String::from_utf16_lossy(&chars[..len])
}

fn write_endpoint(chars: &mut [u16; ENDPOINT_CHARS], text: &str) {
    *chars = [0; ENDPOINT_CHARS];
    for (c, w) in chars.iter_mut().take(ENDPOINT_CHARS - 1).zip(text.encode_utf16()) {
        *c = w;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use motioneq_dsp::presets;

    fn temp_file(name: &str) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!("motioneq-ipc-test-{name}-{}.bin", std::process::id()));
        let _ = std::fs::remove_file(&p);
        p
    }

    #[test]
    fn wire_round_trip() {
        for name in presets::BUILTIN_NAMES {
            let s = presets::builtin(name).unwrap();
            assert_eq!(WireSettings::from_settings(&s).to_settings(), s, "{name}");
        }
        let mut bad = WireSettings::from_settings(&Settings::FLAT);
        bad.filter_count = 1;
        bad.filters[0].kind = 99;
        assert!(!bad.to_settings().filters[0].enabled);
    }

    // One test owns the env var so the tests don't race on it.
    #[test]
    fn publish_read_feedback_and_persistence() {
        let path = temp_file("live");
        std::env::set_var("MOTIONEQ_LIVE_FILE", &path);

        let app = LiveFile::open(true).unwrap();
        assert!(app.is_valid() && app.is_writable());
        assert_eq!(std::fs::metadata(&path).unwrap().len(), FILE_SIZE as u64);

        // A fresh file holds Flat.
        let engine = LiveFile::open(false).unwrap();
        let (flat, _) = engine.read_now(0).unwrap();
        assert_eq!(flat, Settings::FLAT);

        // The reader sees each new publish exactly once.
        let mut last = u32::MAX;
        let mut wire = WireSettings::from_settings(&Settings::FLAT);
        assert!(engine.read_if_changed(0, &mut last, &mut wire));
        assert!(!engine.read_if_changed(0, &mut last, &mut wire), "no change, no copy");
        let bass = presets::builtin("Bass Boost").unwrap();
        app.publish(0, &bass);
        assert!(engine.read_if_changed(0, &mut last, &mut wire));
        assert_eq!(wire.to_settings(), bass);
        assert_eq!(last % 2, 0);

        // A write in progress (odd counter) is never read.
        let s = &app.shared().slots[0];
        let seq = s.seq.load(Ordering::Relaxed);
        s.seq.store(seq + 1, Ordering::Relaxed);
        assert!(!engine.read_if_changed(0, &mut last, &mut wire));
        app.publish(0, &Settings::FLAT); // recovers from the stuck odd value
        assert!(engine.read_if_changed(0, &mut last, &mut wire));
        assert_eq!(wire.to_settings(), Settings::FLAT);

        // Per-device slot lookup falls back to slot 0...
        let dev = "{6206f28f-cb36-45b6-800e-41c64e6546fe}";
        assert_eq!(engine.slot_for(dev), 0);
        // ...until the app sets one up for the device.
        let slot = app.assign_slot(dev).unwrap();
        assert!(slot >= 1);
        assert_eq!(app.assign_slot(&dev.to_ascii_uppercase()), Some(slot), "same device, same slot");
        let treble = presets::builtin("Treble").unwrap();
        app.publish(slot, &treble);
        assert_eq!(engine.slot_for(dev), slot);
        assert_eq!(engine.read_now(slot).unwrap().0, treble);
        app.release_slots_except(&[]);
        assert_eq!(engine.slot_for(dev), 0);

        // Feedback: claim once, find again.
        let i = engine.claim_feedback("{abc}").unwrap();
        assert_eq!(engine.claim_feedback("{ABC}"), Some(i));
        assert_eq!(app.find_feedback("{abc}"), Some(i));
        engine.feedback(i).unwrap().peak_milli.fetch_max(750, Ordering::Relaxed);
        assert_eq!(app.feedback(i).unwrap().peak_milli.swap(0, Ordering::Relaxed), 750);

        // Reopening as the app while the engine has it mapped works (no resize).
        let app2 = LiveFile::open(true).unwrap();
        assert!(app2.is_valid());
        drop(app2);

        // Settings survive closing everything: they're in the file.
        app.publish(0, &bass);
        app.flush();
        drop(engine);
        drop(app);
        let reopened = LiveFile::open(false).unwrap();
        assert_eq!(reopened.read_now(0).unwrap().0, bass);
        drop(reopened);

        // A file with a foreign header is reset by the app, ignored by the engine.
        std::fs::write(&path, vec![7u8; FILE_SIZE]).unwrap();
        let engine = LiveFile::open(false).unwrap();
        assert!(!engine.is_valid());
        let mut last = u32::MAX;
        assert!(!engine.read_if_changed(0, &mut last, &mut wire));
        drop(engine);
        let app = LiveFile::open(true).unwrap();
        assert!(app.is_valid());
        drop(app);

        std::env::remove_var("MOTIONEQ_LIVE_FILE");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn concurrent_reader_never_sees_torn_settings() {
        // Writer and reader on separate threads, sharing one mapping.
        let path = temp_file("race");
        let file = {
            // Open via the explicit path without touching the env var.
            let wide = HSTRING::from(path.as_os_str());
            unsafe {
                let h = CreateFileW(
                    &wide,
                    (GENERIC_READ | GENERIC_WRITE).0,
                    FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                    None,
                    OPEN_ALWAYS,
                    FILE_ATTRIBUTE_NORMAL,
                    None,
                )
                .unwrap();
                SetFilePointerEx(h, FILE_SIZE as i64, None, FILE_BEGIN).unwrap();
                SetEndOfFile(h).unwrap();
                let m = CreateFileMappingW(h, None, PAGE_READWRITE, 0, FILE_SIZE as u32, PCWSTR::null()).unwrap();
                let v = MapViewOfFile(m, FILE_MAP_READ | FILE_MAP_WRITE, 0, 0, FILE_SIZE);
                LiveFile { view: v.Value as *mut Shared, mapping: m, file: h, writable: true }
            }
        };
        file.initialise_if_needed();
        let live = std::sync::Arc::new(file);

        // Every published setting has all gains equal to its preamp, so a
        // torn copy would show mixed values.
        let writer = {
            let live = live.clone();
            std::thread::spawn(move || {
                for n in 0..20_000 {
                    let v = (n % 100) as f32 * 0.1;
                    let mut s = Settings::FLAT;
                    s.preamp_db = v;
                    for _ in 0..MAX_FILTERS {
                        s.push(FilterParams::peak(1000.0, v, 1.0));
                    }
                    live.publish(0, &s);
                }
            })
        };
        let mut last = u32::MAX;
        let mut wire = WireSettings::from_settings(&Settings::FLAT);
        let mut reads = 0;
        while !writer.is_finished() {
            if live.read_if_changed(0, &mut last, &mut wire) {
                reads += 1;
                let p = wire.preamp_db;
                for f in &wire.filters[..wire.filter_count as usize] {
                    assert_eq!(f.gain_db, p, "torn read");
                }
            }
        }
        writer.join().unwrap();
        assert!(reads > 0);
        drop(live);
        let _ = std::fs::remove_file(&path);
    }
}
