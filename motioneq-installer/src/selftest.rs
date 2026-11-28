//! Loads the APO DLL into this (ordinary) process and drives it the way the
//! audio engine does: class factory, interfaces, Initialize, format checks,
//! LockForProcess, APOProcess, UnlockForProcess. Nothing is registered and
//! system audio is not touched. `install` refuses to continue if this fails.

use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::path::Path;
use std::time::Instant;
use std::sync::atomic::{AtomicU32, Ordering};
use windows::Win32::Foundation::{CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_NOINTERFACE, FreeLibrary, S_OK};
use windows_core::{IUnknown, IUnknown_Vtbl};
use windows::Win32::Media::Audio::Apo::*;
use windows::Win32::Media::Audio::WAVEFORMATEX;
use windows::Win32::System::Com::{CoTaskMemFree, IClassFactory};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows_core::{implement, Interface, Ref, Result, BOOL, GUID, HRESULT, HSTRING};

type GetClassObject = unsafe extern "system" fn(*const GUID, *const GUID, *mut *mut c_void) -> HRESULT;

const CLSID: GUID = GUID::from_u128(motioneq_ipc::APO_CLSID_U128);
const IEEE_FLOAT: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);

/// A stand-in for the audio engine's format object.
#[implement(IAudioMediaType)]
struct TestFormat {
    format: UNCOMPRESSEDAUDIOFORMAT,
    wave: WAVEFORMATEX,
}

/// KSDATAFORMAT_SUBTYPE_PCM.
const PCM: GUID = GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71);

impl TestFormat {
    /// 32-bit float, as the Windows audio engine normally uses.
    fn new(channels: u32, rate: f32) -> IAudioMediaType {
        Self::with(IEEE_FLOAT, 4, 32, channels, rate)
    }

    /// 16-bit integer PCM (the EQ must pass this through untouched).
    fn pcm16(channels: u32, rate: f32) -> IAudioMediaType {
        Self::with(PCM, 2, 16, channels, rate)
    }

    fn with(kind: GUID, bytes: u32, bits: u32, channels: u32, rate: f32) -> IAudioMediaType {
        let wave = WAVEFORMATEX {
            wFormatTag: if kind == IEEE_FLOAT { 3 } else { 1 },
            nChannels: channels as u16,
            nSamplesPerSec: rate as u32,
            nAvgBytesPerSec: rate as u32 * channels * bytes,
            nBlockAlign: (channels * bytes) as u16,
            wBitsPerSample: bits as u16,
            cbSize: 0,
        };
        TestFormat {
            format: UNCOMPRESSEDAUDIOFORMAT {
                guidFormatType: kind,
                dwSamplesPerFrame: channels,
                dwBytesPerSampleContainer: bytes,
                dwValidBitsPerSample: bits,
                fFramesPerSecond: rate,
                dwChannelMask: 3,
            },
            wave,
        }
        .into()
    }
}

impl IAudioMediaType_Impl for TestFormat_Impl {
    fn IsCompressedFormat(&self) -> Result<BOOL> {
        Ok(false.into())
    }
    fn IsEqual(&self, _other: Ref<IAudioMediaType>) -> Result<u32> {
        Ok(0)
    }
    fn GetAudioFormat(&self) -> *mut WAVEFORMATEX {
        &self.wave as *const _ as *mut _
    }
    fn GetUncompressedAudioFormat(&self, out: *mut UNCOMPRESSEDAUDIOFORMAT) -> Result<()> {
        unsafe { out.write(self.format) };
        Ok(())
    }
}

/// The raw bytes of an init structure, as the audio engine passes them.
fn as_bytes<T>(value: &T) -> &[u8] {
    unsafe { std::slice::from_raw_parts(value as *const T as *const u8, std::mem::size_of::<T>()) }
}

struct Report {
    failures: usize,
}

impl Report {
    fn check(&mut self, ok: bool, what: &str) {
        println!("  [{}] {what}", if ok { "ok" } else { "FAIL" });
        if !ok {
            self.failures += 1;
        }
    }
}

pub fn run(dll: &Path) -> bool {
    println!("Self-test of {}", dll.display());
    let mut r = Report { failures: 0 };
    // Send the engine's diagnostics to a scratch file (and not to the
    // Windows Event Log) while testing.
    let log = std::env::temp_dir().join("motioneq-selftest.log");
    let _ = std::fs::remove_file(&log);
    std::env::set_var("MOTIONEQ_APO_LOG", &log);
    // The interface checks expect bit-exact output; the EQ checks pick their
    // own presets. The real live settings file is never touched: tests point
    // the engine at a scratch path (missing, unless the live test makes it).
    std::env::set_var("MOTIONEQ_APO_PRESET", "Flat");
    let live = std::env::temp_dir().join("motioneq-selftest-live.bin");
    let _ = std::fs::remove_file(&live);
    std::env::set_var("MOTIONEQ_LIVE_FILE", &live);
    match unsafe { exercise(dll, &mut r) } {
        Ok(()) => {
            let text = std::fs::read_to_string(&log).unwrap_or_default();
            r.check(
                text.contains("instance created") && text.contains("Initialize") && text.contains("LockForProcess"),
                "writes its diagnostic log",
            );
        }
        Err(e) => r.check(false, &format!("stopped early: {e}")),
    }
    std::env::remove_var("MOTIONEQ_APO_LOG");
    std::env::remove_var("MOTIONEQ_APO_PRESET");
    std::env::remove_var("MOTIONEQ_LIVE_FILE");
    let _ = std::fs::remove_file(&live);
    if r.failures == 0 {
        println!("Self-test passed.");
    } else {
        println!("Self-test FAILED ({} problem(s)). Nothing was installed.", r.failures);
    }
    r.failures == 0
}

unsafe fn exercise(dll: &Path, r: &mut Report) -> std::result::Result<(), String> {
    let module = unsafe { LoadLibraryW(&HSTRING::from(dll.as_os_str())) }.map_err(|e| format!("can't load the DLL: {e}"))?;
    let result = unsafe { exercise_loaded(module, r) };
    // The DLL says it can never be unloaded, but this process exits soon
    // anyway; FreeLibrary just drops our reference.
    unsafe {
        let _ = FreeLibrary(module);
    }
    result
}

unsafe fn exercise_loaded(module: windows::Win32::Foundation::HMODULE, r: &mut Report) -> std::result::Result<(), String> {
    let proc = unsafe { GetProcAddress(module, windows_core::s!("DllGetClassObject")) };
    r.check(proc.is_some(), "exports DllGetClassObject");
    r.check(
        unsafe { GetProcAddress(module, windows_core::s!("DllCanUnloadNow")) }.is_some(),
        "exports DllCanUnloadNow",
    );
    let get: GetClassObject = unsafe { std::mem::transmute(proc.ok_or("no DllGetClassObject")?) };

    // Wrong class ID is refused.
    let mut p: *mut c_void = std::ptr::null_mut();
    let wrong = GUID::from_u128(0x1234);
    let hr = unsafe { get(&wrong, &IClassFactory::IID, &mut p) };
    r.check(hr == CLASS_E_CLASSNOTAVAILABLE && p.is_null(), "refuses an unknown class ID");

    let hr = unsafe { get(&CLSID, &IClassFactory::IID, &mut p) };
    r.check(hr.is_ok() && !p.is_null(), "hands out its class factory");
    hr.ok().map_err(|e| e.to_string())?;
    let factory = unsafe { IClassFactory::from_raw(p) };

    let apo: IAudioProcessingObject = unsafe { factory.CreateInstance(None) }.map_err(|e| format!("CreateInstance: {e}"))?;
    r.check(true, "creates an APO instance");
    let rt: IAudioProcessingObjectRT = apo.cast().map_err(|e| e.to_string())?;
    let config: IAudioProcessingObjectConfiguration = apo.cast().map_err(|e| e.to_string())?;
    r.check(apo.cast::<IAudioSystemEffects>().is_ok(), "is a system-effects APO (IAudioSystemEffects)");
    r.check(apo.cast::<IAudioProcessingObjectVBR>().is_err(), "does not expose IAudioProcessingObjectVBR");

    unsafe {
        let props = apo.GetRegistrationProperties().map_err(|e| e.to_string())?;
        let name = String::from_utf16_lossy(&(*props).szFriendlyName);
        r.check(
            (*props).clsid == CLSID && name.trim_end_matches('\0') == motioneq_ipc::APO_FRIENDLY_NAME,
            "reports its registration properties",
        );
        CoTaskMemFree(Some(props as *const _));

        let latency = apo.GetLatency().map_err(|e| e.to_string())?;
        r.check(latency == 0, "adds no latency");

        // Initialize as the audio engine does (Windows 10+ structure).
        let mut init = APOInitSystemEffects2::default();
        init.APOInit.cbSize = std::mem::size_of::<APOInitSystemEffects2>() as u32;
        init.APOInit.clsid = CLSID;
        let res = apo.Initialize(as_bytes(&init));
        r.check(res.is_ok(), "accepts Initialize");
        let again = apo.Initialize(as_bytes(&init));
        r.check(again.err().map(|e| e.code()) == Some(APOERR_ALREADY_INITIALIZED), "refuses a second Initialize");

        // Formats.
        let stereo = TestFormat::new(2, 48000.0);
        let mono = TestFormat::new(1, 48000.0);
        let same = apo.IsInputFormatSupported(&stereo, &stereo);
        r.check(same.is_ok(), "accepts float stereo 48 kHz");
        r.check(apo.IsOutputFormatSupported(&mono, &stereo).is_err(), "refuses mismatched input/output formats");
        r.check(apo.IsInputFormatSupported(None, &TestFormat::new(8, 192000.0)).is_ok(), "accepts 7.1 at 192 kHz");

        // Lock with separate input and output buffers.
        const FRAMES: usize = 480;
        let mut input: Vec<f32> = (0..FRAMES * 2).map(|i| ((i as f32) * 0.37).sin() * 0.5).collect();
        let mut output = vec![0f32; FRAMES * 2];
        let desc = |buf: *mut f32, fmt: &IAudioMediaType| APO_CONNECTION_DESCRIPTOR {
            Type: APO_CONNECTION_BUFFER_TYPE_EXTERNAL,
            pBuffer: buf as usize,
            u32MaxFrameCount: FRAMES as u32,
            pFormat: ManuallyDrop::new(Some(fmt.clone())),
            u32Signature: 0,
        };
        let mut din = desc(input.as_mut_ptr(), &stereo);
        let mut dout = desc(output.as_mut_ptr(), &stereo);
        let pin: *const APO_CONNECTION_DESCRIPTOR = &din;
        let pout: *const APO_CONNECTION_DESCRIPTOR = &dout;
        let locked = config.LockForProcess(&[pin], &[pout]);
        r.check(locked.is_ok(), "accepts LockForProcess");
        locked.map_err(|e| format!("LockForProcess: {e}"))?;
        r.check(config.LockForProcess(&[pin], &[pout]).is_err(), "refuses a second LockForProcess");
        r.check(
            crate::system::engine_active("unknown"),
            "raises the 'engine running' marker while locked",
        );
        r.check(apo.GetInputChannelCount().map(|c| c == 2).unwrap_or(false), "reports 2 input channels");

        // Process: output must equal input bit for bit.
        let cin = APO_CONNECTION_PROPERTY {
            pBuffer: input.as_ptr() as usize,
            u32ValidFrameCount: FRAMES as u32,
            u32BufferFlags: BUFFER_VALID,
            u32Signature: 0,
        };
        let mut cout = APO_CONNECTION_PROPERTY {
            pBuffer: output.as_mut_ptr() as usize,
            u32ValidFrameCount: 0,
            u32BufferFlags: BUFFER_INVALID,
            u32Signature: 0,
        };
        let pcin: *const APO_CONNECTION_PROPERTY = &cin;
        let mut pcout: *mut APO_CONNECTION_PROPERTY = &mut cout;
        rt.APOProcess(1, &pcin, 1, &mut pcout);
        r.check(
            output == input && cout.u32ValidFrameCount == FRAMES as u32 && cout.u32BufferFlags == BUFFER_VALID,
            "passes audio through untouched (bit-exact)",
        );

        // Silence flag.
        let silent_in = APO_CONNECTION_PROPERTY { u32BufferFlags: BUFFER_SILENT, ..cin };
        let psilent: *const APO_CONNECTION_PROPERTY = &silent_in;
        rt.APOProcess(1, &psilent, 1, &mut pcout);
        r.check(
            output.iter().all(|v| *v == 0.0) && cout.u32BufferFlags == BUFFER_SILENT,
            "passes silence on as silence",
        );

        // In place (same buffer for input and output).
        let before = input.clone();
        let mut inplace = APO_CONNECTION_PROPERTY { ..cin };
        let pin_place: *const APO_CONNECTION_PROPERTY = &inplace;
        let mut pout_place: *mut APO_CONNECTION_PROPERTY = &mut inplace;
        rt.APOProcess(1, &pin_place, 1, &mut pout_place);
        r.check(input == before, "works in place");

        // Oversized frame count is clamped to the locked maximum.
        let big = APO_CONNECTION_PROPERTY { u32ValidFrameCount: 1_000_000, ..cin };
        let pbig: *const APO_CONNECTION_PROPERTY = &big;
        rt.APOProcess(1, &pbig, 1, &mut pcout);
        r.check(cout.u32ValidFrameCount == FRAMES as u32, "never runs past its buffers");

        // Garbage calls must not crash.
        rt.APOProcess(0, std::ptr::null(), 0, std::ptr::null_mut());
        let null_in: *const APO_CONNECTION_PROPERTY = std::ptr::null();
        rt.APOProcess(1, &null_in, 1, &mut pcout);
        r.check(true, "survives null and empty calls");
        r.check(rt.CalcInputFrames(480) == 480 && rt.CalcOutputFrames(441) == 441, "frame counts are 1:1");

        // Speed.
        let runs = 20_000;
        let started = Instant::now();
        for _ in 0..runs {
            rt.APOProcess(1, &pcin, 1, &mut pcout);
        }
        let per_call = started.elapsed().as_secs_f64() / runs as f64;
        println!(
            "  [..] {:.2} µs per 10 ms block ({:.3}% of one core)",
            per_call * 1e6,
            per_call / 0.010 * 100.0
        );

        let unlocked = config.UnlockForProcess();
        r.check(unlocked.is_ok(), "accepts UnlockForProcess");
        r.check(!crate::system::engine_active("unknown"), "drops the marker when unlocked");
        r.check(config.UnlockForProcess().is_err(), "refuses a second UnlockForProcess");
        // After unlock, processing is a no-op rather than a crash.
        rt.APOProcess(1, &pcin, 1, &mut pcout);
        r.check(true, "ignores processing calls while unlocked");

        ManuallyDrop::drop(&mut din.pFormat);
        ManuallyDrop::drop(&mut dout.pFormat);

        // A second instance refuses a wrong class ID in Initialize.
        let other: IAudioProcessingObject = factory.CreateInstance(None).map_err(|e| e.to_string())?;
        let mut bad = init.clone();
        bad.APOInit.clsid = GUID::from_u128(0x5678);
        let res = other.Initialize(as_bytes(&bad));
        r.check(res.err().map(|e| e.code()) == Some(APOERR_INVALID_APO_CLSID), "refuses Initialize for another class ID");
        r.check(other.Initialize(&[]).is_err(), "refuses an empty Initialize");
        std::mem::forget(init); // holds no references; avoid running drop glue on borrowed fields
        std::mem::forget(bad);

        aggregation(&factory, r)?;
        equaliser(&factory, r)?;
        live_control(&factory, r)?;
    }
    Ok(())
}

/// Stage 4: settings published to the live file reach a running stream.
unsafe fn live_control(factory: &IClassFactory, r: &mut Report) -> std::result::Result<(), String> {
    use motioneq_dsp::{presets, response, EqSettings};
    use motioneq_ipc::live::LiveFile;
    unsafe {
        // The app's side: create the (scratch) live file and publish Treble.
        let app = LiveFile::open(true)?;
        let treble = presets::builtin("Treble").ok_or("no Treble preset")?;
        app.publish(0, &treble);

        // A stream starts with whatever is in the live file...
        let s = open_stream(factory, "Bass Boost", &TestFormat::new(2, 48000.0), 480)?;
        let measured = measure_gain(&s, 10000.0, 48000.0, 2);
        let expected = response::total_db(&treble, 10000.0, 48000.0);
        r.check(
            (measured - expected).abs() < 0.1,
            &format!("live: starts with the app's settings ({measured:+.2} dB at 10 kHz)"),
        );

        // ...and follows changes while it plays.
        let mut boosted = EqSettings::with_filters(-6.0, &[motioneq_dsp::FilterParams::peak(1000.0, 6.0, 1.0)]);
        app.publish(0, &boosted);
        let measured = measure_gain(&s, 1000.0, 48000.0, 2);
        r.check((measured - 0.0).abs() < 0.1, &format!("live: applies a change mid-stream ({measured:+.2} dB at 1 kHz)"));
        boosted.bypass = true;
        app.publish(0, &boosted);
        let measured = measure_gain(&s, 1000.0, 48000.0, 2);
        r.check(measured.abs() < 0.01, &format!("live: bypass takes effect ({measured:+.3} dB)"));

        // The engine reports back.
        let fb = app.find_feedback("unknown").and_then(|i| app.feedback(i));
        let beats = fb.map(|f| f.heartbeat.load(std::sync::atomic::Ordering::Relaxed)).unwrap_or(0);
        let rate = fb.map(|f| f.sample_rate.load(std::sync::atomic::Ordering::Relaxed)).unwrap_or(0);
        let peak = fb.map(|f| f.peak_milli.load(std::sync::atomic::Ordering::Relaxed)).unwrap_or(0);
        r.check(beats > 100 && rate == 48000 && peak > 0, &format!("live: engine feedback ({beats} blocks, {rate} Hz, peak {peak}/1000)"));
        let _ = s.config.UnlockForProcess();
        drop(s);
        drop(app);
        std::env::set_var("MOTIONEQ_APO_PRESET", "Flat");
    }
    Ok(())
}

/// An initialised, locked instance plus its interfaces.
struct Stream {
    apo: IAudioProcessingObject,
    rt: IAudioProcessingObjectRT,
    config: IAudioProcessingObjectConfiguration,
}

unsafe fn open_stream(
    factory: &IClassFactory,
    preset: &str,
    format: &IAudioMediaType,
    max_frames: u32,
) -> std::result::Result<Stream, String> {
    unsafe {
        std::env::set_var("MOTIONEQ_APO_PRESET", preset);
        let apo: IAudioProcessingObject = factory.CreateInstance(None).map_err(|e| e.to_string())?;
        let mut init = APOInitSystemEffects2::default();
        init.APOInit.cbSize = std::mem::size_of::<APOInitSystemEffects2>() as u32;
        init.APOInit.clsid = CLSID;
        apo.Initialize(as_bytes(&init)).map_err(|e| format!("Initialize: {e}"))?;
        std::mem::forget(init);
        let rt: IAudioProcessingObjectRT = apo.cast().map_err(|e| e.to_string())?;
        let config: IAudioProcessingObjectConfiguration = apo.cast().map_err(|e| e.to_string())?;
        lock(&config, format, max_frames)?;
        Ok(Stream { apo, rt, config })
    }
}

unsafe fn lock(config: &IAudioProcessingObjectConfiguration, format: &IAudioMediaType, max_frames: u32) -> std::result::Result<(), String> {
    unsafe {
        let desc = || APO_CONNECTION_DESCRIPTOR {
            Type: APO_CONNECTION_BUFFER_TYPE_EXTERNAL,
            pBuffer: 0,
            u32MaxFrameCount: max_frames,
            pFormat: ManuallyDrop::new(Some(format.clone())),
            u32Signature: 0,
        };
        let mut din = desc();
        let mut dout = desc();
        let pin: *const APO_CONNECTION_DESCRIPTOR = &din;
        let pout: *const APO_CONNECTION_DESCRIPTOR = &dout;
        let res = config.LockForProcess(&[pin], &[pout]);
        ManuallyDrop::drop(&mut din.pFormat);
        ManuallyDrop::drop(&mut dout.pFormat);
        res.map_err(|e| format!("LockForProcess: {e}"))
    }
}

/// Runs one block through the engine (separate input and output buffers).
unsafe fn run_block<T>(rt: &IAudioProcessingObjectRT, input: &[T], output: &mut [T], frames: u32) {
    unsafe {
        let cin = APO_CONNECTION_PROPERTY {
            pBuffer: input.as_ptr() as usize,
            u32ValidFrameCount: frames,
            u32BufferFlags: BUFFER_VALID,
            u32Signature: 0,
        };
        let mut cout = APO_CONNECTION_PROPERTY { pBuffer: output.as_mut_ptr() as usize, ..cin };
        let pin: *const APO_CONNECTION_PROPERTY = &cin;
        let mut pout: *mut APO_CONNECTION_PROPERTY = &mut cout;
        rt.APOProcess(1, &pin, 1, &mut pout);
    }
}

/// Plays a sine through a stream and returns its measured gain in dB.
unsafe fn measure_gain(s: &Stream, freq: f64, rate: f64, channels: usize) -> f64 {
    const FRAMES: usize = 480;
    let (mut sum_in, mut sum_out) = (0f64, 0f64);
    let mut input = vec![0f32; FRAMES * channels];
    let mut output = vec![0f32; FRAMES * channels];
    for block in 0..60 {
        for i in 0..FRAMES {
            let t = (block * FRAMES + i) as f64 / rate;
            let v = (0.25 * (2.0 * std::f64::consts::PI * freq * t).sin()) as f32;
            for c in 0..channels {
                input[i * channels + c] = v;
            }
        }
        unsafe { run_block(&s.rt, &input, &mut output, FRAMES as u32) };
        if block >= 30 {
            sum_in += input.iter().map(|v| (*v as f64).powi(2)).sum::<f64>();
            sum_out += output.iter().map(|v| (*v as f64).powi(2)).sum::<f64>();
        }
    }
    10.0 * (sum_out / sum_in.max(1e-30)).log10()
}

/// Stage 3: the EQ running inside the engine.
unsafe fn equaliser(factory: &IClassFactory, r: &mut Report) -> std::result::Result<(), String> {
    use motioneq_dsp::{presets, response};
    unsafe {
        let stereo = TestFormat::new(2, 48000.0);
        let bass = presets::builtin("Bass Boost").ok_or("no Bass Boost preset")?;

        // Gain at low and high frequencies matches the preset's curve.
        let s = open_stream(factory, "Bass Boost", &stereo, 480)?;
        for freq in [60.0, 5000.0] {
            let measured = measure_gain(&s, freq, 48000.0, 2);
            let expected = response::total_db(&bass, freq, 48000.0);
            r.check(
                (measured - expected).abs() < 0.1,
                &format!("EQ: Bass Boost at {freq} Hz is {measured:+.2} dB (curve says {expected:+.2} dB)"),
            );
        }

        // CPU cost of the EQ.
        let input: Vec<f32> = (0..960).map(|i| ((i as f32) * 0.01).sin() * 0.2).collect();
        let mut output = vec![0f32; 960];
        let runs = 20_000;
        let started = Instant::now();
        for _ in 0..runs {
            run_block(&s.rt, &input, &mut output, 480);
        }
        let per_block = started.elapsed().as_secs_f64() / runs as f64;
        println!(
            "  [..] EQ: {:.1} µs per 10 ms stereo block ({:.2}% of one core)",
            per_block * 1e6,
            per_block / 0.010 * 100.0
        );
        r.check(output.iter().all(|v| v.is_finite()), "EQ: output stays finite");

        // Format change on the same instance: 44.1 kHz mono.
        s.config.UnlockForProcess().map_err(|e| e.to_string())?;
        lock(&s.config, &TestFormat::new(1, 44100.0), 480)?;
        let measured = measure_gain(&s, 5000.0, 44100.0, 1);
        let expected = response::total_db(&bass, 5000.0, 44100.0);
        r.check(
            (measured - expected).abs() < 0.1,
            &format!("EQ: follows a format change to 44.1 kHz mono ({measured:+.2} dB)"),
        );
        s.config.UnlockForProcess().map_err(|e| e.to_string())?;
        drop(s);

        // 16-bit PCM can't be equalised: it must pass through untouched.
        let s = open_stream(factory, "Bass Boost", &TestFormat::pcm16(2, 48000.0), 480)?;
        let input: Vec<i16> = (0..960).map(|i| ((i * 37) % 2000) as i16 - 1000).collect();
        let mut output = vec![0i16; 960];
        run_block(&s.rt, &input, &mut output, 480);
        r.check(output == input, "EQ: 16-bit PCM passes through untouched");
        let _ = s.config.UnlockForProcess();
        drop(s);

        // "off" leaves float audio bit-exact.
        let s = open_stream(factory, "off", &stereo, 480)?;
        let input: Vec<f32> = (0..960).map(|i| ((i as f32) * 0.37).sin() * 0.5).collect();
        let mut output = vec![0f32; 960];
        run_block(&s.rt, &input, &mut output, 480);
        r.check(output == input, "EQ: preset 'off' is bit-exact");
        let _ = s.config.UnlockForProcess();
        let _ = &s.apo;
        drop(s);

        std::env::set_var("MOTIONEQ_APO_PRESET", "Flat");
    }
    Ok(())
}

/// A minimal "outer" object, standing in for the Windows audio engine, which
/// creates every APO aggregated.
#[repr(C)]
struct Outer {
    vtbl: &'static IUnknown_Vtbl,
    refs: AtomicU32,
    inner: *mut c_void,
}

static OUTER_VTBL: IUnknown_Vtbl =
    IUnknown_Vtbl { QueryInterface: outer_query_interface, AddRef: outer_add_ref, Release: outer_release };

unsafe extern "system" fn outer_query_interface(this: *mut c_void, iid: *const GUID, ppv: *mut *mut c_void) -> HRESULT {
    unsafe {
        let o = &*(this as *const Outer);
        if *iid == IUnknown::IID {
            *ppv = this;
            outer_add_ref(this);
            return S_OK;
        }
        if o.inner.is_null() {
            *ppv = std::ptr::null_mut();
            return E_NOINTERFACE;
        }
        let vt = &**(o.inner as *const *const IUnknown_Vtbl);
        (vt.QueryInterface)(o.inner, iid, ppv)
    }
}

unsafe extern "system" fn outer_add_ref(this: *mut c_void) -> u32 {
    unsafe { (*(this as *const Outer)).refs.fetch_add(1, Ordering::SeqCst) + 1 }
}

unsafe extern "system" fn outer_release(this: *mut c_void) -> u32 {
    unsafe {
        let left = (*(this as *const Outer)).refs.fetch_sub(1, Ordering::SeqCst) - 1;
        if left == 0 {
            let o = Box::from_raw(this as *mut Outer);
            if !o.inner.is_null() {
                let vt = &**(o.inner as *const *const IUnknown_Vtbl);
                (vt.Release)(o.inner);
            }
        }
        left
    }
}

unsafe fn aggregation(factory: &IClassFactory, r: &mut Report) -> std::result::Result<(), String> {
    unsafe {
        let outer = Box::into_raw(Box::new(Outer { vtbl: &OUTER_VTBL, refs: AtomicU32::new(1), inner: std::ptr::null_mut() }));
        let outer_ptr = outer as *mut c_void;
        let create = Interface::vtable(factory).CreateInstance;

        let mut p: *mut c_void = std::ptr::null_mut();
        let hr = create(factory.as_raw(), outer_ptr, &IAudioProcessingObject::IID, &mut p);
        r.check(hr == CLASS_E_NOAGGREGATION && p.is_null(), "aggregated: refuses anything but IUnknown (COM rule)");

        let hr = create(factory.as_raw(), outer_ptr, &IUnknown::IID, &mut p);
        r.check(hr.is_ok() && !p.is_null(), "aggregated: creates the engine the way Windows does");
        hr.ok().map_err(|e| format!("aggregated CreateInstance: {e}"))?;
        (*outer).inner = p;

        let outer_unknown = IUnknown::from_raw_borrowed(&outer_ptr).ok_or("no outer")?;
        let apo: IAudioProcessingObject = outer_unknown.cast().map_err(|e| e.to_string())?;
        r.check((*outer).refs.load(Ordering::SeqCst) == 2, "aggregated: references go to the outer object");
        let identity: IUnknown = apo.cast().map_err(|e| e.to_string())?;
        r.check(identity.as_raw() == outer_ptr, "aggregated: IUnknown identity is the outer object");
        drop(identity);

        let mut init = APOInitSystemEffects2::default();
        init.APOInit.cbSize = std::mem::size_of::<APOInitSystemEffects2>() as u32;
        init.APOInit.clsid = CLSID;
        r.check(apo.Initialize(as_bytes(&init)).is_ok(), "aggregated: accepts Initialize");
        std::mem::forget(init);
        let stereo = TestFormat::new(2, 48000.0);
        r.check(apo.IsInputFormatSupported(None, &stereo).is_ok(), "aggregated: accepts the format");
        let rt: IAudioProcessingObjectRT = apo.cast().map_err(|e| e.to_string())?;
        let cfg: IAudioProcessingObjectConfiguration = rt.cast().map_err(|e| e.to_string())?;
        r.check(cfg.cast::<IAudioSystemEffects>().is_ok(), "aggregated: every interface reachable from every other");
        r.check(rt.CalcOutputFrames(480) == 480, "aggregated: real-time interface works");
        drop(cfg);
        drop(rt);
        drop(apo);
        r.check((*outer).refs.load(Ordering::SeqCst) == 1, "aggregated: references released back to the outer object");
        outer_release(outer_ptr); // frees the outer, which releases our engine
        r.check(true, "aggregated: torn down cleanly");
    }
    Ok(())
}
