//! motioneq-wav: run a WAV file through the MotionEQ engine so you can hear
//! (and measure) the EQ before it ever touches system audio.
//!
//! This is a developer tool, so unlike the app it is a normal console
//! program. Run with --help for usage.

use motioneq_dsp::filter::{FilterKind, FilterParams, Q_BUTTERWORTH};
use motioneq_dsp::{presets, response, EqSettings, GraphicLayout, Processor};
use std::process::ExitCode;
use std::time::Instant;

const HELP: &str = "\
motioneq-wav: process a WAV file with the MotionEQ engine

USAGE
  motioneq-wav <in.wav> <out.wav> [options]
  motioneq-wav --response [options]        print the curve, no files needed

SOUND
  --preset NAME        built-in: flat, bass-boost, vocal, treble, loudness
  --peak F:G:Q         peak filter: frequency Hz, gain dB, Q
  --lowshelf F:G[:Q]   low shelf (Q defaults to 0.707)
  --highshelf F:G[:Q]  high shelf
  --lowpass F[:Q]      low pass
  --highpass F[:Q]     high pass
  --notch F[:Q]        notch (Q defaults to 4)
  --graphic10 G,G,...  10-band graphic EQ gains in dB (31.5 Hz .. 16 kHz)
  --graphic31 G,G,...  31-band graphic EQ gains in dB (20 Hz .. 20 kHz)
  --preamp DB          preamp in dB (default: automatic, cancels the biggest boost)
  --no-limiter         turn clipping protection off

TESTS
  --ab SECONDS         switch bypass on/off every SECONDS (hear the smooth crossfade)
  --sweep              glide the first filter from 50 Hz to 10 kHz across the file
                       (listen for zipper noise; there should be none)
  --block FRAMES       frames per processing call (default 480 = 10 ms at 48 kHz)

Filters can be repeated and combined. The output is always 32-bit float WAV
at the input's sample rate and channel count.
";

struct Options {
    input: Option<String>,
    output: Option<String>,
    settings: EqSettings,
    preamp: Option<f32>,
    ab_seconds: Option<f64>,
    sweep: bool,
    block: usize,
    response_only: bool,
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            eprintln!("(run with --help for usage)");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args.iter().any(|a| a == "--help" || a == "-h") {
        print!("{HELP}");
        return Ok(());
    }
    let mut opts = parse(&args)?;
    opts.settings.preamp_db = match opts.preamp {
        Some(p) => p,
        None => opts.settings.suggested_preamp_db(),
    };

    print_settings(&opts.settings);
    if opts.response_only {
        print_response(&opts.settings);
        return Ok(());
    }

    let input = opts.input.as_deref().ok_or("missing input file")?;
    let output = opts.output.as_deref().ok_or("missing output file")?;
    process_file(input, output, &opts)
}

fn parse(args: &[String]) -> Result<Options, String> {
    let mut o = Options {
        input: None,
        output: None,
        settings: EqSettings::FLAT,
        preamp: None,
        ab_seconds: None,
        sweep: false,
        block: 480,
        response_only: false,
    };
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        let mut value = || -> Result<&str, String> {
            i += 1;
            args.get(i).map(|s| s.as_str()).ok_or_else(|| format!("{a} needs a value"))
        };
        match a {
            "--preset" => {
                let name = value()?;
                let p = presets::builtin(name)
                    .ok_or_else(|| format!("unknown preset '{name}' (try: {})", presets::BUILTIN_NAMES.join(", ")))?;
                for f in p.active_filters() {
                    add(&mut o.settings, *f)?;
                }
            }
            "--peak" => {
                let v = numbers(value()?, 3, 3)?;
                add(&mut o.settings, FilterParams::peak(v[0], v[1], v[2]))?;
            }
            "--lowshelf" | "--highshelf" => {
                let v = numbers(value()?, 2, 3)?;
                let q = v.get(2).copied().unwrap_or(Q_BUTTERWORTH);
                let kind = if a == "--lowshelf" { FilterKind::LowShelf } else { FilterKind::HighShelf };
                add(&mut o.settings, FilterParams::new(kind, v[0], v[1], q))?;
            }
            "--lowpass" | "--highpass" | "--notch" => {
                let v = numbers(value()?, 1, 2)?;
                let (kind, default_q) = match a {
                    "--lowpass" => (FilterKind::LowPass, Q_BUTTERWORTH),
                    "--highpass" => (FilterKind::HighPass, Q_BUTTERWORTH),
                    _ => (FilterKind::Notch, 4.0),
                };
                add(&mut o.settings, FilterParams::new(kind, v[0], 0.0, v.get(1).copied().unwrap_or(default_q)))?;
            }
            "--graphic10" | "--graphic31" => {
                let layout = if a == "--graphic10" { GraphicLayout::Ten } else { GraphicLayout::ThirtyOne };
                let gains: Vec<f32> = value()?
                    .split(',')
                    .map(|s| s.trim().parse::<f32>().map_err(|_| format!("bad gain '{s}'")))
                    .collect::<Result<_, _>>()?;
                if gains.len() > layout.band_count() {
                    return Err(format!("{a} takes at most {} gains", layout.band_count()));
                }
                for f in layout.settings(&gains, 0.0).active_filters() {
                    add(&mut o.settings, *f)?;
                }
            }
            "--preamp" => o.preamp = Some(numbers(value()?, 1, 1)?[0]),
            "--no-limiter" => o.settings.limiter = false,
            "--ab" => {
                let s = numbers(value()?, 1, 1)?[0] as f64;
                if s <= 0.0 {
                    return Err("--ab needs a positive number of seconds".into());
                }
                o.ab_seconds = Some(s);
            }
            "--sweep" => o.sweep = true,
            "--block" => {
                o.block = value()?.parse().map_err(|_| "--block needs a whole number")?;
                if o.block == 0 {
                    return Err("--block must be at least 1".into());
                }
            }
            "--response" => o.response_only = true,
            s if s.starts_with("--") => return Err(format!("unknown option {s}")),
            s => {
                if o.input.is_none() {
                    o.input = Some(s.to_string());
                } else if o.output.is_none() {
                    o.output = Some(s.to_string());
                } else {
                    return Err(format!("unexpected argument '{s}'"));
                }
            }
        }
        i += 1;
    }
    if o.sweep && o.settings.filter_count == 0 {
        return Err("--sweep needs at least one filter to move".into());
    }
    Ok(o)
}

fn add(s: &mut EqSettings, f: FilterParams) -> Result<(), String> {
    if s.push(f) {
        Ok(())
    } else {
        Err(format!("too many filters (max {})", motioneq_dsp::MAX_FILTERS))
    }
}

fn numbers(text: &str, min: usize, max: usize) -> Result<Vec<f32>, String> {
    let v: Vec<f32> = text
        .split(':')
        .map(|s| s.trim().parse::<f32>().map_err(|_| format!("'{s}' is not a number")))
        .collect::<Result<_, _>>()?;
    if v.len() < min || v.len() > max {
        return Err(format!("'{text}' should have {min}..{max} values separated by ':'"));
    }
    Ok(v)
}

fn print_settings(s: &EqSettings) {
    println!("EQ: {} filter(s), preamp {:+.1} dB, limiter {}", s.filter_count, s.preamp_db, if s.limiter { "on" } else { "off" });
    for f in s.active_filters() {
        if f.kind.uses_gain() {
            println!("  {:<10} {:>8.1} Hz  {:+6.1} dB  Q {:.2}", f.kind.name(), f.freq_hz, f.gain_db, f.q);
        } else {
            println!("  {:<10} {:>8.1} Hz            Q {:.2}", f.kind.name(), f.freq_hz, f.q);
        }
    }
    let headroom = tidy(s.headroom_db());
    if s.may_clip() {
        println!("  ! peak gain {headroom:+.1} dB: loud material would clip (the limiter will catch it)");
    } else {
        println!("  peak gain {headroom:+.1} dB: no clipping possible");
    }
}

fn print_response(s: &EqSettings) {
    const POINTS: usize = 31;
    let mut freqs = [0f32; POINTS];
    let mut curve = [0f32; POINTS];
    response::log_frequencies(&mut freqs, 20.0, 20000.0);
    response::compute(s, &freqs, response::GRAPH_SAMPLE_RATE, &mut curve);
    println!("\nFrequency response (48 kHz):");
    for (f, db) in freqs.iter().zip(curve) {
        let db = tidy(db);
        // One character per 0.5 dB, centred on 0 dB.
        let bar_len = ((db.abs() * 2.0).round() as usize).min(40);
        let bar = "#".repeat(bar_len);
        let (left, right) = if db < 0.0 { (format!("{bar:>40}"), String::new()) } else { (" ".repeat(40), bar) };
        println!("{f:>8.0} Hz {db:+6.1} dB {left}|{right}");
    }
}

/// Shows tiny values as 0.0 instead of "-0.0".
fn tidy(db: f32) -> f32 {
    if db.abs() < 0.05 {
        0.0
    } else {
        db
    }
}

fn process_file(input: &str, output: &str, o: &Options) -> Result<(), String> {
    let mut reader = hound::WavReader::open(input).map_err(|e| format!("can't open {input}: {e}"))?;
    let spec = reader.spec();
    let channels = spec.channels as usize;
    let rate = spec.sample_rate as f64;
    let mut samples: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader
            .samples::<f32>()
            .collect::<Result<_, _>>()
            .map_err(|e| format!("can't read {input}: {e}"))?,
        hound::SampleFormat::Int => {
            let scale = 1.0 / (1u64 << (spec.bits_per_sample - 1)) as f32;
            reader
                .samples::<i32>()
                .map(|s| s.map(|v| v as f32 * scale))
                .collect::<Result<_, _>>()
                .map_err(|e| format!("can't read {input}: {e}"))?
        }
    };
    let frames = samples.len() / channels.max(1);
    println!(
        "\nInput: {input}\n  {} Hz, {} channel(s), {}-bit {:?}, {:.2} s",
        spec.sample_rate,
        channels,
        spec.bits_per_sample,
        spec.sample_format,
        frames as f64 / rate
    );

    let mut settings = o.settings;
    let mut p = Processor::new(rate, channels, &settings);
    let sweep_from = o.settings.filters.first().map(|f| f.freq_hz).unwrap_or(1000.0);
    let started = Instant::now();
    let mut toggles = 0;
    for (n, chunk) in samples.chunks_mut(o.block * channels).enumerate() {
        let t = (n * o.block) as f64 / rate;
        let mut changed = false;
        if let Some(period) = o.ab_seconds {
            let bypass = (t / period) as u64 % 2 == 1;
            if bypass != settings.bypass {
                settings.bypass = bypass;
                toggles += 1;
                changed = true;
            }
        }
        if o.sweep {
            let progress = (n * o.block) as f64 / frames.max(1) as f64;
            settings.filters[0].freq_hz = (50.0 * 200f64.powf(progress)) as f32;
            changed = true;
        }
        if changed {
            p.apply(&settings);
        }
        p.process_interleaved(chunk);
    }
    let elapsed = started.elapsed().as_secs_f64();
    let stats = p.take_stats();

    let out_spec = hound::WavSpec {
        channels: spec.channels,
        sample_rate: spec.sample_rate,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut writer = hound::WavWriter::create(output, out_spec).map_err(|e| format!("can't create {output}: {e}"))?;
    for s in &samples {
        writer.write_sample(*s).map_err(|e| format!("can't write {output}: {e}"))?;
    }
    writer.finalize().map_err(|e| format!("can't finish {output}: {e}"))?;

    let out_peak = samples.iter().fold(0f32, |m, v| m.max(v.abs()));
    println!("\nOutput: {output}");
    if o.sweep {
        println!("  swept filter 1 from 50 Hz to 10 kHz (started at {sweep_from:.0} Hz)");
    }
    if o.ab_seconds.is_some() {
        println!("  bypass toggled {toggles} time(s)");
    }
    println!(
        "  EQ'd signal peak before protection {:+.2} dBFS, output peak {:+.3} dBFS",
        motioneq_dsp::gain_to_db(stats.peak as f64),
        motioneq_dsp::gain_to_db(out_peak as f64)
    );
    if stats.over_frames > 0 {
        println!(
            "  limiter caught {} frame(s) over 0 dBFS (max reduction {:.1} dB)",
            stats.over_frames, stats.max_reduction_db
        );
    }
    if stats.recoveries > 0 {
        println!("  recovered from invalid samples {} time(s)", stats.recoveries);
    }
    let audio_seconds = frames as f64 / rate;
    println!(
        "  processed in {:.1} ms: {:.0}x faster than real time ({:.3}% of one CPU core)",
        elapsed * 1000.0,
        audio_seconds / elapsed.max(1e-9),
        100.0 * elapsed / audio_seconds.max(1e-9)
    );
    Ok(())
}
