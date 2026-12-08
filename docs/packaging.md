# Сборка установщика для Windows 11 x64

Для упаковки нужны Git, Rust с целью `x86_64-pc-windows-msvc`, MSVC Build Tools с Windows SDK, системный `tar.exe` и [Inno Setup 6.7.4](https://github.com/jrsoftware/issrc/releases/tag/is-6_7_4). Для `1.0.0-rc.1` использован Rust 1.100.1.

Один раз из корня репозитория подготовь закреплённую ревизию tinyasr, модели и кэш Cargo. Для этого шага нужен интернет.

```powershell
.\scripts\prepare.ps1
cargo fetch --locked --target x86_64-pc-windows-msvc
```

Перейди на нужный коммит, убедись, что в отслеживаемых файлах нет незакоммиченных правок, и запусти упаковку. Передай свой путь к `ISCC.exe`.

```powershell
.\scripts\package.ps1 -Iscc "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe"
```

Установщик появится в `target/installer`. Сценарий выведет его размер и SHA‑256. Для сборки создаётся отдельная директория в `.local/packaging`. Архив исходит из того же дерева, из которого компилируется EXE. Контрольная сумма установщика может измениться при повторной сборке из-за временных меток и путей инструментов.

## Сборка приложения из вложенного архива

Распакуй `KskVoiceType-sources.tar.gz` в пустой каталог и открой в нём PowerShell. `BUILD-INFO.txt` содержит коммиты, версию Rust и суммы моделей. Cargo использует вложенные исходники tinyasr и `vendor/`.

```powershell
$env:RUSTFLAGS = '-C target-feature=+crt-static'
cargo build --release --locked --offline --target x86_64-pc-windows-msvc -p kskvoicetype
Remove-Item Env:RUSTFLAGS
```

Для запуска распакованного приложения скопируй папку `models` из установленной программы рядом с собранным EXE.

## Установка и обновление

Установи EXE и открой KskVoiceType через «Пуск». Файлы программы расположены в `%LOCALAPPDATA%\Programs\KskVoiceType`. Приложение создаёт `%APPDATA%\KskVoiceType\config.toml` при первом запуске. При обновлении и удалении конфиг остаётся на месте.

Если установщик обнаружит запущенный KskVoiceType, выбери «Выход» в меню значка микрофона и продолжи установку. Для удаления открой «Параметры → Приложения → Установленные приложения».
