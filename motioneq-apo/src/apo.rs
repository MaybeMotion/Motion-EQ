//! The APO object itself.
//!
//! Threading: the audio engine calls `APOProcess` on its real-time thread
//! and everything else on other threads. Configuration lives behind a
//! `Mutex` that `APOProcess` never touches; the few values the real-time
//! path needs are atomics written in `LockForProcess`.

use crate::{guard, log};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard};
use windows::Win32::Foundation::{CloseHandle, E_INVALIDARG, E_OUTOFMEMORY, E_POINTER, HANDLE};
use windows::Win32::Media::Audio::Apo::*;
use windows::Win32::Media::Audio::PKEY_AudioEndpoint_GUID;
use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PropVariantToStringAlloc};
use windows::Win32::System::Com::{CoTaskMemAlloc, CoTaskMemFree};
use windows::Win32::System::Threading::CreateEventW;
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows_core::{implement, Interface, Ref, Result, GUID, HSTRING};

/// The APO's COM class ID.
pub const CLSID: GUID = GUID::from_u128(motioneq_ipc::APO_CLSID_U128);

/// KSDATAFORMAT_SUBTYPE_IEEE_FLOAT.
const IEEE_FLOAT: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);

#[derive(Default)]
struct Config {
    initialized: bool,
    endpoint: String,
    /// Raw handle of the "engine running" marker event (0 = none).
    marker: isize,
}

#[implement(IAudioProcessingObject, IAudioProcessingObjectRT, IAudioProcessingObjectConfiguration, IAudioSystemEffects)]
pub struct Apo {
    config: Mutex<Config>,
    locked: AtomicBool,
    bytes_per_frame: AtomicU32,
    max_frames: AtomicU32,
    channels: AtomicU32,
}

/// How many instances to announce in the Event Log (the engine may create
/// several per stream).
static ANNOUNCE: AtomicU32 = AtomicU32::new(3);

impl Apo {
    pub fn new() -> Self {
        if log::take_one(&ANNOUNCE) {
            log::event(&format!(
                "instance created in {} (account: {}, DLL {}.{})",
                std::env::current_exe()
                    .ok()
                    .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                    .unwrap_or_else(|| "?".into()),
                log::account(),
                motioneq_ipc::APO_MAJOR_VERSION,
                motioneq_ipc::APO_MINOR_VERSION
            ));
        }
        Apo {
            config: Mutex::new(Config::default()),
            locked: AtomicBool::new(false),
            bytes_per_frame: AtomicU32::new(0),
            max_frames: AtomicU32::new(0),
            channels: AtomicU32::new(0),
        }
    }

    fn config(&self) -> MutexGuard<'_, Config> {
        self.config.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The real-time copy. No allocation, locks, I/O or logging.
    ///
    /// # Safety
    /// Pointers come from the audio engine; each one is null-checked.
    unsafe fn pass_through(
        &self,
        num_in: u32,
        inputs: *const *const APO_CONNECTION_PROPERTY,
        num_out: u32,
        outputs: *mut *mut APO_CONNECTION_PROPERTY,
    ) {
        if !self.locked.load(Ordering::Acquire) || num_in < 1 || num_out < 1 || inputs.is_null() || outputs.is_null() {
            return;
        }
        let (ip, op) = unsafe { (*inputs, *outputs) };
        if ip.is_null() || op.is_null() {
            return;
        }
        let (input, output) = unsafe { (&*ip, &mut *op) };
        let frames = input.u32ValidFrameCount.min(self.max_frames.load(Ordering::Relaxed));
        let bytes = frames as usize * self.bytes_per_frame.load(Ordering::Relaxed) as usize;
        let src = input.pBuffer as *const u8;
        let dst = output.pBuffer as *mut u8;
        if src.is_null() || dst.is_null() {
            return;
        }
        unsafe {
            if input.u32BufferFlags == BUFFER_SILENT {
                ptr::write_bytes(dst, 0, bytes);
            } else if src != dst as *const u8 {
                ptr::copy(src, dst, bytes);
            }
        }
        output.u32ValidFrameCount = frames;
        output.u32BufferFlags = input.u32BufferFlags;
    }
}

impl Drop for Apo {
    fn drop(&mut self) {
        let cfg = self.config.get_mut().unwrap_or_else(|e| e.into_inner());
        close_marker(&mut cfg.marker);
    }
}

impl IAudioProcessingObject_Impl for Apo_Impl {
    fn Reset(&self) -> Result<()> {
        Ok(())
    }

    fn GetLatency(&self) -> Result<i64> {
        Ok(0)
    }

    fn GetRegistrationProperties(&self) -> Result<*mut APO_REG_PROPERTIES> {
        guard::result(|| unsafe {
            let p = CoTaskMemAlloc(std::mem::size_of::<APO_REG_PROPERTIES>()) as *mut APO_REG_PROPERTIES;
            if p.is_null() {
                return Err(E_OUTOFMEMORY.into());
            }
            p.write(registration());
            Ok(p)
        })
    }

    fn Initialize(&self, size: u32, data: *const u8) -> Result<()> {
        guard::result(|| unsafe {
            let size = size as usize;
            if data.is_null() || size < std::mem::size_of::<APOInitBaseStruct>() {
                return Err(E_INVALIDARG.into());
            }
            let base = &*(data as *const APOInitBaseStruct);
            if base.clsid != CLSID {
                return Err(APOERR_INVALID_APO_CLSID.into());
            }
            let mut cfg = self.config();
            if cfg.initialized {
                return Err(APOERR_ALREADY_INITIALIZED.into());
            }

            let mut kind = "base";
            let mut discovery = false;
            let mut store: Option<&IPropertyStore> = None;
            if size >= std::mem::size_of::<APOInitSystemEffects2>() {
                let init = &*(data as *const APOInitSystemEffects2);
                kind = "system effects 2";
                discovery = init.InitializeForDiscoveryOnly.as_bool();
                store = (*init.pAPOEndpointProperties).as_ref();
            } else if size >= std::mem::size_of::<APOInitSystemEffects>() {
                let init = &*(data as *const APOInitSystemEffects);
                kind = "system effects";
                store = (*init.pAPOEndpointProperties).as_ref();
            }
            cfg.endpoint = store.and_then(read_endpoint).unwrap_or_else(|| "unknown".into());
            cfg.initialized = true;
            log::event(&format!(
                "Initialize ({kind}{}) for endpoint {}",
                if discovery { ", discovery only" } else { "" },
                cfg.endpoint
            ));
            Ok(())
        })
    }

    fn IsInputFormatSupported(&self, opposite: Ref<IAudioMediaType>, requested: Ref<IAudioMediaType>) -> Result<IAudioMediaType> {
        guard::result(|| check_format(opposite, requested))
    }

    fn IsOutputFormatSupported(&self, opposite: Ref<IAudioMediaType>, requested: Ref<IAudioMediaType>) -> Result<IAudioMediaType> {
        guard::result(|| check_format(opposite, requested))
    }

    fn GetInputChannelCount(&self) -> Result<u32> {
        Ok(self.channels.load(Ordering::Relaxed))
    }
}

impl IAudioProcessingObjectConfiguration_Impl for Apo_Impl {
    fn LockForProcess(
        &self,
        num_in: u32,
        inputs: *const *const APO_CONNECTION_DESCRIPTOR,
        num_out: u32,
        outputs: *const *const APO_CONNECTION_DESCRIPTOR,
    ) -> Result<()> {
        guard::result(|| unsafe {
            let mut cfg = self.config();
            if self.locked.load(Ordering::Acquire) {
                return Err(APOERR_APO_LOCKED.into());
            }
            if num_in != 1 || num_out != 1 || inputs.is_null() || outputs.is_null() {
                return Err(APOERR_NUM_CONNECTIONS_INVALID.into());
            }
            let (ip, op) = (*inputs, *outputs);
            if ip.is_null() || op.is_null() {
                return Err(E_POINTER.into());
            }
            let (input, output) = (&*ip, &*op);
            let fin = uncompressed((*input.pFormat).as_ref().ok_or(E_POINTER)?)?;
            let fout = uncompressed((*output.pFormat).as_ref().ok_or(E_POINTER)?)?;
            if !same_layout(&fin, &fout) {
                return Err(APOERR_INVALID_CONNECTION_FORMAT.into());
            }

            self.channels.store(fin.dwSamplesPerFrame, Ordering::Relaxed);
            self.bytes_per_frame
                .store(fin.dwSamplesPerFrame * fin.dwBytesPerSampleContainer, Ordering::Relaxed);
            self.max_frames
                .store(input.u32MaxFrameCount.min(output.u32MaxFrameCount), Ordering::Relaxed);
            let mut marker_note = String::new();
            if cfg.marker == 0 {
                let (handle, note) = open_marker(&cfg.endpoint);
                cfg.marker = handle;
                if handle == 0 {
                    log::warn(&format!("couldn't create the engine marker: {note}"));
                }
                marker_note = note;
            }
            self.locked.store(true, Ordering::Release);

            log::event(&format!(
                "LockForProcess: {} Hz, {} ch, {}-bit {}, up to {} frames, buffers {}; marker: {marker_note}",
                fin.fFramesPerSecond,
                fin.dwSamplesPerFrame,
                fin.dwValidBitsPerSample,
                if fin.guidFormatType == IEEE_FLOAT { "float" } else { "PCM" },
                input.u32MaxFrameCount.min(output.u32MaxFrameCount),
                if input.pBuffer == output.pBuffer { "in place" } else { "separate" },
            ));
            Ok(())
        })
    }

    fn UnlockForProcess(&self) -> Result<()> {
        guard::result(|| {
            let mut cfg = self.config();
            if !self.locked.swap(false, Ordering::AcqRel) {
                return Err(APOERR_ALREADY_UNLOCKED.into());
            }
            close_marker(&mut cfg.marker);
            log::line("UnlockForProcess");
            Ok(())
        })
    }
}

impl IAudioProcessingObjectRT_Impl for Apo_Impl {
    fn APOProcess(
        &self,
        num_in: u32,
        inputs: *const *const APO_CONNECTION_PROPERTY,
        num_out: u32,
        outputs: *mut *mut APO_CONNECTION_PROPERTY,
    ) {
        guard::value((), || unsafe { self.pass_through(num_in, inputs, num_out, outputs) });
    }

    fn CalcInputFrames(&self, output_frames: u32) -> u32 {
        output_frames
    }

    fn CalcOutputFrames(&self, input_frames: u32) -> u32 {
        input_frames
    }
}

impl IAudioSystemEffects_Impl for Apo_Impl {}

/// What the audio engine is told about this APO.
fn registration() -> APO_REG_PROPERTIES {
    // SAFETY: plain-old-data struct; every field is valid when zeroed.
    let mut r: APO_REG_PROPERTIES = unsafe { std::mem::zeroed() };
    r.clsid = CLSID;
    r.Flags = APO_FLAG_DEFAULT;
    copy_wide(&mut r.szFriendlyName, motioneq_ipc::APO_FRIENDLY_NAME);
    copy_wide(&mut r.szCopyrightInfo, motioneq_ipc::APO_COPYRIGHT);
    r.u32MajorVersion = motioneq_ipc::APO_MAJOR_VERSION;
    r.u32MinorVersion = motioneq_ipc::APO_MINOR_VERSION;
    r.u32MinInputConnections = 1;
    r.u32MaxInputConnections = 1;
    r.u32MinOutputConnections = 1;
    r.u32MaxOutputConnections = 1;
    r.u32MaxInstances = u32::MAX;
    r.u32NumAPOInterfaces = 1;
    r.iidAPOInterfaceList[0] = IAudioProcessingObject::IID;
    r
}

fn copy_wide(dst: &mut [u16], text: &str) {
    let room = dst.len().saturating_sub(1); // keep the terminating zero
    for (d, c) in dst.iter_mut().take(room).zip(text.encode_utf16()) {
        *d = c;
    }
}

/// Reads the endpoint's GUID ("{...}") from its property store.
fn read_endpoint(store: &IPropertyStore) -> Option<String> {
    unsafe {
        let mut value = store.GetValue(&PKEY_AudioEndpoint_GUID).ok()?;
        let text = PropVariantToStringAlloc(&value).ok();
        let _ = PropVariantClear(&mut value);
        let text = text?;
        let s = text.to_string().ok();
        CoTaskMemFree(Some(text.0 as *const _));
        s.map(|s| s.to_ascii_lowercase())
    }
}

fn uncompressed(t: &IAudioMediaType) -> Result<UNCOMPRESSEDAUDIOFORMAT> {
    let mut f = UNCOMPRESSEDAUDIOFORMAT::default();
    unsafe {
        if t.IsCompressedFormat()?.as_bool() {
            return Err(APOERR_FORMAT_NOT_SUPPORTED.into());
        }
        t.GetUncompressedAudioFormat(&mut f)?;
    }
    if f.dwSamplesPerFrame == 0 || f.dwBytesPerSampleContainer == 0 || f.fFramesPerSecond <= 0.0 {
        return Err(APOERR_FORMAT_NOT_SUPPORTED.into());
    }
    Ok(f)
}

fn same_layout(a: &UNCOMPRESSEDAUDIOFORMAT, b: &UNCOMPRESSEDAUDIOFORMAT) -> bool {
    a.guidFormatType == b.guidFormatType
        && a.dwSamplesPerFrame == b.dwSamplesPerFrame
        && a.dwBytesPerSampleContainer == b.dwBytesPerSampleContainer
        && a.dwValidBitsPerSample == b.dwValidBitsPerSample
        && a.fFramesPerSecond == b.fFramesPerSecond
}

/// Pass-through works for any uncompressed format, as long as input and
/// output match (rejecting formats needlessly counts towards Windows'
/// "10 failures and enhancements get switched off" rule).
fn check_format(opposite: Ref<IAudioMediaType>, requested: Ref<IAudioMediaType>) -> Result<IAudioMediaType> {
    let req = requested.ok()?;
    let rf = uncompressed(req)?;
    if let Some(opp) = opposite.as_ref() {
        if !same_layout(&rf, &uncompressed(opp)?) {
            return Err(APOERR_FORMAT_NOT_SUPPORTED.into());
        }
    }
    Ok(req.clone())
}

/// Creates the marker the installer's status check looks for. Global needs
/// SeCreateGlobalPrivilege, which the audio engine has; the self-test (a
/// normal user process) falls back to the session-local namespace.
fn open_marker(endpoint: &str) -> (isize, String) {
    let mut notes = Vec::new();
    for global in [true, false] {
        let name = motioneq_ipc::active_marker_name(global, endpoint);
        match unsafe { CreateEventW(None, true, false, &HSTRING::from(name.as_str())) } {
            Ok(h) => {
                notes.push(format!("created {name}"));
                return (h.0 as isize, notes.join("; "));
            }
            Err(e) => notes.push(format!("{name} failed ({e})")),
        }
    }
    (0, notes.join("; "))
}

fn close_marker(marker: &mut isize) {
    if *marker != 0 {
        unsafe {
            let _ = CloseHandle(HANDLE(*marker as *mut _));
        }
        *marker = 0;
    }
}
