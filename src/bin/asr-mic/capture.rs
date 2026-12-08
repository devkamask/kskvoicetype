use asr_wav::{RecognitionModels as Models, load_models, mic::*};
use std::{
    error::Error,
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::Instant,
};

#[cfg(test)]
mod tests;

enum Notice {
    Start,
    Stop,
    Quit,
    Unknown,
    InputError(io::Error),
    CaptureFailed(u64),
}

pub fn run() -> Result<(), Box<dyn Error>> {
    println!("Loading local tinyasr models...");
    let models = load_models()?;
    let (notices, commands) = mpsc::channel();
    let input = notices.clone();
    thread::spawn(move || read_commands(input));
    println!("Commands: start, stop, quit (press Enter after each)");
    let mut id = 0;
    loop {
        match commands.recv()? {
            Notice::Start => {
                id += 1;
                if record(&models, &commands, &notices, id)? {
                    break;
                }
                println!("Ready. Type start to record.");
            }
            Notice::Quit => break,
            Notice::Stop => println!("No active recording."),
            Notice::Unknown => println!("Commands: start, stop, quit"),
            Notice::InputError(error) => return Err(error.into()),
            Notice::CaptureFailed(_) => {}
        }
    }
    Ok(())
}

fn read_commands(notices: Sender<Notice>) {
    for line in io::stdin().lines() {
        let notice = match line {
            Ok(line) => match line.trim() {
                "start" => Notice::Start,
                "stop" => Notice::Stop,
                "quit" => break,
                _ => Notice::Unknown,
            },
            Err(error) => {
                let _ = notices.send(Notice::InputError(error));
                return;
            }
        };
        if notices.send(notice).is_err() {
            return;
        }
    }
    let _ = notices.send(Notice::Quit);
}

fn record(
    models: &Models,
    commands: &Receiver<Notice>,
    notices: &Sender<Notice>,
    id: u64,
) -> Result<bool, Box<dyn Error>> {
    let (audio, blocks) = mpsc::sync_channel(QUEUE_BLOCKS);
    let failed = Arc::new(AtomicBool::new(false));
    let events = notices.clone();
    let started = Instant::now();
    let (mut capture, format) = match Capture::start(
        move |block| enqueue(&audio, block, QUEUE_BLOCKS),
        move || {
            let _ = events.send(Notice::CaptureFailed(id));
        },
        failed.clone(),
    ) {
        Ok(started) => started,
        Err(error) => {
            eprintln!("session {id} aborted: {error}");
            return Ok(false);
        }
    };
    println!(
        "session {id} WASAPI default input rate={} channels={} format={:?}{}",
        format.rate, format.channels, format.encoding, format.bits
    );
    println!("Recording. Type stop to finish.");

    thread::scope(|scope| {
        let worker = scope.spawn(|| {
            recognize(
                models,
                &["ru", "en"],
                blocks,
                format,
                || failed.load(Ordering::Acquire),
                |transcript, event, phase| {
                    transcript.event(event, started.elapsed(), phase);
                },
            )
        });
        let command = loop {
            match commands.recv() {
                Ok(Notice::CaptureFailed(failed)) if failed != id => {}
                Ok(Notice::Start) => println!("Already recording."),
                Ok(Notice::Unknown) => println!("Commands: start, stop, quit"),
                command => break command,
            }
        };
        // Wake WASAPI before waiting on the recognizer. The capture thread
        // drops the only sender so the worker can drain through end-of-stream.
        let capture_result = capture.stop();
        if capture_result.is_ok() {
            println!("Capture stopped. Finishing...");
        }
        let result = worker.join();
        match (capture_result, result) {
            (Err(error), _) => eprintln!("session {id} aborted: {error}"),
            (_, Err(_)) => eprintln!("session {id} aborted: recognition worker panicked"),
            (Ok(()), Ok(result)) => {
                if result.discontinuities > 0 {
                    eprintln!(
                        "session {id} warning: WASAPI audio discontinuities={}; transcript may be incomplete",
                        result.discontinuities
                    );
                }
                println!(
                    "session {id} input_frames={} asr_samples={} peak={:.6}",
                    result.input_frames, result.asr_samples, result.peak
                );
                println!("final={:?}", result.text);
            }
        }
        match command? {
            Notice::Quit => Ok(true),
            Notice::InputError(error) => Err(error.into()),
            _ => Ok(false),
        }
    })
}
