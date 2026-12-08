use super::*;
use asr_wav::mic::{ASR_RATE, Encoding};
use std::time::Duration;

#[test]
fn full_queue_returns_a_failure_instead_of_waiting() {
    let (sender, receiver) = mpsc::sync_channel(QUEUE_BLOCKS);
    for _ in 0..QUEUE_BLOCKS {
        enqueue(
            &sender,
            AudioBlock {
                frames: 1,
                discontinuity: false,
                data: None,
            },
            QUEUE_BLOCKS,
        )
        .unwrap();
    }
    let result = enqueue(
        &sender,
        AudioBlock {
            frames: 1,
            discontinuity: false,
            data: None,
        },
        QUEUE_BLOCKS,
    );
    assert_eq!(result.unwrap_err(), "audio queue overflow (64 blocks)");
    drop(sender);
    assert_eq!(receiver.into_iter().count(), QUEUE_BLOCKS);
}

#[test]
#[ignore = "opens the default Windows microphone"]
fn queue_overflow_closes_the_live_capture() {
    let (sender, _unread) = mpsc::sync_channel(QUEUE_BLOCKS);
    let (failure, notice) = mpsc::channel();
    let failed = Arc::new(AtomicBool::new(false));
    let (mut capture, _) = Capture::start(
        move |block| enqueue(&sender, block, QUEUE_BLOCKS),
        move || {
            let _ = failure.send(());
        },
        failed.clone(),
    )
    .unwrap();
    notice.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(failed.load(Ordering::Acquire));
    assert_eq!(
        capture.stop().unwrap_err(),
        "audio queue overflow (64 blocks)"
    );
}

#[test]
#[ignore = "requires prepared tinyasr models and runs both signals in real time"]
fn recognizes_paused_synthetic_speech_through_both_device_formats() {
    let models = load_models().unwrap();
    let mut wav = hound::WavReader::open("samples/en.wav").unwrap();
    let mut speech: Vec<i16> = wav.samples().collect::<Result<_, _>>().unwrap();
    let last_voice = speech
        .iter()
        .rposition(|sample| sample.unsigned_abs() > 32)
        .unwrap();
    speech.truncate(last_voice + 1);
    // Insert a pause in a quiet window before the end of the known fixture.
    let window = 320;
    let quiet = speech
        .chunks_exact(window)
        .enumerate()
        .take(106)
        .skip(98)
        .min_by_key(|(_, samples)| {
            samples
                .iter()
                .map(|sample| u64::from(sample.unsigned_abs()))
                .sum::<u64>()
        })
        .unwrap()
        .0
        * window
        + window / 2;
    speech.splice(quiet..quiet, std::iter::repeat_n(0, 8_000));

    for (rate, encoding, bits) in [(44_100, Encoding::Pcm, 16), (48_000, Encoding::Float, 32)] {
        let format = AudioFormat {
            rate,
            encoding,
            bits,
            channels: 2,
        };
        let frames = (speech.len() as u64 * u64::from(rate)).div_ceil(ASR_RATE) as usize;
        let (sender, blocks) = mpsc::sync_channel(QUEUE_BLOCKS);
        let failed = AtomicBool::new(false);
        let started = Instant::now();
        let result = thread::scope(|scope| {
            scope.spawn(|| {
                let sender = sender;
                for offset in (0..frames).step_by(487) {
                    let end = (offset + 487).min(frames);
                    let mut data = Vec::with_capacity((end - offset) * format.frame_bytes());
                    for i in offset..end {
                        let position = i as f64 * ASR_RATE as f64 / f64::from(rate);
                        let index = position as usize;
                        let first = f32::from(speech[index]);
                        let next = f32::from(speech.get(index + 1).copied().unwrap_or(0));
                        let sample = first + (next - first) * position.fract() as f32;
                        for channel_gain in [1.0, 0.5] {
                            let sample = sample * channel_gain;
                            match encoding {
                                Encoding::Pcm => {
                                    data.extend_from_slice(&(sample as i16).to_le_bytes())
                                }
                                Encoding::Float => {
                                    data.extend_from_slice(&(sample / 32768.0).to_le_bytes())
                                }
                            }
                        }
                    }
                    let due = Duration::from_secs_f64(end as f64 / f64::from(rate));
                    thread::sleep(due.saturating_sub(started.elapsed()));
                    enqueue(
                        &sender,
                        AudioBlock {
                            frames: end - offset,
                            discontinuity: offset == 0 || offset == 487 * 150,
                            data: Some(data),
                        },
                        QUEUE_BLOCKS,
                    )
                    .unwrap();
                }
                // Dropping the audio sender here is the production stop path.
            });
            recognize(
                &models,
                &["ru", "en"],
                blocks,
                format,
                || failed.load(Ordering::Acquire),
                |transcript, event, phase| {
                    transcript.event(event, started.elapsed(), phase);
                },
            )
        });
        println!(
            "synthetic {rate} Hz input_frames={} asr_samples={} final={:?}",
            result.input_frames, result.asr_samples, result.text
        );
        assert_eq!(result.input_frames, frames);
        assert_eq!(result.discontinuities, 1);
        assert_eq!(result.asr_samples, speech.len());
        let words: Vec<_> = result
            .text
            .split(|c: char| !c.is_alphanumeric())
            .filter(|word| !word.is_empty())
            .map(str::to_ascii_lowercase)
            .collect();
        assert_eq!(
            words.join(" "),
            "open the list of orders and show the last order"
        );
    }
}
