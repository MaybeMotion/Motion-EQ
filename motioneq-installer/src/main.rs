//! motioneq-installer: puts the MotionEQ engine on playback devices and
//! takes it off again, restoring each device exactly.
//!
//! Stage 2 is a command-line tool you run from PowerShell. From Stage 4 the
//! MotionEQ app runs it for you: elevated (one UAC prompt, explained in the
//! UI) and with no window.

mod devices;
mod registry;
mod selftest;
mod state;
mod system;
mod watch;

use motioneq_ipc::{APO_CLSID, PKEY_FX_ENDPOINT};
use registry::Plan;
use std::path::PathBuf;
use std::process::ExitCode;
use windows::Win32::Media::Audio::Apo::IAudioProcessingObject;
use windows_core::Interface;

const HELP: &str = "\
motioneq-installer: install the MotionEQ engine on playback devices

USAGE
  motioneq-installer list                      playback devices and MotionEQ's state on each
  motioneq-installer status                    engine files and registration, plus the device list
  motioneq-installer selftest                  load the engine here and test it (changes nothing)
  motioneq-installer install <device>          put MotionEQ on a device        (admin)
  motioneq-installer install <device> --dry-run    show exactly what would change (no admin)
  motioneq-installer uninstall <device>        take MotionEQ off a device       (admin)
  motioneq-installer uninstall --all           remove MotionEQ completely       (admin)
  motioneq-installer repair                    re-apply MotionEQ where Windows removed it (admin)
  motioneq-installer preset                    show the engine's preset and the choices
  motioneq-installer preset <name|off>         choose the engine's preset (Stage 3: built-ins only);
                                               applies the next time audio starts on the device
  motioneq-installer restart-audio             restart Windows Audio            (admin)
  motioneq-installer watch [--seconds N] [--show-all]
                                               restart Windows Audio and show the engine's
                                               live diagnostics for N seconds (default 60) (admin)

<device> is the number from `list`, `default`, or part of the device's GUID.

OPTIONS
  --replace      if the device's endpoint-effect slot already holds another effect
                 (e.g. Equalizer APO), swap it for MotionEQ. The original is backed
                 up and put back exactly when you uninstall MotionEQ.
  --no-restart   don't restart Windows Audio afterwards (changes apply after a restart)
  --dll PATH     use this engine DLL instead of the one next to this program
";

fn main() -> ExitCode {
    devices::init_com();
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("\nerror: {e}");
            ExitCode::FAILURE
        }
    }
}

struct Opts {
    show_all: bool,
    local: bool,
    seconds: u64,
    dry_run: bool,
    replace: bool,
    restart: bool,
    all: bool,
    dll: Option<PathBuf>,
    positional: Vec<String>,
}

fn run(args: &[String]) -> Result<(), String> {
    let Some(command) = args.first() else {
        print!("{HELP}");
        return Ok(());
    };
    let mut o = Opts { show_all: false, local: false, seconds: 60, dry_run: false, replace: false, restart: true, all: false, dll: None, positional: Vec::new() };
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--dry-run" => o.dry_run = true,
            "--show-all" => o.show_all = true,
            "--local" => o.local = true,
            "--seconds" => {
                i += 1;
                o.seconds = args.get(i).and_then(|s| s.parse().ok()).ok_or("--seconds needs a number")?;
            }
            "--replace" => o.replace = true,
            "--no-restart" => o.restart = false,
            "--all" => o.all = true,
            "--dll" => {
                i += 1;
                o.dll = Some(PathBuf::from(args.get(i).ok_or("--dll needs a path")?));
            }
            s if s.starts_with("--") => return Err(format!("unknown option {s}")),
            s => o.positional.push(s.to_string()),
        }
        i += 1;
    }

    match command.as_str() {
        "help" | "--help" | "-h" => {
            print!("{HELP}");
            Ok(())
        }
        "list" => print_devices(),
        "status" => status(),
        "selftest" => {
            if selftest::run(&dll_source(&o)?) {
                Ok(())
            } else {
                Err("self-test failed".into())
            }
        }
        "install" => install(o.positional.first().ok_or("which device? (run `list` for the numbers)")?, &o),
        "uninstall" => uninstall(&o),
        "repair" => repair(&o),
        "preset" => preset(o.positional.first().map(|s| s.as_str())),
        "restart-audio" => {
            require_admin()?;
            restart(true)
        }
        "watch" if o.local => watch::run(o.seconds, o.show_all, false, true),
        "watch" => {
            require_admin()?;
            watch::run(o.seconds, o.show_all, o.restart, false)
        }
        other => Err(format!("unknown command '{other}' (try --help)")),
    }
}

fn dll_source(o: &Opts) -> Result<PathBuf, String> {
    let path = match &o.dll {
        Some(p) => p.clone(),
        None => std::env::current_exe()
            .map_err(|e| e.to_string())?
            .with_file_name(motioneq_ipc::BUILT_DLL_NAME),
    };
    if !path.is_file() {
        return Err(format!(
            "engine DLL not found at {} (build it with `cargo build --release`)",
            path.display()
        ));
    }
    Ok(path)
}

fn require_admin() -> Result<(), String> {
    if system::is_elevated() {
        Ok(())
    } else {
        Err("this step changes system audio settings, so it needs administrator rights.\n\
             Press Start, type PowerShell, right-click Windows PowerShell > Run as administrator,\n\
             and run the same command in that window. (Terminals built into other apps, such as\n\
             an editor's or Claude's terminal panel, usually can't be given administrator rights.)"
            .into())
    }
}

fn interface_iid() -> String {
    format!("{{{:?}}}", IAudioProcessingObject::IID)
}

fn describe(dev: &devices::Device) -> String {
    format!(
        "{}{} ({})",
        dev.name,
        if dev.is_default { ", default" } else { "" },
        dev.state
    )
}

fn print_devices() -> Result<(), String> {
    let list = devices::list()?;
    println!("Playback devices:");
    for (n, dev) in list.iter().enumerate() {
        println!("  [{}] {}", n + 1, describe(dev));
        println!("      {}", dev.guid);
        let values = registry::read_fx(&dev.guid).ok().flatten();
        let line = match registry::plan(values.as_deref(), false) {
            Plan::AlreadyInstalled => {
                if system::engine_active(&dev.guid) {
                    "MotionEQ installed - engine running".to_string()
                } else {
                    "MotionEQ installed - engine idle (nothing playing, or not loaded yet)".to_string()
                }
            }
            Plan::WriteEndpointSlot => "MotionEQ not installed - can be installed".to_string(),
            Plan::ReplaceEndpointSlot { .. } => unreachable!("only with --replace"),
            Plan::Blocked(why) => format!("not installed: {why}"),
        };
        println!("      {line}");
        if registry::enhancements_disabled(&dev.guid) {
            println!("      ! Audio enhancements are OFF for this device, so no effects (MotionEQ included) run on it.");
            println!("        Turn on: Settings > System > Sound > this device > Audio enhancements > Device Default Effects");
        }
    }
    Ok(())
}

fn status() -> Result<(), String> {
    println!("MotionEQ engine");
    let dll = PathBuf::from(motioneq_ipc::PROGRAM_DIR).join(motioneq_ipc::APO_DLL_NAME);
    match std::fs::metadata(&dll) {
        Ok(m) => println!("  Engine DLL:    {} ({} KB)", dll.display(), m.len() / 1024),
        Err(_) => println!("  Engine DLL:    not installed"),
    }
    match registry::registered_dll() {
        Some(p) if PathBuf::from(&p) == dll => println!("  Registration:  registered ({APO_CLSID})"),
        Some(p) => println!("  Registration:  registered, but pointing at {p} (run `repair`)"),
        None => println!("  Registration:  not registered"),
    }
    let st = state::load_state();
    println!("  Installed on:  {} device(s)", st.devices.len());
    if std::path::Path::new(motioneq_ipc::EMERGENCY_REG_FILE).exists() {
        println!("  Emergency restore file: {}", motioneq_ipc::EMERGENCY_REG_FILE);
    }
    println!("  Engine log:    {}", motioneq_ipc::APO_LOG_FILE);
    match registry::protected_audio_disabled() {
        Some(true) => println!(
            "  Protected audio: DisableProtectedAudioDG = 1 (unsigned effects such as MotionEQ may load; MotionEQ did not set this)"
        ),
        _ => println!("  Protected audio: on (Windows default)"),
    }
    if let Some(path) = registry::equalizer_apo_path() {
        println!("  Equalizer APO:   installed at {path} (MotionEQ never uses or changes it)");
    }
    println!();
    print_devices()
}

fn install(which: &str, o: &Opts) -> Result<(), String> {
    let list = devices::list()?;
    let dev = devices::pick(&list, which)?;
    let values = registry::read_fx(&dev.guid).map_err(|e| format!("can't read the device's effect settings: {e}"))?;
    let plan = registry::plan(values.as_deref(), o.replace);
    let writes = matches!(plan, Plan::WriteEndpointSlot | Plan::ReplaceEndpointSlot { .. });

    println!("Device: {}", describe(dev));
    println!("        {}", dev.guid);
    match &plan {
        Plan::Blocked(why) => return Err(format!("MotionEQ wasn't installed on this device: {why}.")),
        Plan::AlreadyInstalled => println!("MotionEQ is already on this device; checking the engine files."),
        Plan::WriteEndpointSlot => {
            println!("Change: HKLM\\{}", registry::fx_path(&dev.guid));
            println!("        set \"{PKEY_FX_ENDPOINT}\" = \"{APO_CLSID}\"  (endpoint effect slot, currently empty)");
            println!("        every other value stays exactly as it is");
        }
        Plan::ReplaceEndpointSlot { clsid, name } => {
            println!("Change: HKLM\\{}", registry::fx_path(&dev.guid));
            println!("        set \"{PKEY_FX_ENDPOINT}\" = \"{APO_CLSID}\"");
            println!("        replacing {name} {clsid} in the endpoint effect slot");
            println!("        every other value stays exactly as it is");
            println!("Note:   while MotionEQ is on this device, {name}'s processing in that slot stops.");
            println!("        Uninstalling MotionEQ puts {name} back exactly as it was.");
        }
    }
    if registry::enhancements_disabled(&dev.guid) {
        println!("Note: Audio enhancements are OFF for this device. MotionEQ won't run until they're on:");
        println!("      Settings > System > Sound > this device > Audio enhancements > Device Default Effects");
    }

    if o.dry_run {
        println!("\nDry run: nothing was changed. A real install would also:");
        println!("  - test the engine DLL in this process first (selftest)");
        println!("  - copy it to {}\\{}", motioneq_ipc::PROGRAM_DIR, motioneq_ipc::APO_DLL_NAME);
        println!("  - register it with COM and the audio engine (HKLM\\SOFTWARE\\Classes)");
        println!("  - save this device's current settings to {}", state::backup_path(&dev.guid).display());
        println!("  - write {}", motioneq_ipc::EMERGENCY_REG_FILE);
        println!("  - restart Windows Audio (sound stops for a second or two)");
        if writes {
            println!("\nThe restore file for this device would contain:");
            let preview = registry::reg_restore_section(
                &dev.guid,
                values.as_deref().unwrap_or(&[]),
                &[PKEY_FX_ENDPOINT.to_string()],
            );
            for line in preview.lines() {
                println!("  {line}");
            }
        }
        return Ok(());
    }

    require_admin()?;
    let source = dll_source(o)?;
    if !selftest::run(&source) {
        return Err("the engine failed its self-test, so nothing was installed".into());
    }
    println!();
    let dll = system::install_dll(&source)?;
    println!("Copied engine to {}", dll.display());
    registry::register_apo(&dll.display().to_string(), &interface_iid())
        .map_err(|e| format!("couldn't register the engine: {e}"))?;
    println!("Registered the engine with the audio system");
    system::prepare_data_dirs()?;

    if writes {
        let backup = state::DeviceBackup {
            format: 1,
            guid: dev.guid.clone(),
            name: dev.name.clone(),
            created: system::now_stamp(),
            fx_properties: values.clone().unwrap_or_default(),
            changed: vec![PKEY_FX_ENDPOINT.to_string()],
        };
        state::save_backup(&backup)?;
        println!("Backed up the device's settings to {}", state::backup_path(&dev.guid).display());
        registry::write_endpoint_slot(&dev.guid).map_err(|e| {
            format!(
                "Windows refused to change this device's effect settings ({e}). Nothing else on the device was changed; \
                 run `uninstall --all` to remove the engine registration again."
            )
        })?;
        println!("Put MotionEQ on {}", dev.name);
    }

    let mut st = state::load_state();
    st.format = 1;
    st.dll = dll.display().to_string();
    if !st.devices.iter().any(|d| d.guid == dev.guid) {
        st.devices.push(state::InstalledDevice { guid: dev.guid.clone(), name: dev.name.clone(), installed: system::now_stamp() });
    }
    state::save_state(&st)?;
    let emergency = state::write_emergency_file(&st)?;
    println!("Emergency restore file: {}", emergency.display());

    restart(o.restart)?;
    if o.restart {
        std::thread::sleep(std::time::Duration::from_secs(2));
        println!(
            "\nStatus: {}",
            if system::engine_active(&dev.guid) {
                "engine running on this device"
            } else {
                "installed; the engine starts when something plays on this device"
            }
        );
    }
    Ok(())
}

fn uninstall(o: &Opts) -> Result<(), String> {
    require_admin()?;
    let mut st = state::load_state();
    let targets: Vec<state::InstalledDevice> = if o.all {
        st.devices.clone()
    } else {
        let which = o.positional.first().ok_or("which device? (or --all)")?;
        let list = devices::list()?;
        let guid = match devices::pick(&list, which) {
            Ok(d) => d.guid.clone(),
            Err(e) => st
                .devices
                .iter()
                .find(|d| d.guid.contains(&which.to_ascii_lowercase()))
                .map(|d| d.guid.clone())
                .ok_or(e)?,
        };
        let name = list.iter().find(|d| d.guid == guid).map(|d| d.name.clone()).unwrap_or_else(|| guid.clone());
        vec![state::InstalledDevice { guid, name, installed: String::new() }]
    };

    for d in &targets {
        match state::load_backup(&d.guid) {
            Some(b) => {
                let notes = registry::restore_values(&d.guid, &b.fx_properties, &b.changed)
                    .map_err(|e| format!("couldn't restore {}: {e}", d.name))?;
                for n in notes {
                    println!("  note: {n}");
                }
                state::retire_backup(&d.guid);
                println!("Restored {} to its original settings", d.name);
            }
            None => {
                // No backup (e.g. it was deleted): just take MotionEQ out of the slot.
                let values = registry::read_fx(&d.guid).ok().flatten().unwrap_or_default();
                if registry::plan(Some(&values), false) == Plan::AlreadyInstalled {
                    registry::restore_values(&d.guid, &[], &[PKEY_FX_ENDPOINT.to_string()])
                        .map_err(|e| format!("couldn't remove MotionEQ from {}: {e}", d.name))?;
                    println!("Removed MotionEQ from {} (no backup was found; the slot is now empty)", d.name);
                } else {
                    println!("MotionEQ was not on {}", d.name);
                }
            }
        }
        st.devices.retain(|x| x.guid != d.guid);
    }

    if st.devices.is_empty() {
        // Nothing uses the engine any more: restart audio so it is unloaded,
        // then remove it completely.
        let restarted = restart(o.restart);
        registry::unregister_apo().map_err(|e| format!("couldn't unregister the engine: {e}"))?;
        let later = system::remove_program_dir();
        let _ = std::fs::remove_file(motioneq_ipc::STATE_FILE);
        let _ = std::fs::remove_file(motioneq_ipc::EMERGENCY_REG_FILE);
        println!("Unregistered the engine and removed {}", motioneq_ipc::PROGRAM_DIR);
        for f in later {
            println!("  {f} is still in use; Windows deletes it at the next restart");
        }
        println!("Backups of the original settings stay in {}\\history", motioneq_ipc::BACKUP_DIR);
        restarted
    } else {
        state::save_state(&st)?;
        state::write_emergency_file(&st)?;
        restart(o.restart)
    }
}

fn repair(o: &Opts) -> Result<(), String> {
    require_admin()?;
    let mut st = state::load_state();
    if st.devices.is_empty() {
        return Err("MotionEQ isn't installed on any device; use `install`".into());
    }
    let source = dll_source(o)?;
    if !selftest::run(&source) {
        return Err("the engine failed its self-test; nothing was changed".into());
    }
    let dll = system::install_dll(&source)?;
    registry::register_apo(&dll.display().to_string(), &interface_iid()).map_err(|e| e.to_string())?;
    system::prepare_data_dirs()?;
    st.dll = dll.display().to_string();
    for d in &st.devices {
        let values = registry::read_fx(&d.guid).map_err(|e| e.to_string())?;
        // If the effect MotionEQ swapped out has put itself back (e.g. an
        // Equalizer APO update), take the slot again but keep the original
        // backup, which still describes the device before MotionEQ.
        let backup = state::load_backup(&d.guid);
        let slot_now = values
            .as_deref()
            .and_then(|v| registry::find(v, PKEY_FX_ENDPOINT))
            .and_then(|v| v.text());
        let replaced_before = backup
            .as_ref()
            .and_then(|b| registry::find(&b.fx_properties, PKEY_FX_ENDPOINT))
            .and_then(|v| v.text());
        let original_came_back = slot_now.is_some() && slot_now == replaced_before;
        match registry::plan(values.as_deref(), original_came_back) {
            Plan::AlreadyInstalled => println!("{}: fine", d.name),
            Plan::ReplaceEndpointSlot { name, .. } => {
                registry::write_endpoint_slot(&d.guid).map_err(|e| e.to_string())?;
                println!("{}: {name} had taken the slot back; MotionEQ put back (original backup kept)", d.name);
            }
            Plan::WriteEndpointSlot => {
                // Windows or a driver update reset the device: back up its new
                // state (the old backup moves to history) and re-apply.
                state::save_backup(&state::DeviceBackup {
                    format: 1,
                    guid: d.guid.clone(),
                    name: d.name.clone(),
                    created: system::now_stamp(),
                    fx_properties: values.unwrap_or_default(),
                    changed: vec![PKEY_FX_ENDPOINT.to_string()],
                })?;
                registry::write_endpoint_slot(&d.guid).map_err(|e| e.to_string())?;
                println!("{}: MotionEQ had been removed; put back", d.name);
            }
            Plan::Blocked(why) => println!("{}: can't repair: {why}", d.name),
        }
    }
    state::save_state(&st)?;
    state::write_emergency_file(&st)?;
    restart(o.restart)
}

fn preset(choice: Option<&str>) -> Result<(), String> {
    let current = std::fs::read_to_string(motioneq_ipc::PRESET_FILE)
        .ok()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty());
    let Some(choice) = choice else {
        match &current {
            Some(name) => println!("Engine preset: {name}"),
            None => println!("Engine preset: {} (the Stage 3 default; no preset chosen)", motioneq_ipc::DEFAULT_PRESET),
        }
        println!("Choices: {}, off", motioneq_dsp::presets::BUILTIN_NAMES.join(", "));
        return Ok(());
    };
    let name = if choice.eq_ignore_ascii_case("off") {
        "off".to_string()
    } else {
        // Case, spaces and dashes don't matter: "bass-boost" = "Bass Boost".
        let squash = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
        let found = motioneq_dsp::presets::BUILTIN_NAMES.iter().find(|n| squash(n) == squash(choice));
        match found {
            Some(n) => n.to_string(),
            None => {
                return Err(format!(
                    "unknown preset '{choice}' (choices: {}, off)",
                    motioneq_dsp::presets::BUILTIN_NAMES.join(", ")
                ))
            }
        }
    };
    if !std::path::Path::new(motioneq_ipc::ENGINE_DIR).is_dir() {
        return Err("the engine folder doesn't exist yet; run `repair` (admin) first".into());
    }
    std::fs::write(motioneq_ipc::PRESET_FILE, &name).map_err(|e| format!("can't save the preset: {e}"))?;
    println!("Engine preset set to: {name}");
    if std::path::Path::new(motioneq_ipc::LIVE_FILE).exists() {
        println!("Note: the MotionEQ app's live settings take priority over this preset file.");
    }
    println!("It applies the next time audio starts on the device: stop playback for a few seconds and");
    println!("play again, or run `restart-audio` (admin) to apply it right away.");
    Ok(())
}

fn restart(enabled: bool) -> Result<(), String> {
    if !enabled {
        println!("Windows Audio was not restarted; run `motioneq-installer restart-audio` (or restart Windows) to apply.");
        return Ok(());
    }
    println!("Restarting Windows Audio...");
    system::restart_audio()?;
    println!("Windows Audio restarted");
    Ok(())
}
