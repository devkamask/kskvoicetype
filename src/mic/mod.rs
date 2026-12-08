mod wasapi;

pub use crate::audio::*;
pub use wasapi::{Capture, StopCapture};

use crate::{Transcript, new_session};
use std::sync::mpsc::{SyncSender, TrySendError};
use tinyasr::{Event, Models};

pub const QUEUE_BLOCKS: usize = 64;

pub fn enqueue(
    queue: &SyncSender<AudioBlock>,
    block: AudioBlock,
    capacity: usize,
) -> Result<(), String> {
    queue.try_send(block).map_err(|error| match error {
        TrySendError::Full(_) => format!("audio queue overflow ({capacity} blocks)"),
        TrySendError::Disconnected(_) => "recognition worker disconnected".into(),
    })
}

#[derive(Default)]
pub struct ResultText {
    pub input_frames: usize,
    pub discontinuities: usize,
    pub asr_samples: usize,
    pub peak: f32,
    pub text: String,
}

pub fn recognize(
    models: &Models,
    languages: &[&str],
    blocks: impl IntoIterator<Item = AudioBlock>,
    format: AudioFormat,
    cancelled: impl Fn() -> bool,
    mut on_event: impl FnMut(&mut Transcript, Event, &'static str),
) -> ResultText {
    let mut session = new_session(models, languages);
    let mut transcript = Transcript::default();
    let mut resampler = Resampler::new(format.rate);
    let mut result = ResultText::default();
    let mut output = Vec::new();
    let mut push = |samples: &[f32]| {
        result.asr_samples += samples.len();
        for &sample in samples {
            result.peak = result.peak.max(sample.abs());
        }
        for event in session.push(samples) {
            on_event(&mut transcript, event, "push");
        }
    };
    for block in blocks {
        if cancelled() {
            return ResultText::default();
        }
        // The first packet has no previous packet to be continuous with.
        if block.discontinuity && result.input_frames > 0 {
            result.discontinuities += 1;
        }
        result.input_frames += block.frames;
        output.clear();
        if let Some(data) = block.data {
            let mono = data
                .chunks_exact(format.frame_bytes())
                .map(|frame| format.mono(frame));
            resampler.push(mono, &mut output);
        } else {
            resampler.push(std::iter::repeat_n(0.0, block.frames), &mut output);
        }
        push(&output);
    }
    if cancelled() {
        return ResultText::default();
    }
    output.clear();
    resampler.finish(&mut output);
    push(&output);
    for event in session.finish() {
        on_event(&mut transcript, event, "finish");
    }
    result.text = transcript.final_text();
    result
}
