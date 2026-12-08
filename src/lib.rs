use std::{
    error::Error,
    fs,
    path::Path,
    time::{Duration, Instant},
};
use tinyasr::{Event, Files, Models, Options, Session, Word};

pub mod audio;
#[cfg(windows)]
pub mod mic;
pub mod wav;

pub use tinyasr::Models as RecognitionModels;

pub fn load_models() -> Result<Models, Box<dyn Error>> {
    load_models_from(Path::new(".local/models"))
}

pub fn load_models_from(model_dir: &Path) -> Result<Models, Box<dyn Error>> {
    let read = |name| {
        let path = model_dir.join(name);
        fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))
    };
    Ok(Models::load(Files {
        asr: &read("en-ru-uk.tzf")?,
        vad: &read("silero_vad.onnx")?,
    })?)
}

pub fn new_session<'m>(models: &'m Models, languages: &[&str]) -> Session<'m> {
    session_with_options(models, languages, Options::default())
}

pub fn session_with_options<'m>(
    models: &'m Models,
    languages: &[&str],
    mut options: Options,
) -> Session<'m> {
    let clock = Instant::now();
    options.clock = Some(Box::new(move || clock.elapsed().as_secs_f64()));
    Session::new(models, languages, options)
}

#[derive(Default)]
pub struct Transcript {
    committed: Vec<Word>,
    draft: Vec<Word>,
}

fn render(words: &[Word]) -> String {
    render_words(words)
}

fn render_words<'a>(words: impl IntoIterator<Item = &'a Word>) -> String {
    let mut text = String::new();
    for word in words {
        if !word.join && !text.is_empty() {
            text.push(' ');
        }
        text.push_str(&word.text);
    }
    text
}

impl Transcript {
    pub fn final_text(&self) -> String {
        render(&self.committed)
    }

    pub fn preview(&self) -> String {
        render_words(self.committed.iter().chain(&self.draft))
    }

    pub fn update(&mut self, event: Event) -> Option<&'static str> {
        Some(match event {
            Event::Partial { mut open, tail } => {
                open.extend(tail);
                self.draft = open;
                "Partial"
            }
            Event::Commit(words) => {
                self.committed.extend(words);
                self.draft.clear();
                "Commit"
            }
            Event::Replace(words) => {
                self.committed = words;
                self.draft.clear();
                "Replace"
            }
            Event::Language(_) | Event::Eou { .. } => return None,
        })
    }

    pub fn event(&mut self, event: Event, elapsed: Duration, phase: &str) -> bool {
        if let Event::Language(lang) = &event {
            println!("{} ms {phase} Language {lang}", elapsed.as_millis());
        }
        let Some(kind) = self.update(event) else {
            return false;
        };
        println!(
            "{} ms {phase} {kind} committed={:?} draft={:?}",
            elapsed.as_millis(),
            self.final_text(),
            render(&self.draft)
        );
        kind == "Partial" && !self.draft.is_empty()
    }
}
