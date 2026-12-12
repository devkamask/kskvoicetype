# Build an offline installer from the exact project commit and pinned inputs.
[CmdletBinding()]
param(
    [Parameter(Mandatory)]
    [string] $Iscc,
    [string] $TinyasrPath = '.local/tinyasr'
)

$ErrorActionPreference = 'Stop'
$Iscc = (Resolve-Path -LiteralPath $Iscc).Path
$root = Split-Path $PSScriptRoot
$tinyasr = (Resolve-Path -LiteralPath (Join-Path $root $TinyasrPath)).Path
$target = 'x86_64-pc-windows-msvc'
$expectedTinyasr = 'e4faba513ab85def7327b09df39feb0edb06e3d6'
$modelHashes = [ordered]@{
    'en-ru-uk.tzf' = '78AB8BFDF294829DCC804EC9403283BB9CE4E69483EA59812C49EA5934B7EE69'
    'silero_vad.onnx' = 'F6F4407B41E05E277E7F5CFD9B9AE957B1DFE763C6076A934734C0B448E09B31'
}

function Invoke-Checked($executable) {
    & $executable @args
    if ($LASTEXITCODE -ne 0) {
        throw "$executable exited with code ${LASTEXITCODE}: $args"
    }
}

if (Invoke-Checked git -C $root status --porcelain --untracked-files=no) {
    throw 'Commit changes to tracked project files before building the installer.'
}
$commit = Invoke-Checked git -C $root rev-parse HEAD
if ((Invoke-Checked git -C $tinyasr rev-parse HEAD) -ne $expectedTinyasr) {
    throw 'Unexpected tinyasr revision. Run scripts/prepare.ps1.'
}
foreach ($name in $modelHashes.Keys) {
    $path = Join-Path $root ".local/models/$name"
    if ((Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash -ne $modelHashes[$name]) {
        throw "SHA-256 mismatch: $path"
    }
}

$stage = Join-Path $root ".local/packaging/build-$([guid]::NewGuid())"
$source = Join-Path $stage 'source'
$sourceTinyasr = Join-Path $source '.local/tinyasr'
$payload = Join-Path $stage 'payload'
$output = Join-Path $root 'target/installer'
$licenses = Join-Path $payload 'licenses'
New-Item -ItemType Directory -Force $sourceTinyasr, "$payload/models", $licenses, $output | Out-Null

# Export from Git and compile this same tree, so local files cannot enter the source archive.
Invoke-Checked git -C $root archive --format=tar "--output=$stage/project.tar" $commit
Invoke-Checked tar.exe -xf "$stage/project.tar" -C $source
$tinyasrPaths = @('Cargo.toml', 'LICENSE', 'src')
Invoke-Checked git -C $tinyasr diff --quiet $expectedTinyasr -- @tinyasrPaths
foreach ($relative in (Invoke-Checked git -C $tinyasr ls-tree -r --name-only $expectedTinyasr -- @tinyasrPaths)) {
    $destination = Join-Path $sourceTinyasr $relative
    New-Item -ItemType Directory -Force (Split-Path $destination) | Out-Null
    Copy-Item -LiteralPath (Join-Path $tinyasr $relative) -Destination $destination
}

Push-Location $source
try {
    $metadata = Invoke-Checked cargo metadata --format-version 1 --no-deps --locked --offline | ConvertFrom-Json
    $version = ($metadata.packages | Where-Object name -eq 'kskvoicetype').version
    $numericVersion = ($version -split '[-+]', 2)[0]
    $vendorConfig = Invoke-Checked cargo vendor --locked --offline vendor
    New-Item -ItemType Directory -Force .cargo | Out-Null
    Set-Content -Path .cargo/config.toml -Value $vendorConfig -Encoding ascii

    # Static CRT keeps the packaged EXE independent of the VC++ Redistributable.
    $previousRustFlags = $env:CARGO_ENCODED_RUSTFLAGS
    try {
        $env:CARGO_ENCODED_RUSTFLAGS = "-C$([char]31)target-feature=+crt-static"
        Invoke-Checked cargo build --release --locked --offline --target $target --target-dir "$stage/target" -p kskvoicetype
    } finally {
        $env:CARGO_ENCODED_RUSTFLAGS = $previousRustFlags
    }

    @(
        "KskVoiceType $version"
        "Project commit: $commit"
        "tinyasr commit: $expectedTinyasr"
        "Target: $target"
        (Invoke-Checked rustc --version)
        'Installed model SHA-256:'
        foreach ($name in $modelHashes.Keys) { "$($modelHashes[$name])  $name" }
    ) | Set-Content -Path BUILD-INFO.txt -Encoding ascii

    Copy-Item LICENSE "$licenses/KskVoiceType-GPL-3.0.txt"
    Copy-Item '.local/tinyasr/LICENSE' "$licenses/tinyasr-and-models-GPL-3.0.txt"
    Copy-Item 'packaging/THIRD-PARTY.md' "$licenses/THIRD-PARTY.md"
    Copy-Item (Join-Path (Split-Path $Iscc) 'license.txt') "$licenses/Inno-Setup.txt"
    foreach ($crate in Get-ChildItem -Directory vendor) {
        $notices = Get-ChildItem -File $crate.FullName -Include 'LICENSE*', 'COPYING*', 'NOTICE*' -Recurse
        foreach ($notice in $notices) {
            $relative = $notice.FullName.Substring($crate.FullName.Length + 1)
            $destination = Join-Path "$licenses/Cargo/$($crate.Name)" $relative
            New-Item -ItemType Directory -Force (Split-Path $destination) | Out-Null
            Copy-Item -LiteralPath $notice.FullName -Destination $destination
        }
    }
    Invoke-Checked tar.exe -czf "$payload/KskVoiceType-sources.tar.gz" -C $source .
} finally {
    Pop-Location
}

Copy-Item "$stage/target/$target/release/kskvoicetype.exe" $payload
foreach ($name in $modelHashes.Keys) {
    Copy-Item -LiteralPath (Join-Path $root ".local/models/$name") -Destination "$payload/models"
}
Invoke-Checked $Iscc "/DAppVersion=$version" "/DNumericVersion=$numericVersion" "/DPayloadDir=$payload" "/DArtifactDir=$output" "$source/packaging/KskVoiceType.iss"
$installer = Get-Item -LiteralPath "$output/KskVoiceType-$version-Setup-Win10-11-x64.exe"
$installer | Select-Object FullName, Length
Get-FileHash -LiteralPath $installer.FullName -Algorithm SHA256
