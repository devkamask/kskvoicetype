use crate::{SAMPLES_PER_MS, evaluate, speech_only};
use asr_wav::{Transcript, load_models, session_with_options};
use std::{
    error::Error,
    thread,
    time::{Duration, Instant},
};
use tinyasr::{Event, Options};
use tinylid::{Mode, Model};

const BLOCK: usize = 20 * SAMPLES_PER_MS;
const CHECK_INTERVAL_MS: usize = 200;
const MIN_ACTIVE_MS: usize = 450;
const EN_THRESHOLD: f32 = 0.50;

pub fn run(audio: &[f32], detector: Option<&Model>) -> Result<(), Box<dyn Error>> {
    let mut models = load_models()?;
    models.set_threads(4);
    let initial: &[_] = if detector.is_some() {
        &["ru"]
    } else {
        &["ru", "en"]
    };
    let options = || Options {
        beam: 4,
        ..Options::default()
    };
    let mut session = session_with_options(&models, initial, options());
    println!(
        "beam=4 threads=4 allowed={initial:?} initial_language={}",
        session.lang()
    );
    let mut display = Display::default();
    let clock = Instant::now();
    let mut pending_detector = detector;
    let mut last_active_ms = 0;
    for (index, block) in audio.chunks(BLOCK).enumerate() {
        let sent = index * BLOCK + block.len();
        let audio_ms = sent / SAMPLES_PER_MS;
        let due = Duration::from_secs_f64(sent as f64 / 16_000.0);
        thread::sleep(due.saturating_sub(clock.elapsed()));

        if let Some(lid) = pending_detector
            && (audio_ms.is_multiple_of(CHECK_INTERVAL_MS) || sent == audio.len())
        {
            let prefix = &audio[..sent];
            let (_, active_ms) = speech_only(prefix);
            if active_ms >= MIN_ACTIVE_MS && active_ms != last_active_ms {
                last_active_ms = active_ms;
                println!("audio_ms={audio_ms} active_ms={active_ms}");
                if evaluate(lid, prefix, "lid", Mode::Fast) >= EN_THRESHOLD {
                    pending_detector = None;
                    let switch = Instant::now();
                    session = session_with_options(&models, &["en"], options());
                    display.transcript = Transcript::default();
                    for past in prefix.chunks(BLOCK) {
                        for event in session.push(past) {
                            display.transcript.update(event);
                        }
                    }
                    println!(
                        "audio_ms={audio_ms} wall_ms={} Route en replay_ms={}",
                        clock.elapsed().as_millis(),
                        switch.elapsed().as_millis()
                    );
                    display.publish(audio_ms, clock, "replay");
                    continue;
                }
            }
        }
        for event in session.push(block) {
            display.update(event, audio_ms, clock, "push");
        }
    }
    let stop = Instant::now();
    let events = session.finish();
    let finish_ms = stop.elapsed().as_millis();
    for event in events {
        display.update(event, audio.len() / SAMPLES_PER_MS, clock, "finish");
    }
    println!(
        "first_preview_ms={:?} finish_ms={finish_ms}",
        display.first_preview_ms
    );
    println!("final={:?}", display.transcript.final_text());
    Ok(())
}

#[derive(Default)]
struct Display {
    transcript: Transcript,
    last_preview: String,
    first_preview_ms: Option<u128>,
}

impl Display {
    fn update(&mut self, event: Event, audio_ms: usize, clock: Instant, phase: &str) {
        match &event {
            Event::Language(lang) => println!(
                "audio_ms={audio_ms} wall_ms={} {phase} Language {lang}",
                clock.elapsed().as_millis()
            ),
            Event::Commit(_) | Event::Replace(_) => {
                let kind = self.transcript.update(event).expect("text event");
                println!(
                    "audio_ms={audio_ms} wall_ms={} {phase} {kind} committed={:?}",
                    clock.elapsed().as_millis(),
                    self.transcript.final_text()
                );
                self.publish(audio_ms, clock, phase);
            }
            Event::Partial { .. } => {
                self.transcript.update(event);
                self.publish(audio_ms, clock, phase);
            }
            Event::Eou { .. } => {}
        }
    }

    fn publish(&mut self, audio_ms: usize, clock: Instant, phase: &str) {
        let preview = self.transcript.preview();
        if preview != self.last_preview {
            let wall_ms = clock.elapsed().as_millis();
            if !preview.is_empty() {
                self.first_preview_ms.get_or_insert(wall_ms);
            }
            println!("audio_ms={audio_ms} wall_ms={wall_ms} {phase} preview={preview:?}");
            self.last_preview = preview;
        }
    }
}
