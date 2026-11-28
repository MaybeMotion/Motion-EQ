# MotionEQ

A system-wide equaliser for Windows 10/11, part of the Motion suite. It has its
own audio engine written in Rust: no Equalizer APO, Peace or virtual cables.

## Workspace

| Crate | What it is | Stage |
|---|---|---|
| `motioneq-dsp` | Pure Rust DSP: filters, smooth ramps, limiter, frequency response, `motioneq-wav` test tool | 1 ✅ |
| `motioneq-apo` | COM DLL that runs the DSP inside the Windows audio engine | 2–3 |
| `motioneq-ipc` | Shared memory between the app and the APO | 4 |
| `motioneq` | The desktop app (uses `..\MotionShared` for the suite look) | 4–6 |
| `motioneq-installer` | Registers the APO on chosen devices, backs up and restores their settings | 2 |

## Build and test

```powershell
cargo test -p motioneq-dsp
cargo build -p motioneq-dsp --features cli --release
.\target\release\motioneq-wav.exe --help
```

Example: hear Bass Boost switch on and off every 2 seconds:

```powershell
.\target\release\motioneq-wav.exe "C:\path\song.wav" "$env:USERPROFILE\Desktop\bass-ab.wav" --preset bass-boost --ab 2
```
