# Разработка KskVoiceType

Начни со [сборки и запуска](../README.md#сборка-из-исходников). Рабочее приложение — пакет `kskvoicetype` в [app](../app/Cargo.toml). В корне workspace находится пакет `asr-wav` с общей библиотекой распознавания и двумя консольными стендами. Команда `cargo run` из корня по умолчанию запускает WAV-стенд.

## Одна диктовка в коде

1. [keyboard.rs](../windows-stand/src/keyboard.rs) обрабатывает события Raw Input и состояние сочетания. [ui.rs](../app/src/ui.rs) на старте сессии запоминает исходное окно, запрашивает позицию ввода и запускает запись. При отпускании клавиши контроллер подаёт сигнал остановки.
2. [wasapi.rs](../src/mic/wasapi.rs) захватывает звук с микрофона Windows по умолчанию. [audio.rs](../src/audio.rs) приводит звук устройства к формату для ASR. Здесь стоит начать разбор форматов, частот и будущего выбора микрофона.
3. [recognition.rs](../app/src/recognition.rs) связывает захват с рабочим потоком распознавания. [lib.rs](../src/lib.rs) загружает модели, создаёт сессии tinyasr и собирает подтверждённые слова и текущую гипотезу в текст.
4. [placement.rs](../app/src/placement.rs) выбирает монитор и позицию окна по геометрии поля или каретки, с запасным положением внутри рабочей области. За отрисовкой и размерами текста смотри [draft.rs](../windows-stand/src/draft.rs). Порядок показа и скрытия окна задаёт [ui.rs](../app/src/ui.rs).
5. Контроллер сохраняет непустой итог в историю и обращается к [editor.rs](../app/src/editor.rs) для вставки. Здесь проверяют цель, выбирают способ отправки и прекращают ввод при потере поля. Общие операции с UI Automation и Unicode-вводом находятся в [target.rs](../windows-stand/src/target.rs). При частичной отправке нельзя повторять всю фразу.

## Где менять поведение

| Задача | Где искать |
|---|---|
| Значок и меню трея, выбор записи | [tray.rs](../app/src/tray.rs), обработка команды и история в [ui.rs](../app/src/ui.rs) |
| Настройки и сочетание клавиш | [config.rs](../app/src/config.rs), [keyboard.rs](../windows-stand/src/keyboard.rs) |
| Текущий русский режим и обработка ASR | [recognition.rs](../app/src/recognition.rs), [общая библиотека](../src/lib.rs) |
| Иконка и ресурсы EXE | [исходный SVG](../app/assets/microphone.svg), [экспорт ICO](../scripts/make-icon.ps1), [build.rs](../app/build.rs) |
| Установка, обновление, состав пакета | [package.ps1](../scripts/package.ps1), [сценарий Inno Setup](../packaging/KskVoiceType.iss), [инструкция по упаковке](packaging.md) |

## Тесты

После подготовки зависимостей запусти из корня проекта:

```powershell
cargo test --workspace --locked --offline --target x86_64-pc-windows-msvc
```

| Что проверяется | Где находится тест |
|---|---|
| Стандартное и изменённое сочетания, параметры конфига | [app/src/config.rs](../app/src/config.rs) |
| Остановка отправки порций после потери цели или частичной отправки | [app/src/editor.rs](../app/src/editor.rs) |
| Правый край, отрицательные координаты, DPI и запасная позиция | [app/src/placement.rs](../app/src/placement.rs) |
| Порядок, лимит и сохранение полного текста истории | [app/src/ui.rs](../app/src/ui.rs) |
| Первое отпускание Shift, оба порядка нажатия и повторный старт | [app.rs](../windows-stand/src/app.rs), [keyboard.rs](../windows-stand/src/keyboard.rs) |
| Ресемплирование 44,1 и 48 кГц, стерео WAV и остановка по времени | [audio.rs](../src/audio.rs), [main.rs WAV-стенда](../src/main.rs) |
| Заполненная очередь, ошибки и освобождение микрофона | [capture/tests.rs](../src/bin/asr-mic/capture/tests.rs), [wasapi.rs](../src/mic/wasapi.rs) |

Тесты с `#[ignore]` открывают реальный микрофон или требуют подготовленных моделей и прогона сигнала в реальном времени. Например, для проверки повторного открытия микрофона:

```powershell
cargo test -p asr-wav --lib --locked --offline --target x86_64-pc-windows-msvc an_external_stop_releases_the_microphone_for_the_next_recording -- --ignored
```

Фокус реального редактора, первую диктовку после запуска, перенос редактора между мониторами и установку на чистую Windows проверяют вручную. Сценарии и критерии собраны в [плане](plan.md); ожидаемое поведение описано в [архитектуре](architecture.md).

## Диагностические стенды

- **asr-wav** подаёт локальную запись блоками и показывает события распознавания. В [инструкции](asr-wav.md) есть команды запуска, контрольные суммы моделей и примеры для сравнения гипотез на одинаковом звуке. Синтетические WAV из [samples](../samples) можно восстановить [скриптом](../scripts/make-wavs.ps1).
- **asr-mic** проверяет диктовку с микрофона без трея и редактора. Собери его командой `cargo build --release --locked --offline --target x86_64-pc-windows-msvc --bin asr-mic`, запусти `target\x86_64-pc-windows-msvc\release\asr-mic.exe` и используй команды `start`, `stop`, `quit`.
- **windows-stand** проверяет клавиши, окно и вставку на заранее заданной фразе. Запуск из корня: `cargo run --release --locked --offline --manifest-path windows-stand/Cargo.toml --target-dir target --target x86_64-pc-windows-msvc`. Поставь каретку в редактор и удерживай оба Shift около двух секунд.
- **tinylid** — отдельный эксперимент с определением языка на WAV. Команды и параметры описаны в [README эксперимента](../experiments/tinylid/README.md).
