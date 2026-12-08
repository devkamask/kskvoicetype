# Проверка языка диктовки на WAV

Стенд собирается из отдельного манифеста. Он использует подготовленные для проекта tinyasr и Silero VAD. Для определения языка нужен tinylid той ревизии, которую закрепляет Telegram Desktop 7.5.1. Команды выполняются в PowerShell из корня проекта.

```powershell
$rev = 'dc720ee2289ff0cbf5959a888294be1b928ac072'
$zip = '.local/tinylid.zip'
curl.exe --fail --location --output $zip "https://codeload.github.com/dkaraush/tinylid/zip/$rev"
tar -xf $zip -C .local
$archive = ".local/tinylid-$rev/tinylid.bin.gz"
if ((Get-FileHash $archive).Hash -ne 'BDBE2AA4284E50A3E925E9D691288DFC1A5E30AE17A4239683029A191BA773C5') {
    throw 'Unexpected tinylid model SHA-256'
}
$inputStream = [IO.File]::OpenRead($archive)
$gzip = [IO.Compression.GZipStream]::new($inputStream, [IO.Compression.CompressionMode]::Decompress)
try {
    $outputStream = [IO.File]::Create('.local/models/tinylid.bin')
    try { $gzip.CopyTo($outputStream) } finally { $outputStream.Dispose() }
} finally {
    $gzip.Dispose()
}

cargo build --release --locked --offline --manifest-path experiments/tinylid/Cargo.toml --target-dir target/tinylid-experiment --target x86_64-pc-windows-msvc
$exe = './target/tinylid-experiment/x86_64-pc-windows-msvc/release/asr-lid-wav.exe'
& $exe .local/live-ru.wav 2280 2580 2600 4280
& $exe .local/live-mixed.wav 2120 2440 2680
& $exe .local/live-en.wav 1200 1400 1600 1800 3600
& $exe --exact .local/live-en.wav 1400 3600
foreach ($sample in 'ru', 'mixed', 'en') {
    & $exe --baseline ".local/live-$sample.wav"
    & $exe --route ".local/live-$sample.wav"
}
```

`END_MS` задаёт конец отрезка от начала WAV. `raw` показывает вероятности на полном отрезке. `speech` показывает их после удаления тихих участков с сохранением полей вокруг активных кадров. `active_ms` считает только кадры выше порога энергии. `lid_ms` измеряет вызов модели и исключает чтение файла, преобразование WAV и оценку энергии. Вероятности `ru` и `en` взяты из полного распределения по меткам модели.

`--baseline` воспроизводит прежний двуязычный режим. `--route` начинает в `ru` и проверяет накопленный звук раз в 200 мс, когда меняется длительность активных кадров. При `en ≥ 0,50` и хотя бы 450 мс активного звука стенд один раз создаёт английскую сессию и переигрывает звук с начала. Оба режима используют `beam = 4` и четыре потока tinyasr. Порог подобран по трём локальным WAV и требует проверки на других записях.
