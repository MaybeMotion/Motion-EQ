# MotionEQ: safety and recovery

MotionEQ's engine runs inside the Windows audio engine (`audiodg.exe`). It is
built to fail safe: it passes audio through untouched on any error, and
Windows itself switches effects off on a device after 10 failed loads. Still,
keep these steps handy.

## Before installing: make a restore point

In an **administrator** PowerShell:

```powershell
Checkpoint-Computer -Description "Before MotionEQ" -RestorePointType MODIFY_SETTINGS
```

If it warns that a restore point was already made in the last 24 hours, that
one is fine to use. If System Protection is off, press Win+R, run
`SystemPropertiesProtection`, select drive C:, click **Configure**, turn
protection on, then **Create**.

## If sound stops working

Try these in order. Each one is enough on its own.

0. **Check Windows Audio is running.** If MotionEQ shows "No playback
   device", the Windows Audio service may simply be stopped. In an
   administrator PowerShell:
   ```powershell
   Start-Service Audiosrv
   ```
   (Before 2026-11-28 the installer's audio restart could leave it stopped
   when the Windows MIDI Service was running; that is fixed.)
1. **Uninstall with MotionEQ** (administrator PowerShell, in the folder that
   has `motioneq-installer.exe`):
   ```powershell
   .\motioneq-installer.exe uninstall --all
   ```
2. **Turn effects off for the device**: Settings > System > Sound > click
   the device > **Audio enhancements: Off**. This stops every effect on that
   device, MotionEQ included. Turn it back to *Device Default Effects*
   later.
3. **Emergency restore file**: double-click
   `C:\ProgramData\MotionEQ\backup\MotionEQ-Emergency-Restore.reg`, accept
   the prompts, then restart Windows. It puts every device's effect settings
   back exactly as they were and unregisters MotionEQ. You don't need
   MotionEQ for this, and it works in Safe Mode.
4. **Safe Mode**: Settings > System > Recovery > Advanced startup >
   **Restart now** > Troubleshoot > Advanced options > Startup Settings >
   Restart > press **4**. Then do step 3. If even that fails, open
   `regedit`, go to
   `HKEY_LOCAL_MACHINE\SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Render\{device-guid}\FxProperties`
   and delete the value `{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},7`. Only do
   this on a device where its data is `{A79D7325-26C8-4EE9-9055-41A977AF1180}`
   (MotionEQ).
5. **System Restore**: boot to Advanced startup as above > Troubleshoot >
   Advanced options > **System Restore**, and pick "Before MotionEQ".

## What MotionEQ changes

| What | Where | Undone by |
|---|---|---|
| Engine DLL | `C:\Program Files\MotionEQ\MotionEQ.Apo.dll` | uninstall (deleted, or at the next restart if it's still loaded) |
| COM + APO registration | `HKLM\SOFTWARE\Classes\CLSID\{A79D7325-…}` and `HKLM\SOFTWARE\Classes\AudioEngine\AudioProcessingObjects\{A79D7325-…}` | uninstall, or the emergency file |
| One value per chosen device | `…\Render\{device}\FxProperties`, value `{d04e05a6-…},7` (the endpoint-effect slot: when empty, or with `--replace` when it held another effect such as Equalizer APO) | uninstall restores the original (Equalizer APO comes back exactly), or the emergency file |
| Backups, log, install record | `C:\ProgramData\MotionEQ\` | kept after uninstall (backups move to `backup\history`) |

MotionEQ never takes ownership of, or changes permissions on, system
registry keys: Administrators can already set these values. It only grants
the audio engine's account (LOCAL SERVICE) write access to
`C:\ProgramData\MotionEQ\logs` so the engine can write its diagnostic log.

## Windows settings and signing

* **No Windows setting has to change for MotionEQ on this PC.** It does not
  turn on test signing, change Secure Boot, or touch Equalizer APO.
* `DisableProtectedAudioDG = 1` is **already set** on this PC (under
  `HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Audio`). MotionEQ didn't
  set it; Equalizer APO's installer usually does. With it, the audio engine
  runs unprotected and loads unsigned effects like Equalizer APO and
  MotionEQ. Microsoft calls it a test key. If it's ever removed, unsigned
  effects may fail to load while protected (DRM) content plays, and Windows
  may then switch enhancements off for that device. `motioneq-installer
  status` always shows whether it's set. To undo it yourself: delete that
  value and restart Windows (Equalizer APO may then stop working too).
* MotionEQ's DLL has no manifest and links only to DLLs that ship with
  Windows, as Microsoft's guidance requires.
