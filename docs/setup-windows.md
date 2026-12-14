# Подготовка Windows к сборке

Что нужно установить на Windows x64, чтобы собрать, проверить и упаковать KskVoiceType.

## Что нужно

| Компонент | Зачем |
| --- | --- |
| Git | Исходники проекта и закреплённая ревизия tinyasr |
| Visual Studio Build Tools 2022, набор «Разработка классических приложений на C++» (MSVC и Windows SDK) | Компоновщик и `rc.exe` для сборки EXE |
| Rust stable через rustup, цель `x86_64-pc-windows-msvc` | Компилятор проекта |
| Inno Setup 6 | Только для сборки установщика (`scripts/package.ps1`) |

## Установка

1. **Build Tools.** Скачай [vs_BuildTools.exe](https://aka.ms/vs/17/release/vs_BuildTools.exe) и установи набор C++. Нужны права администратора.

   ```powershell
   .\vs_BuildTools.exe --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended
   ```

2. **Rust.** Скачай `rustup-init.exe` с [rustup.rs](https://rustup.rs) и установи `stable` с целью `x86_64-pc-windows-msvc`. Установщик добавляет `%USERPROFILE%\.cargo\bin` в пользовательский `PATH`. Открытые терминалы и редакторы перезапусти.
3. **Inno Setup 6.** Скачай с [jrsoftware.org](https://jrsoftware.org/isdl.php). При упаковке передай путь к `ISCC.exe`, см. [сборку установщика](packaging.md).

## Сборка и тесты

Из корня репозитория в PowerShell. Первые две команды требуют интернета.

```powershell
.\scripts\prepare.ps1
cargo fetch --locked --target x86_64-pc-windows-msvc
cargo build --release --locked --offline --target x86_64-pc-windows-msvc -p kskvoicetype
cargo test --workspace --locked --offline --target x86_64-pc-windows-msvc
```

Последние две команды короче: `cargo rel` и `cargo t`, см. [короткие команды cargo](development.md#короткие-команды-cargo).

Если PowerShell отказывается запускать `prepare.ps1` из-за политики выполнения, разреши скрипты для текущего окна: `Set-ExecutionPolicy -Scope Process RemoteSigned`.

Что делать дальше: [сборка установщика](packaging.md), [карта кода и проверки](development.md).
