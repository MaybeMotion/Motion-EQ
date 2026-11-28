MotionEQ {VERSION}
A system-wide equaliser for Windows 10 and 11, part of the Motion suite.
It has its own audio engine: no Equalizer APO, Peace or virtual cables needed.

WHAT'S IN THIS FOLDER
  MotionEQ.exe              the app (no administrator rights needed)
  motioneq-installer.exe    puts the audio engine on your playback devices
  motioneq_apo.dll          the audio engine (runs inside Windows Audio)

FIRST RUN
  1. Open MotionEQ.exe.
  2. Settings > Engine: press Install next to your headphones or speakers.
     Windows asks for permission once: administrator rights are needed to
     register the engine with Windows and add it to the device. Your device's
     settings are backed up first, and sound pauses for a second while
     Windows Audio restarts.
  3. Play some music and use the Graphic or Parametric EQ.

  If a device already uses Equalizer APO, MotionEQ offers to take its place;
  removing MotionEQ puts Equalizer APO back exactly as it was.

IMPORTING EQ FILES
  AutoEQ / Equalizer APO / Peace text (ParametricEQ.txt, FixedBandEQ.txt,
  GraphicEQ.txt) and MotionEQ presets (.json): Import button, drag the file
  onto the window, or copy the text and press Ctrl+V in MotionEQ.

COMMAND LINE (e.g. for MotionLaunch)
  MotionEQ.exe --preset "Bass Boost"
  MotionEQ.exe --toggle | --on | --off | --next-preset | --prev-preset
  MotionEQ.exe --import "file.txt" | --settings | --background

UNINSTALLING
  First: MotionEQ > Settings > Engine > Remove everywhere. That restores
  every device and unregisters the engine. Then remove the app itself (for
  example from MotionHub).

IF SOUND EVER STOPS
  - In an administrator PowerShell:  Start-Service Audiosrv
  - Or double-click C:\ProgramData\MotionEQ\backup\MotionEQ-Emergency-Restore.reg
    and restart Windows (works without MotionEQ, even in Safe Mode).

Settings and presets: %APPDATA%\Motion\MotionEQ
Engine data and backups: C:\ProgramData\MotionEQ
