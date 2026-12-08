# Export the source SVG to the multi-size Windows icon used by the application.
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName WindowsBase, PresentationCore

$assets = Join-Path (Split-Path $PSScriptRoot) 'app/assets'
[xml]$svg = Get-Content -LiteralPath (Join-Path $assets 'microphone.svg') -Raw
$capsule = $svg.svg.rect
$stand = $svg.svg.path
$teal = [Windows.Media.BrushConverter]::new().ConvertFromString($capsule.fill)
$orange = [Windows.Media.BrushConverter]::new().ConvertFromString($stand.stroke)
$pen = [Windows.Media.Pen]::new($orange, [double]$stand.'stroke-width')
$pen.StartLineCap = $pen.EndLineCap = [Windows.Media.PenLineCap]::Round
$path = [Windows.Media.Geometry]::Parse($stand.d)
$rect = [Windows.Rect]::new([double]$capsule.x, [double]$capsule.y, [double]$capsule.width, [double]$capsule.height)
$radius = [double]$capsule.rx
$sourceSize = [double]($svg.svg.viewBox.Split(' ')[2])

$sizes = 16, 20, 24, 32, 48, 256
$frames = foreach ($size in $sizes) {
    $visual = [Windows.Media.DrawingVisual]::new()
    $draw = $visual.RenderOpen()
    $scale = $size / $sourceSize
    $draw.PushTransform([Windows.Media.ScaleTransform]::new($scale, $scale))
    $draw.DrawRoundedRectangle($teal, $null, $rect, $radius, $radius)
    $draw.DrawGeometry($null, $pen, $path)
    $draw.Close()
    $bitmap = [Windows.Media.Imaging.RenderTargetBitmap]::new($size, $size, 96, 96, [Windows.Media.PixelFormats]::Pbgra32)
    $bitmap.Render($visual)
    $encoder = [Windows.Media.Imaging.PngBitmapEncoder]::new()
    $encoder.Frames.Add([Windows.Media.Imaging.BitmapFrame]::Create($bitmap))
    $stream = [IO.MemoryStream]::new()
    try {
        $encoder.Save($stream)
        ,$stream.ToArray()
    } finally {
        $stream.Dispose()
    }
}

# ICO starts with a directory of frame sizes and offsets, followed by PNG data.
$file = [IO.File]::Create((Join-Path $assets 'microphone.ico'))
$writer = [IO.BinaryWriter]::new($file)
try {
    $writer.Write([uint16]0)
    $writer.Write([uint16]1)
    $writer.Write([uint16]$sizes.Count)
    $offset = 6 + 16 * $sizes.Count
    for ($index = 0; $index -lt $sizes.Count; $index++) {
        $dimension = [byte]($sizes[$index] % 256)
        $writer.Write([byte[]]@($dimension, $dimension, 0, 0, 1, 0, 32, 0))
        $writer.Write([uint32]$frames[$index].Length)
        $writer.Write([uint32]$offset)
        $offset += $frames[$index].Length
    }
    foreach ($frame in $frames) {
        $writer.Write([byte[]]$frame)
    }
} finally {
    $writer.Dispose()
}
