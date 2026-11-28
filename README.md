# MotionEQ

A system-wide equaliser for Windows 10/11, part of the Motion suite. It has its
own audio engine written in Rust: no Equalizer APO, Peace or virtual cables.

## Workspace

| Crate | What it is | Stage |
|---|---|---|
| `motioneq-dsp` | Pure Rust DSP: filters, smooth ramps, limiter, frequency response, `motioneq-wav` test tool | 1 ✅ |
| `motioneq-apo` | COM DLL that runs the EQ inside the Windows audio engine (aggregatable COM object) | 2 ✅ / 3 ✅ |
| `motioneq-ipc` | Shared IDs and paths (Stage 2); shared memory between the app and the APO (Stage 4) | 2 ✅ / 4 |
| `motioneq` | The desktop app (uses `..\MotionShared` for the suite look) | 4–6 |
| `motioneq-installer` | Self-test, install/uninstall/repair per device with exact backup and restore | 2 ✅ |

Safety and recovery: [docs/RECOVERY.md](docs/RECOVERY.md).

## Engine install (Stage 2)

```powershell
cargo build --release
.\target\release\motioneq-installer.exe selftest
.\target\release\motioneq-installer.exe list
.\target\release\motioneq-installer.exe install 4 --dry-run
# administrator PowerShell:
.\target\release\motioneq-installer.exe install 4
.\target\release\motioneq-installer.exe uninstall --all
```

## Engine preset (Stage 3)

The engine reads `C:\ProgramData\MotionEQ\engine\preset.txt` each time audio
starts on the device (default: Bass Boost). No admin needed:

```powershell
.\target\release\motioneq-installer.exe preset            # show current + choices
.\target\release\motioneq-installer.exe preset vocal
.\target\release\motioneq-installer.exe preset off        # bypass
```

Diagnostics: `motioneq-installer watch` (admin) shows the engine's live
messages; the log is `C:\ProgramData\MotionEQ\logs\apo.log`.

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
