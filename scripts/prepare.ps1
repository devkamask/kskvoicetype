# Fetch the pinned source and two model archives, then verify and unpack them.
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$repo = Join-Path $root '.local/tinyasr'
$revision = 'e4faba513ab85def7327b09df39feb0edb06e3d6'
$origin = 'https://github.com/dkaraush/tinyasr.git'
$hashes = [ordered]@{
    'en-ru-uk.tzf' = '5215D4E6C90B9C119F1267862D83833BA5B6EA9C28C5DF4EBEFE4265E26F2F53'
    'silero_vad.onnx' = '4F4FD094F7D05A852D037C5C190C91FD2C0B87047F4F788DA63AD7322E7FBC13'
}
function Invoke-Git {
    git -C $repo @args
    if ($LASTEXITCODE) { throw "git failed: $args" }
}
if (!(Test-Path "$repo/.git")) {
    New-Item -Force -ItemType Directory $repo | Out-Null
    Invoke-Git init
    Invoke-Git remote add origin $origin
}
if ((Invoke-Git remote get-url origin) -ne $origin) { throw "Unexpected origin in $repo" }
if (!(Test-Path "$repo/Cargo.toml") -or (Invoke-Git rev-parse HEAD) -ne $revision) {
    Invoke-Git sparse-checkout set --no-cone '/Cargo.toml' '/LICENSE' '/src/' '/models/en-ru-uk.tzf.gz' '/models/silero_vad.onnx.gz'
    Invoke-Git fetch --depth=1 --filter=blob:none origin $revision
    Invoke-Git checkout --detach $revision
}
if ((Invoke-Git status --porcelain --untracked-files=no)) { throw "Modified tinyasr checkout in $repo" }
$output = New-Item -Force -ItemType Directory (Join-Path $root '.local/models')
foreach ($name in $hashes.Keys) {
    $archive = "$repo/models/$name.gz"
    if ((Get-FileHash $archive).Hash -ne $hashes[$name]) { throw "SHA-256 mismatch: $archive" }
    $inputFile = [IO.File]::OpenRead($archive)
    try {
        $gzip = [IO.Compression.GZipStream]::new($inputFile, [IO.Compression.CompressionMode]::Decompress)
        try {
            $dest = [IO.File]::Create((Join-Path $output.FullName $name))
            try { $gzip.CopyTo($dest) } finally { $dest.Dispose() }
        } finally { $gzip.Dispose() }
    } finally { $inputFile.Dispose() }
    Get-FileHash (Join-Path $output.FullName $name) | Select-Object Hash, Path
}
