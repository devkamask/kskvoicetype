use asr_wav::wav::read_wav;
use hound::WavReader;
use std::{env, error::Error, fs, time::Instant};
use tinylid::{Mode, Model};

mod streaming;

const MODEL: &str = ".local/models/tinylid.bin";
const SAMPLES_PER_MS: usize = 16;
const ENERGY_FRAME_MS: usize = 30;
const ENERGY_FRAME: usize = ENERGY_FRAME_MS * SAMPLES_PER_MS;

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = env::args_os().skip(1);
    let usage =
        "usage: asr-lid-wav [--exact] FILE.wav END_MS... | asr-lid-wav --baseline|--route FILE.wav";
    let first = args.next().ok_or(usage)?;
    if first == "--baseline" || first == "--route" {
        let path = args.next().ok_or(usage)?;
        if args.next().is_some() {
            return Err(usage.into());
        }
        let (audio, _) = read_wav(WavReader::open(path)?, None)?;
        let detector = (first == "--route").then(load_model).transpose()?;
        return streaming::run(&audio, detector.as_ref());
    }
    let (mode, path) = if first == "--exact" {
        (Mode::Exact, args.next().ok_or(usage)?)
    } else {
        (Mode::Fast, first)
    };
    let times = args
        .map(|arg| {
            arg.to_str()
                .ok_or("invalid END_MS")?
                .parse()
                .map_err(|_| "invalid END_MS")
        })
        .collect::<Result<Vec<usize>, _>>()?;
    if times.is_empty() || times.contains(&0) {
        return Err("provide one or more positive END_MS values".into());
    }
    let model = load_model()?;
    for end_ms in times {
        let (prefix, _) = read_wav(WavReader::open(&path)?, Some(end_ms as u64))?;
        let (speech, active_ms) = speech_only(&prefix);
        println!(
            "audio_ms={} active_ms={active_ms} retained_ms={}",
            prefix.len() / SAMPLES_PER_MS,
            speech.len() / SAMPLES_PER_MS
        );
        evaluate(&model, &prefix, "raw", mode);
        if mode == Mode::Fast && !speech.is_empty() {
            evaluate(&model, &speech, "speech", mode);
        }
    }
    Ok(())
}

fn load_model() -> Result<Model, Box<dyn Error>> {
    Ok(Model::from_bytes(&fs::read(MODEL)?)?)
}

fn evaluate(model: &Model, audio: &[f32], input: &str, mode: Mode) -> f32 {
    let start = Instant::now();
    let probabilities = model.predict(audio, mode);
    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
    let probability = |lang| {
        model
            .languages()
            .iter()
            .position(|code| code == lang)
            .map_or(0.0, |index| probabilities[index])
    };
    let ru = probability("ru");
    let en = probability("en");
    println!(
        "{input} ru={ru:.6} en={en:.6} best={:?} lid_ms={elapsed_ms:.2}",
        model.top(&probabilities, 1)[0]
    );
    en
}

fn speech_only(audio: &[f32]) -> (Vec<f32>, usize) {
    let levels: Vec<_> = audio
        .chunks_exact(ENERGY_FRAME)
        .map(|frame| {
            let mean_square =
                frame.iter().map(|sample| sample * sample).sum::<f32>() / ENERGY_FRAME as f32;
            10.0 * (mean_square + 1e-12).log10()
        })
        .collect();
    if levels.is_empty() {
        return (Vec::new(), 0);
    }
    // As in Telegram Desktop's SpeechOnly: estimate noise and keep 210 ms around active frames.
    let mut sorted = levels.clone();
    let decile = sorted.len() / 10;
    let (_, noise, _) = sorted.select_nth_unstable_by(decile, f32::total_cmp);
    let threshold = (*noise + 12.0).max(-55.0);
    let mut keep = vec![false; levels.len()];
    let mut active = 0;
    let last = keep.len();
    for (index, level) in levels.into_iter().enumerate() {
        if level > threshold {
            active += 1;
            keep[index.saturating_sub(7)..(index + 8).min(last)].fill(true);
        }
    }
    let trimmed = audio
        .chunks_exact(ENERGY_FRAME)
        .zip(keep)
        .filter(|(_, keep)| *keep)
        .flat_map(|(frame, _)| frame.iter().copied())
        .collect();
    (trimmed, active * ENERGY_FRAME_MS)
}
