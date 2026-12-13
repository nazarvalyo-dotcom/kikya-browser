$ErrorActionPreference = 'Stop'
$src = "C:\Users\nazar\Downloads\3e2e509a-f4a7-4bfd-8f69-89da7e51591b.png"
$root = "C:\Users\nazar\chromium-rust"
Add-Type -AssemblyName System.Drawing
$img = [System.Drawing.Bitmap]::FromFile($src)

function Resize-Png($size) {
  $bmp = New-Object System.Drawing.Bitmap($size, $size)
  $g = [System.Drawing.Graphics]::FromImage($bmp)
  $g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
  $g.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
  $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::HighQuality
  $g.DrawImage($img, 0, 0, $size, $size)
  $g.Dispose()
  $ms = New-Object System.IO.MemoryStream
  $bmp.Save($ms, [System.Drawing.Imaging.ImageFormat]::Png)
  $bytes = $ms.ToArray()
  $bmp.Dispose()
  $ms.Dispose()
  return $bytes
}

New-Item -ItemType Directory -Force "$root\assets" | Out-Null
[System.IO.File]::WriteAllBytes("$root\assets\icon.png", (Resize-Png 512))

$sizes = @(256, 128, 64, 48, 40, 32, 24, 20, 16)
$blobs = @{}
foreach ($s in $sizes) { $blobs[$s] = [byte[]]@(Resize-Png $s) }

$out = New-Object System.IO.MemoryStream
$bw = New-Object System.IO.BinaryWriter($out)
$bw.Write([uint16]0)
$bw.Write([uint16]1)
$bw.Write([uint16]$sizes.Count)
$offset = 6 + 16 * $sizes.Count
foreach ($s in $sizes) {
  $dim = if ($s -ge 256) { 0 } else { $s }
  $bw.Write([byte]$dim)
  $bw.Write([byte]$dim)
  $bw.Write([byte]0)
  $bw.Write([byte]0)
  $bw.Write([uint16]1)
  $bw.Write([uint16]32)
  $bw.Write([uint32]$blobs[$s].Length)
  $bw.Write([uint32]$offset)
  $offset += $blobs[$s].Length
}
foreach ($s in $sizes) { $bw.Write($blobs[$s]) }
$bw.Flush()
[System.IO.File]::WriteAllBytes("$root\icon.ico", $out.ToArray())
$img.Dispose()
"OK icon.ico $((Get-Item "$root\icon.ico").Length) bytes; assets/icon.png $((Get-Item "$root\assets\icon.png").Length) bytes"
