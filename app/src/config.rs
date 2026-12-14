use std::{
    env,
    error::Error,
    fs,
    io::{self, Write},
    path::PathBuf,
};
use windows_shared::keyboard::SHIFTS;

const DEFAULT: &str = "hotkey = \"Ctrl+Space\"\r\nhistory_limit = 5\r\n";

pub enum Hotkey {
    CtrlSpace,
    Custom(Vec<u16>),
}

pub struct Config {
    pub hotkey: Hotkey,
    pub history_limit: usize,
    pub debug_log: bool,
}

impl Config {
    pub fn load() -> Result<Self, Box<dyn Error>> {
        let dir = PathBuf::from(env::var_os("APPDATA").ok_or("Переменная APPDATA недоступна")?)
            .join("KskVoiceType");
        let path = dir.join("config.toml");
        let load = || -> Result<Self, Box<dyn Error>> {
            fs::create_dir_all(&dir)?;
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
            {
                Ok(mut file) => file.write_all(DEFAULT.as_bytes())?,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
            Ok(Self::parse(&fs::read_to_string(&path)?)?)
        };
        load().map_err(|error| format!("{}: {error}", path.display()).into())
    }

    // The app supports three flat TOML keys and an ASCII hotkey vocabulary.
    fn parse(text: &str) -> Result<Self, String> {
        let mut hotkey = None;
        let mut limit = None;
        let mut debug_log = None;
        for (index, raw) in text.trim_start_matches('\u{feff}').lines().enumerate() {
            let error = |reason| format!("строка {}: {reason}", index + 1);
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (key, value) = line
                .split_once('=')
                .ok_or_else(|| error("ожидался знак ="))?;
            let value = value.trim_start();
            match key.trim() {
                "hotkey" if hotkey.is_none() => {
                    let quote = value
                        .chars()
                        .next()
                        .filter(|c| matches!(c, '\'' | '"'))
                        .ok_or_else(|| error("hotkey должен быть строкой в кавычках"))?;
                    let (keys, tail) = value[1..]
                        .split_once(quote)
                        .ok_or_else(|| error("нет закрывающей кавычки"))?;
                    if !tail.trim().is_empty() && !tail.trim_start().starts_with('#') {
                        return Err(error("после строки ожидается комментарий или конец строки"));
                    }
                    hotkey = Some(match keys {
                        "Ctrl+Space" => Hotkey::CtrlSpace,
                        _ => Hotkey::Custom(parse_chord(keys).ok_or_else(|| {
                            error("hotkey: укажи Ctrl+Space или одну или две разные клавиши из LeftShift, RightShift, F1–F12")
                        })?),
                    });
                }
                "history_limit" if limit.is_none() => {
                    let number = value.split('#').next().unwrap().trim();
                    let digits = number.strip_prefix('+').unwrap_or(number);
                    if digits.is_empty()
                        || !digits.split('_').all(|group| {
                            !group.is_empty() && group.bytes().all(|byte| byte.is_ascii_digit())
                        })
                        || digits.starts_with('0')
                    {
                        return Err(error(
                            "history_limit должен быть положительным целым числом",
                        ));
                    }
                    limit = Some(
                        digits
                            .replace('_', "")
                            .parse::<usize>()
                            .map_err(|_| error("слишком большой history_limit"))?,
                    );
                }
                "debug_log" if debug_log.is_none() => {
                    debug_log = Some(
                        value
                            .split('#')
                            .next()
                            .unwrap()
                            .trim()
                            .parse::<bool>()
                            .map_err(|_| error("debug_log должен быть true или false"))?,
                    );
                }
                _ => return Err(error("неизвестный или повторяющийся параметр")),
            }
        }
        Ok(Self {
            hotkey: hotkey.unwrap_or(Hotkey::CtrlSpace),
            history_limit: limit.unwrap_or(5),
            debug_log: debug_log.unwrap_or(false),
        })
    }
}

fn parse_chord(text: &str) -> Option<Vec<u16>> {
    let keys: Vec<u16> = text
        .split('+')
        .map(|key| match key {
            "LeftShift" => Some(SHIFTS[0]),
            "RightShift" => Some(SHIFTS[1]),
            "F11" => Some(0x57),
            "F12" => Some(0x58),
            other => {
                let number = other.strip_prefix('F')?.parse::<u16>().ok()?;
                ((1..=10).contains(&number) && other == format!("F{number}"))
                    .then_some(0x3a + number)
            }
        })
        .collect::<Option<_>>()?;
    match keys.as_slice() {
        [_] => Some(keys),
        [first, second] if first != second => Some(keys),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_custom_chord() {
        let defaults = Config::parse(DEFAULT).unwrap();
        assert!(matches!(defaults.hotkey, Hotkey::CtrlSpace));
        assert_eq!(defaults.history_limit, 5);
        let fallback = Config::parse("history_limit = 7").unwrap();
        assert!(matches!(fallback.hotkey, Hotkey::CtrlSpace));
        assert_eq!(fallback.history_limit, 7);
        let legacy = Config::parse("hotkey = \"LeftShift+RightShift\"").unwrap();
        assert!(matches!(legacy.hotkey, Hotkey::Custom(keys) if keys == SHIFTS));
        let custom = Config::parse("hotkey = 'LeftShift+F8' # test\nhistory_limit = 2").unwrap();
        assert!(matches!(custom.hotkey, Hotkey::Custom(keys) if keys == [0x2a, 0x42]));
        assert_eq!(custom.history_limit, 2);
        assert!(Config::parse("hotkey = \"F8+F8\"").is_err());
        assert!(Config::parse("history_limit = 0").is_err());
    }

    #[test]
    fn debug_log_is_off_unless_enabled() {
        assert!(!Config::parse(DEFAULT).unwrap().debug_log);
        assert!(Config::parse("debug_log = true # test").unwrap().debug_log);
        assert!(!Config::parse("debug_log = false").unwrap().debug_log);
        assert!(Config::parse("debug_log = 1").is_err());
        assert!(Config::parse("debug_log = true\ndebug_log = true").is_err());
    }
}
