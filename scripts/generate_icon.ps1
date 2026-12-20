#Requires -Version 5.1
<#
.SYNOPSIS
    生成 ClassTools 程序图标与悬浮球图标（全部自绘，不依赖任何外部素材或网络资源）。

.DESCRIPTION
    图标风格：深色圆角底板（#14141E）+ 蓝色渐变内层（#3E5EF0 → #5C7CFF）
    + 白色时钟圆环与指针 + 12 点方向橙色提示点（#FFB020），外角透明。

    所有坐标按 1024×1024 的设计网格描述，先在 2 倍尺寸上作画再高质量缩小，
    保证边缘干净；16 / 24 像素使用简化画法（去掉指针、加粗表环），
    避免缩到 16px 后指针与表环糊成一团。

    输出（可重复执行，每次都完整覆盖）：
      assets\icon.png       256×256 程序图标（窗口图标、托盘图标共用）
      assets\icon.ico       16/24/32/48/64/128/256 多尺寸图标（build.rs 嵌入 exe，
                            ≥64px 用 PNG 压缩条目，小尺寸用 32 位 DIB 条目）
      assets\icon_ball.png  256×256 圆形透明底悬浮球图标（主体位于中心 80% 安全区）

.EXAMPLE
    pwsh -ExecutionPolicy Bypass -File scripts\generate_icon.ps1
#>
[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing

$RepoRoot = Split-Path -Parent $PSScriptRoot
$AssetsDir = Join-Path $RepoRoot 'assets'
New-Item -ItemType Directory -Path $AssetsDir -Force | Out-Null

# 设计网格：所有坐标都按 1024×1024 描述
$Design = 1024
# 超采样倍率（作画尺寸 = 1024 × 2）
$Super = 2
# icon.png 输出边长
$IconPngSize = 256
# icon_ball.png 输出边长
$BallPngSize = 256

# 配色
$ColorBack = [System.Drawing.ColorTranslator]::FromHtml('#14141E')
$ColorBlueTop = [System.Drawing.ColorTranslator]::FromHtml('#3E5EF0')
$ColorBlueBottom = [System.Drawing.ColorTranslator]::FromHtml('#5C7CFF')
$ColorWhite = [System.Drawing.Color]::White
$ColorOrange = [System.Drawing.ColorTranslator]::FromHtml('#FFB020')

# ---------------------------------------------------------------------------
# 通用绘图辅助
# ---------------------------------------------------------------------------

# 高质量画布
function New-Canvas([int]$Size) {
    $bitmap = [System.Drawing.Bitmap]::new($Size, $Size, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
    $graphics.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
    $graphics.CompositingQuality = [System.Drawing.Drawing2D.CompositingQuality]::HighQuality
    $graphics.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
    $graphics.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
    $graphics.Clear([System.Drawing.Color]::Transparent)
    return @{ Bitmap = $bitmap; Graphics = $graphics }
}

# 圆角矩形路径
function New-RoundedPath([float]$X, [float]$Y, [float]$W, [float]$H, [float]$R) {
    $path = [System.Drawing.Drawing2D.GraphicsPath]::new()
    $d = $R * 2
    $path.AddArc($X, $Y, $d, $d, 180, 90)
    $path.AddArc($X + $W - $d, $Y, $d, $d, 270, 90)
    $path.AddArc($X + $W - $d, $Y + $H - $d, $d, $d, 0, 90)
    $path.AddArc($X, $Y + $H - $d, $d, $d, 90, 90)
    $path.CloseFigure()
    return $path
}

# 圆头画笔
function New-RoundPen([System.Drawing.Color]$Color, [float]$Width) {
    $pen = [System.Drawing.Pen]::new($Color, $Width)
    $pen.StartCap = [System.Drawing.Drawing2D.LineCap]::Round
    $pen.EndCap = [System.Drawing.Drawing2D.LineCap]::Round
    $pen.LineJoin = [System.Drawing.Drawing2D.LineJoin]::Round
    return $pen
}

# 高质量缩小（保持 alpha）
function Resize-Bitmap([System.Drawing.Bitmap]$Source, [int]$Size) {
    $canvas = New-Canvas $Size
    $graphics = $canvas.Graphics
    $graphics.CompositingMode = [System.Drawing.Drawing2D.CompositingMode]::SourceCopy
    $destRect = [System.Drawing.Rectangle]::new(0, 0, $Size, $Size)
    $srcRect = [System.Drawing.Rectangle]::new(0, 0, $Source.Width, $Source.Height)
    $graphics.DrawImage($Source, $destRect, $srcRect, [System.Drawing.GraphicsUnit]::Pixel)
    $graphics.Dispose()
    return $canvas.Bitmap
}

# ---------------------------------------------------------------------------
# 程序图标：按 1024 网格作画，返回超采样后的母版
# ---------------------------------------------------------------------------

# $Simple：小尺寸简化画法（去掉指针，表环更粗，圆点更大）
function New-IconMaster([switch]$Simple) {
    $k = [float]$Super
    $canvas = New-Canvas ($Design * $Super)
    $g = $canvas.Graphics

    # 1. 深色圆角底板（外角透明）
    $backPath = New-RoundedPath (12 * $k) (12 * $k) (1000 * $k) (1000 * $k) (236 * $k)
    $backBrush = [System.Drawing.SolidBrush]::new($ColorBack)
    $g.FillPath($backBrush, $backPath)
    $backBrush.Dispose()
    $backPath.Dispose()

    # 2. 蓝色渐变内层
    $inner = [System.Drawing.RectangleF]::new(184 * $k, 184 * $k, 656 * $k, 656 * $k)
    $innerPath = New-RoundedPath $inner.X $inner.Y $inner.Width $inner.Height (164 * $k)
    $gradient = [System.Drawing.Drawing2D.LinearGradientBrush]::new($inner, $ColorBlueTop, $ColorBlueBottom, 45.0)
    $g.FillPath($gradient, $innerPath)
    $gradient.Dispose()
    $innerPath.Dispose()

    # 3. 白色时钟圆环
    $centerX = 512 * $k
    $centerY = 512 * $k
    $ringRadius = 180 * $k
    $ringWidth = if ($Simple) { 68 * $k } else { 56 * $k }
    $ringPen = New-RoundPen $ColorWhite $ringWidth
    $g.DrawEllipse($ringPen, ($centerX - $ringRadius), ($centerY - $ringRadius), ($ringRadius * 2), ($ringRadius * 2))

    if (-not $Simple) {
        # 4. 指针：指向 12 点与 4 点半方向
        $handPen = New-RoundPen $ColorWhite (56 * $k)
        $g.DrawLine($handPen, $centerX, $centerY, $centerX, (392 * $k))
        $g.DrawLine($handPen, $centerX, $centerY, (612 * $k), (612 * $k))
        $handPen.Dispose()
    }
    $ringPen.Dispose()

    # 5. 12 点方向橙色圆点（位于表环外侧上方）
    $dotRadius = if ($Simple) { 44 * $k } else { 32 * $k }
    $dotCenterY = if ($Simple) { 244 * $k } else { 264 * $k }
    $dotBrush = [System.Drawing.SolidBrush]::new($ColorOrange)
    $g.FillEllipse($dotBrush, ($centerX - $dotRadius), ($dotCenterY - $dotRadius), ($dotRadius * 2), ($dotRadius * 2))
    $dotBrush.Dispose()

    $g.Dispose()
    return $canvas.Bitmap
}

# ---------------------------------------------------------------------------
# ICO 组装：≥64px 使用 PNG 压缩条目，小尺寸使用 32 位 DIB 条目
# ---------------------------------------------------------------------------

# PNG 压缩条目
function New-PngPayload([System.Drawing.Bitmap]$Bitmap) {
    $stream = [System.IO.MemoryStream]::new()
    $Bitmap.Save($stream, [System.Drawing.Imaging.ImageFormat]::Png)
    $bytes = $stream.ToArray()
    $stream.Dispose()
    return , $bytes
}

# 32 位 DIB 条目（BITMAPINFOHEADER + 自下而上的 BGRA + 全 0 的 AND 掩码）
function New-DibPayload([System.Drawing.Bitmap]$Bitmap) {
    $size = $Bitmap.Width
    $pixelBytes = [byte[]]::new($size * $size * 4)
    $index = 0
    for ($y = $size - 1; $y -ge 0; $y--) {
        for ($x = 0; $x -lt $size; $x++) {
            $c = $Bitmap.GetPixel($x, $y)
            $pixelBytes[$index] = $c.B
            $pixelBytes[$index + 1] = $c.G
            $pixelBytes[$index + 2] = $c.R
            $pixelBytes[$index + 3] = $c.A
            $index += 4
        }
    }

    # AND 掩码：1bpp，行按 4 字节对齐；alpha 通道已表达透明，这里全 0
    $maskRow = [Math]::Floor(($size + 31) / 32) * 4
    $maskBytes = [byte[]]::new($maskRow * $size)

    $payload = [System.IO.MemoryStream]::new()
    $writer = [System.IO.BinaryWriter]::new($payload)
    $writer.Write([UInt32]40)
    $writer.Write([Int32]$size)
    $writer.Write([Int32]($size * 2))   # XOR + AND 两张图的高度
    $writer.Write([UInt16]1)
    $writer.Write([UInt16]32)
    $writer.Write([UInt32]0)            # BI_RGB
    $writer.Write([UInt32]($size * $size * 4 + $maskBytes.Length))
    $writer.Write([Int32]0)
    $writer.Write([Int32]0)
    $writer.Write([UInt32]0)
    $writer.Write([UInt32]0)
    $writer.Write($pixelBytes)
    $writer.Write($maskBytes)
    $writer.Flush()
    $bytes = $payload.ToArray()
    $writer.Dispose()
    $payload.Dispose()
    return , $bytes
}

# 写出 ICO 文件
function Write-Ico([string]$Path, $Frames) {
    $stream = [System.IO.MemoryStream]::new()
    $writer = [System.IO.BinaryWriter]::new($stream)

    # ICONDIR
    $writer.Write([UInt16]0)                 # reserved
    $writer.Write([UInt16]1)                 # type = icon
    $writer.Write([UInt16]$Frames.Count)     # count

    # 先算出各帧数据，再按顺序写目录项与数据
    $payloads = @()
    foreach ($frame in $Frames) {
        if ($frame.Png) {
            $payloads += , (New-PngPayload $frame.Bitmap)
        } else {
            $payloads += , (New-DibPayload $frame.Bitmap)
        }
    }

    $offset = 6 + 16 * $Frames.Count
    for ($i = 0; $i -lt $Frames.Count; $i++) {
        $size = $Frames[$i].Size
        $bytes = $payloads[$i]
        $dim = if ($size -ge 256) { 0 } else { $size }
        $writer.Write([Byte]$dim)
        $writer.Write([Byte]$dim)
        $writer.Write([Byte]0)      # 调色板颜色数
        $writer.Write([Byte]0)      # 保留
        $writer.Write([UInt16]1)    # 平面数
        $writer.Write([UInt16]32)   # 位深
        $writer.Write([UInt32]$bytes.Length)
        $writer.Write([UInt32]$offset)
        $offset += $bytes.Length
    }
    foreach ($bytes in $payloads) { $writer.Write($bytes) }
    $writer.Flush()
    [System.IO.File]::WriteAllBytes($Path, $stream.ToArray())
    $writer.Dispose()
    $stream.Dispose()
}

# ---------------------------------------------------------------------------
# 生成：程序图标
# ---------------------------------------------------------------------------

$iconMaster = New-IconMaster
$smallMaster = New-IconMaster -Simple

# icon.png（256×256）
$iconPng = Resize-Bitmap $iconMaster $IconPngSize
$iconPath = Join-Path $AssetsDir 'icon.png'
$iconPng.Save($iconPath, [System.Drawing.Imaging.ImageFormat]::Png)
$iconPng.Dispose()

# icon.ico（多尺寸）
$icoSizes = @(16, 24, 32, 48, 64, 128, 256)
$frames = @()
foreach ($size in $icoSizes) {
    # 16 / 24 用简化画法，其余用完整画法
    $source = if ($size -le 24) { $smallMaster } else { $iconMaster }
    $bitmap = Resize-Bitmap $source $size
    $frames += @{
        Size   = $size
        Bitmap = $bitmap
        Png    = ($size -ge 64)
    }
}

$icoPath = Join-Path $AssetsDir 'icon.ico'
Write-Ico $icoPath $frames
foreach ($frame in $frames) { $frame.Bitmap.Dispose() }
$iconMaster.Dispose()
$smallMaster.Dispose()

# ---------------------------------------------------------------------------
# 生成：悬浮球图标（圆形透明底，主体位于中心 80% 安全区）
# ---------------------------------------------------------------------------

$ballMaster = New-Canvas ($Design * $Super)
$bg = $ballMaster.Graphics
$bk = [float]$Super

# 整圆底板：直径 1000（1024 网格内留 12 边距），外侧完全透明
$circleRect = [System.Drawing.RectangleF]::new(12 * $bk, 12 * $bk, 1000 * $bk, 1000 * $bk)
$ballBrush = [System.Drawing.Drawing2D.LinearGradientBrush]::new($circleRect, $ColorBlueTop, $ColorBlueBottom, 55.0)
$bg.FillEllipse($ballBrush, $circleRect)
$ballBrush.Dispose()

# 时钟：圆心略低于几何中心，表环半径 248（占圆直径的 50%），整体落在安全区内
$ballCx = 512 * $bk
$ballCy = 528 * $bk
$ballRadius = 248 * $bk
$ballRing = New-RoundPen $ColorWhite (56 * $bk)
$bg.DrawEllipse($ballRing, ($ballCx - $ballRadius), ($ballCy - $ballRadius), ($ballRadius * 2), ($ballRadius * 2))
$ballHand = New-RoundPen $ColorWhite (56 * $bk)
$bg.DrawLine($ballHand, $ballCx, $ballCy, $ballCx, ($ballCy - $ballRadius + (32 * $bk)))
$bg.DrawLine($ballHand, $ballCx, $ballCy, ($ballCx + (160 * $bk)), ($ballCy + (160 * $bk)))
$ballHand.Dispose()
$ballRing.Dispose()

$ballDot = [System.Drawing.SolidBrush]::new($ColorOrange)
$ballDotR = 48 * $bk
$bg.FillEllipse($ballDot, ($ballCx - $ballDotR), ((176 * $bk) - $ballDotR), ($ballDotR * 2), ($ballDotR * 2))
$ballDot.Dispose()
$bg.Dispose()

$ballPng = Resize-Bitmap $ballMaster.Bitmap $BallPngSize
$ballPath = Join-Path $AssetsDir 'icon_ball.png'
$ballPng.Save($ballPath, [System.Drawing.Imaging.ImageFormat]::Png)
$ballPng.Dispose()
$ballMaster.Bitmap.Dispose()

Write-Host "已生成：$iconPath（$IconPngSize×$IconPngSize）"
Write-Host "已生成：$icoPath（尺寸 $($icoSizes -join '/')；≥64px 为 PNG 条目）"
Write-Host "已生成：$ballPath（$BallPngSize×$BallPngSize）"
