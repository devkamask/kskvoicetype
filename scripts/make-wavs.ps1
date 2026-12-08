# Run in Windows PowerShell 5.1 with the Russian and English desktop voices.
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Speech
$audio = [System.Speech.AudioFormat.SpeechAudioFormatInfo]::new(16000, 'Sixteen', 'Mono')
$out = New-Item -Force -ItemType Directory (Join-Path $PSScriptRoot '../samples')
$synth = [System.Speech.Synthesis.SpeechSynthesizer]::new()
try {
    $ru = $synth.GetInstalledVoices() | ForEach-Object VoiceInfo | Where-Object Culture -like 'ru-*' | Select-Object -First 1
    $en = $synth.GetInstalledVoices() | ForEach-Object VoiceInfo | Where-Object Culture -like 'en-*' | Select-Object -First 1
    if (!$ru -or !$en) { throw 'Install Russian and English desktop speech voices.' }
    # Each sequence becomes a single WAV. Change voice at the language boundary.
    $cases = [ordered]@{
        ru = ,@($ru, 'Открой список заказов и покажи последний заказ.')
        en = ,@($en, 'Open the list of orders and show the last order.')
        mixed = @(@($ru, 'Открой'), @($en, 'pull request'), @($ru, 'в'), @($en, 'GitHub.'))
    }
    foreach ($name in $cases.Keys) {
        $prompt = [System.Speech.Synthesis.PromptBuilder]::new()
        foreach ($item in $cases[$name]) {
            $prompt.StartVoice($item[0].Name)
            $prompt.AppendText($item[1])
            $prompt.EndVoice()
        }
        $synth.SetOutputToWaveFile((Join-Path $out.FullName "$name.wav"), $audio)
        $synth.Speak($prompt)
        $synth.SetOutputToNull()
    }
} finally { $synth.Dispose() }
