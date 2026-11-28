# MotionEQ

A system-wide equaliser for Windows 10/11, part of the Motion suite. It has its
own audio engine written in Rust: no Equalizer APO, Peace or virtual cables.

## Workspace

| Crate | What it is | Stage |
|---|---|---|
| `motioneq-dsp` | Pure Rust DSP: filters, smooth ramps, limiter, frequency response, `motioneq-wav` test tool | 1 ✅ |
| `motioneq-apo` | COM DLL that runs the EQ inside the Windows audio engine (aggregatable COM object) | 2 ✅ / 3 ✅ |
| `motioneq-ipc` | Shared IDs and paths; the live settings file (memory-mapped, lock-free seqlock, engine feedback); device/engine status | 2 ✅ / 4 ✅ |
| `motioneq` | The desktop app, `MotionEQ.exe` (uses `..\MotionShared` for the suite look) | 4 ✅ / 5–6 |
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

## The app (Stage 4)

`target\release\MotionEQ.exe` (no admin needed). Graphic EQ (10 or 31 bands)
over the live response curve, preamp with Auto and clipping protection, EQ
on/off, live status and output meter, themes shared with the Motion suite.
Changes reach the engine within one audio block through
`C:\ProgramData\MotionEQ\engine\live.bin`, which also keeps them when the
app is closed. Settings: `%APPDATA%\Motion\MotionEQ\settings.toml`.
`MotionEQ.exe --settings` opens the Settings page.

Graphic EQ accuracy: the filters' gains are solved so the combined curve
passes through the sliders (regularised least squares, see
`motioneq-dsp/src/graphic.rs`).

### Parametric EQ and importing (Stage 5)

The **Parametric EQ** tab holds up to 32 filters (peak, low/high shelf,
low/high pass, notch) on an interactive graph: drag a point (frequency and
gain; for low/high pass, height sets the resonance Q), scroll over it for Q,
double-click empty space to add, right-click for type/on-off/delete, Delete
key removes. The editor below takes exact values.

**Import** reads Equalizer APO text, which is what Peace imports and what
AutoEQ publishes: `ParametricEQ.txt`, `FixedBandEQ.txt` and `GraphicEQ.txt`
(the last becomes 31-band graphic settings). Ways in: the Import button,
dragging the file onto the window, copying the text and pressing **Ctrl+V**
in MotionEQ, or `MotionEQ.exe --import "file.txt"`. Every import (and Reset)
can be undone from the notice that appears. Lines MotionEQ can't use
(convolution, channel routing, delays) are listed, never dropped silently.

## Engine preset file (Stage 3, now a fallback)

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
