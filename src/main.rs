use asr_wav::{Transcript, audio::ASR_RATE, load_models, session_with_options, wav::read_wav};
use hound::WavReader;
use std::{
    env,
    error::Error,
    num::NonZeroUsize,
    thread,
    time::{Duration, Instant},
};
use tinyasr::{Event, Options, Word};

const USAGE: &str = "usage: asr-wav FILE.wav [STOP_MS] [--start-lang ru|en] [--ru-only] \
                     [--beam N] [--threads N] (from project root)";

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = env::args_os().skip(1);
    let path = args.next().ok_or(USAGE)?;
    if path == "--help" || path == "-h" {
        println!("{USAGE}");
        return Ok(());
    }
    let mut stop_ms = None;
    let mut options = Options::default();
    let mut languages: &[_] = &["ru", "en"];
    let mut threads = 1;
    while let Some(arg) = args.next() {
        match arg.to_str().ok_or(USAGE)? {
            "--start-lang" => {
                options.start_lang = match args.next().as_deref().and_then(|arg| arg.to_str()) {
                    Some(lang @ ("ru" | "en")) => lang.into(),
                    _ => return Err("expected ru or en after --start-lang".into()),
                };
            }
            "--ru-only" => languages = &["ru"],
            flag @ ("--beam" | "--threads") => {
                let value = args
                    .next()
                    .and_then(|arg| arg.to_str()?.parse::<NonZeroUsize>().ok())
                    .ok_or_else(|| format!("expected a positive integer after {flag}"))?
                    .get();
                match flag {
                    "--beam" => options.beam = value,
                    _ => threads = value,
                }
            }
            value if stop_ms.is_none() => stop_ms = Some(value.parse().map_err(|_| USAGE)?),
            _ => return Err(USAGE.into()),
        }
    }
    if options.start_lang == "en" && languages == ["ru"] {
        return Err("--start-lang en conflicts with --ru-only".into());
    }

    let (audio, total) = read_wav(WavReader::open(path)?, stop_ms)?;
    let mut models = load_models()?;
    models.set_threads(threads);
    println!(
        "tinyasr_api={} model_languages={:?} allowed={languages:?} start_lang={:?} beam={} threads={threads}",
        tinyasr::version(),
        models.langs(),
        options.start_lang,
        options.beam
    );
    let mut session = session_with_options(&models, languages, options);
    println!("initial_language={}", session.lang());
    let mut transcript = Transcript::default();
    let mut first = None;
    let start = Instant::now();
    let mut sent = 0;
    for frame in audio.chunks((ASR_RATE / 50) as usize) {
        sent += frame.len();
        let due = Duration::from_secs_f64(sent as f64 / ASR_RATE as f64);
        thread::sleep(due.saturating_sub(start.elapsed()));
        let events = session.push(frame);
        let elapsed = start.elapsed();
        for event in events {
            if log_event(&mut transcript, event, due, elapsed, "push") {
                first.get_or_insert(elapsed.as_millis());
            }
        }
    }
    let stop = Instant::now();
    let events = session.finish();
    let finished = Instant::now();
    let finish_ms = (finished - stop).as_millis();
    let end = Duration::from_secs_f64(sent as f64 / ASR_RATE as f64);
    for event in events {
        log_event(&mut transcript, event, end, finished - start, "finish");
    }
    println!(
        "samples={sent}/{total} first_partial_ms={first:?} finish_ms={finish_ms} final_language={}",
        session.lang()
    );
    println!("final={:?}", transcript.final_text());
    #[cfg(windows)]
    println!("peak_working_set_bytes={}", peak_working_set()?);
    Ok(())
}

fn log_event(
    transcript: &mut Transcript,
    event: Event,
    audio: Duration,
    elapsed: Duration,
    phase: &str,
) -> bool {
    let audio_ms = audio.as_millis();
    let wall_ms = elapsed.as_millis();
    fn texts(words: &[Word]) -> Vec<&str> {
        words.iter().map(|word| word.text.as_str()).collect()
    }
    let details = match &event {
        Event::Language(lang) => {
            println!("audio_ms={audio_ms} wall_ms={wall_ms} {phase} Language {lang}");
            return false;
        }
        Event::Partial { open, tail } => format!("open={:?} tail={:?}", texts(open), texts(tail)),
        Event::Commit(words) | Event::Replace(words) => format!("words={:?}", texts(words)),
        Event::Eou { .. } => return false,
    };
    let kind = transcript.update(event).expect("text event");
    let committed = transcript.final_text();
    let preview = transcript.preview();
    println!(
        "audio_ms={audio_ms} wall_ms={wall_ms} {phase} {kind} {details} committed={committed:?} preview={preview:?}"
    );
    kind == "Partial" && preview != committed
}

#[cfg(windows)]
fn peak_working_set() -> std::io::Result<usize> {
    use windows_sys::Win32::System::{
        ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
        Threading::GetCurrentProcess,
    };
    let mut counters = PROCESS_MEMORY_COUNTERS::default();
    let size = std::mem::size_of_val(&counters) as u32;
    // The buffer has the size and layout expected by GetProcessMemoryInfo.
    if unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, size) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(counters.PeakWorkingSetSize)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hound::SampleFormat;
    use std::io::Cursor;

    #[test]
    fn downmixes_and_resamples_a_stereo_wav_up_to_the_requested_stop() {
        let mut bytes = Cursor::new(Vec::new());
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: 44_100,
            bits_per_sample: 16,
            sample_format: SampleFormat::Int,
        };
        let mut wav = hound::WavWriter::new(&mut bytes, spec).unwrap();
        for _ in 0..4_410 {
            wav.write_sample(16_384_i16).unwrap();
            wav.write_sample(8_192_i16).unwrap();
        }
        wav.finalize().unwrap();
        bytes.set_position(0);

        let (audio, total) = read_wav(WavReader::new(bytes).unwrap(), Some(50)).unwrap();
        assert_eq!(audio.len(), 800);
        assert_eq!(total, 1_600);
        assert!(
            audio[100..700]
                .iter()
                .all(|sample| (sample - 0.375).abs() < 0.001)
        );
    }
}
