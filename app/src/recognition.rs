use crate::ui::Event;
use asr_wav::{
    RecognitionModels, load_models_from,
    mic::{Capture, StopCapture, enqueue, recognize},
};
use std::{
    env,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread::{self, JoinHandle},
};

// Reserve several seconds for a slow decoding pass without blocking WASAPI.
const AUDIO_QUEUE_BLOCKS: usize = 640;

pub struct Recording {
    pub id: u64,
    pub stop: StopCapture,
    pub cancelled: Arc<AtomicBool>,
}

pub fn spawn(events: Sender<Event>) -> std::io::Result<(Sender<Recording>, JoinHandle<()>)> {
    let (commands, recordings) = mpsc::channel::<Recording>();
    let handle = thread::Builder::new()
        .name("recognition".into())
        .spawn(move || {
            let mut models = match model_dir()
                .and_then(|dir| load_models_from(&dir).map_err(|err| err.to_string()))
            {
                Ok(models) => models,
                Err(error) => {
                    let _ = events.send(Event::Unavailable(error));
                    return;
                }
            };
            let threads = thread::available_parallelism().map_or(1, |count| count.get().min(4));
            models.set_threads(threads);
            let _ = events.send(Event::Ready);
            run(&models, recordings, events);
        })?;
    Ok((commands, handle))
}

fn model_dir() -> Result<PathBuf, String> {
    let exe = env::current_exe().map_err(|error| error.to_string())?;
    let directory = exe
        .parent()
        .ok_or("Не удалось определить папку приложения")?;
    let sibling = directory.join("models");
    // A Cargo build can use the weights prepared by scripts/prepare.ps1.
    Ok(if sibling.exists() {
        sibling
    } else {
        directory
            .ancestors()
            .map(|dir| dir.join(".local/models"))
            .find(|dir| dir.is_dir())
            .unwrap_or(sibling)
    })
}

fn run(models: &RecognitionModels, recordings: Receiver<Recording>, events: Sender<Event>) {
    for recording in recordings {
        let id = recording.id;
        let result = record(models, recording, &events);
        if events.send(Event::Finished(id, result)).is_err() {
            break;
        }
    }
}

fn record(
    models: &RecognitionModels,
    recording: Recording,
    events: &Sender<Event>,
) -> Result<String, String> {
    let cancelled = || recording.cancelled.load(Ordering::Acquire);
    if cancelled() {
        return Ok(String::new());
    }
    let failed = Arc::new(AtomicBool::new(false));
    let (audio, blocks) = mpsc::sync_channel(AUDIO_QUEUE_BLOCKS);
    let (mut capture, format) = Capture::start_with_stop(
        recording.stop,
        move |block| enqueue(&audio, block, AUDIO_QUEUE_BLOCKS),
        || {},
        failed.clone(),
    )?;
    let mut last_preview = String::new();
    let result = recognize(
        models,
        &["ru"],
        blocks,
        format,
        || cancelled() || failed.load(Ordering::Acquire),
        |transcript, event, _| {
            if transcript.update(event).is_some() && !cancelled() {
                let preview = transcript.preview();
                if preview != last_preview {
                    last_preview.clone_from(&preview);
                    let _ = events.send(Event::Preview(recording.id, preview));
                }
            }
        },
    );
    capture.stop().map_err(|error| {
        if error.starts_with("audio queue overflow") {
            "Распознавание не успело обработать поступающий звук".to_owned()
        } else {
            error
        }
    })?;
    Ok(result.text)
}
