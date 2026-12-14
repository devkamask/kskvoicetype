# Подготовка Windows к сборке

Установлено 14 декабря 2026 на Windows 10 Enterprise LTSC 2021 (x64, сборка 19044). `winget` на этой системе нет, поэтому установщики скачиваются с сайтов вручную.

## Что установлено

| Компонент | Версия | Где |
| --- | --- | --- |
| Git | 2.56.1 | в `PATH` |
| Visual Studio Build Tools 2022 | 17.14 (17.14.46) | `C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools` |
| MSVC, Windows SDK | 14.44, 10.0.26100 | из Build Tools |
| rustup | 1.29.3 | `%USERPROFILE%\.cargo`, `%USERPROFILE%\.rustup` |
| Rust | stable, на момент установки 1.100.1, цель `x86_64-pc-windows-msvc` | из rustup |
| Inno Setup | 6.7.4 | `C:\Program Files (x86)\Inno Setup 6\ISCC.exe` |

## Установка

1. **Build Tools.** Скачай [vs_BuildTools.exe](https://aka.ms/vs/17/release/vs_BuildTools.exe) и запусти с нужным набором компонентов. Нужны права администратора.

   ```powershell
   .\vs_BuildTools.exe --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended
   ```

2. **Rust.** Скачай `rustup-init.exe` с [rustup.rs](https://rustup.rs) и установи `stable` с целью `x86_64-pc-windows-msvc`. Установщик добавляет `%USERPROFILE%\.cargo\bin` в пользовательский `PATH`. Открытые терминалы и редакторы перезапусти.
3. **Inno Setup 6.7.4.** Скачай с [jrsoftware.org](https://jrsoftware.org/isdl.php) (или возьми [релиз 6.7.4](https://github.com/jrsoftware/issrc/releases/tag/is-6_7_4)). Нужен для `scripts/package.ps1`.

## Сборка и тесты

Из корня репозитория в PowerShell. Первые две команды требуют интернета.

```powershell
.\scripts\prepare.ps1
cargo fetch --locked --target x86_64-pc-windows-msvc
cargo build --release --locked --offline --target x86_64-pc-windows-msvc -p kskvoicetype
cargo test --workspace --locked --offline --target x86_64-pc-windows-msvc
```

Если PowerShell отказывается запускать `prepare.ps1` из-за политики выполнения, разреши скрипты для текущего окна: `Set-ExecutionPolicy -Scope Process RemoteSigned`.

Что делать дальше: [сборка установщика](packaging.md), [карта кода и проверки](development.md).

## Установка на этой машине

После 1.0.0 установщик ставится на Windows 10 1703 и новее (`MinVersion=10.0.15063` в [KskVoiceType.iss](../packaging/KskVoiceType.iss)), в том числе на LTSC 2021 (19044). Установщик 1.0.0 требует 22H2 и сюда не ставится.
