#Requires -Version 5.1
<#
.SYNOPSIS
    构建 ClassTools 发布物：便携 zip（以及可选的 Inno Setup 安装程序）。

.DESCRIPTION
    执行步骤：
      1. cargo build --release --offline（可用 -SkipBuild 跳过）
      2. 生成 dist\ClassTools-v<版本>-win64\（ClassTools.exe、README.md、LICENSE）
      3. 压缩为 dist\ClassTools-v<版本>-win64.zip，zip 根目录直接是文件（不额外套目录）
      4. 找到 ISCC.exe 时编译 installer\ClassTools.iss，输出到 dist

    版本号唯一来源是 Cargo.toml 的 [package] version；安装脚本通过 /DMyAppVersion 同步该版本。

.PARAMETER SkipBuild
    跳过 cargo build，直接使用 target\release\ClassTools.exe。

.PARAMETER SkipInstaller
    跳过 Inno Setup 编译（未安装 Inno Setup 6 时使用）。

.PARAMETER Version
    指定版本号（默认从 Cargo.toml 读取）。

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File scripts\package.ps1 -SkipBuild

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File scripts\package.ps1 -SkipInstaller
#>
[CmdletBinding()]
param(
    [switch]$SkipBuild,
    [switch]$SkipInstaller,
    [string]$Version
)

$ErrorActionPreference = 'Stop'

# 仓库根目录 = 本脚本所在目录（scripts）的上一级
$RepoRoot = Split-Path -Parent $PSScriptRoot
Set-Location -LiteralPath $RepoRoot

$ExeName = 'ClassTools.exe'
$ReleaseExe = Join-Path $RepoRoot "target\release\$ExeName"
$DistDir = Join-Path $RepoRoot 'dist'

# 从 Cargo.toml 读取版本号（只取 [package] 下的第一个 version 字段）
function Get-CargoVersion {
    $cargoToml = Join-Path $RepoRoot 'Cargo.toml'
    if (-not (Test-Path -LiteralPath $cargoToml)) {
        throw "未找到 Cargo.toml：$cargoToml"
    }
    foreach ($line in Get-Content -LiteralPath $cargoToml -Encoding UTF8) {
        if ($line -match '^\s*version\s*=\s*"([^"]+)"') {
            return $Matches[1]
        }
    }
    throw 'Cargo.toml 中没有找到 version 字段'
}

# 查找 Inno Setup 6 的编译器：常见安装目录 → PATH
function Find-Iscc {
    $candidates = @()
    if (${env:ProgramFiles(x86)}) {
        $candidates += (Join-Path ${env:ProgramFiles(x86)} 'Inno Setup 6\ISCC.exe')
    }
    if ($env:ProgramFiles) {
        $candidates += (Join-Path $env:ProgramFiles 'Inno Setup 6\ISCC.exe')
    }
    foreach ($candidate in $candidates) {
        if (Test-Path -LiteralPath $candidate) { return $candidate }
    }
    $command = Get-Command 'ISCC.exe' -CommandType Application -ErrorAction SilentlyContinue
    if ($command) { return $command.Source }
    return $null
}

# ---------------------------------------------------------------------------
# 版本号
# ---------------------------------------------------------------------------
if (-not $Version) { $Version = Get-CargoVersion }
$Version = $Version.Trim().TrimStart('v', 'V')
if ($Version -notmatch '^\d+\.\d+\.\d+$') {
    throw "版本号格式无效：$Version（应为 x.y.z）"
}
Write-Host "ClassTools 打包：版本 $Version" -ForegroundColor Cyan

# ---------------------------------------------------------------------------
# 1. release 构建
# ---------------------------------------------------------------------------
if ($SkipBuild) {
    Write-Host '跳过 cargo build（-SkipBuild）' -ForegroundColor Yellow
} else {
    Write-Host '执行 cargo build --release --offline' -ForegroundColor Cyan
    & cargo build --release --offline
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build 失败（退出码 $LASTEXITCODE）"
    }
}
if (-not (Test-Path -LiteralPath $ReleaseExe)) {
    throw "未找到 $ReleaseExe，请先执行 cargo build --release"
}

# ---------------------------------------------------------------------------
# 2. 便携目录（只清理本次同名产物，不动 dist 下的其他文件）
# ---------------------------------------------------------------------------
$BaseName = "ClassTools-v$Version-win64"
$StageDir = Join-Path $DistDir $BaseName
$ZipPath = Join-Path $DistDir "$BaseName.zip"
$SetupPath = Join-Path $DistDir "$BaseName-Setup.exe"

New-Item -ItemType Directory -Path $DistDir -Force | Out-Null
if (Test-Path -LiteralPath $StageDir) {
    Remove-Item -LiteralPath $StageDir -Recurse -Force
}
New-Item -ItemType Directory -Path $StageDir | Out-Null

Copy-Item -LiteralPath $ReleaseExe -Destination $StageDir
foreach ($doc in @('README.md', 'LICENSE')) {
    $source = Join-Path $RepoRoot $doc
    if (-not (Test-Path -LiteralPath $source)) {
        throw "缺少发布文件：$source"
    }
    Copy-Item -LiteralPath $source -Destination $StageDir
}
Write-Host "已生成便携目录：$StageDir" -ForegroundColor Cyan

# ---------------------------------------------------------------------------
# 3. 便携 zip：-Path 带通配符，保证条目直接位于 zip 根目录
# ---------------------------------------------------------------------------
if (Test-Path -LiteralPath $ZipPath) {
    Remove-Item -LiteralPath $ZipPath -Force
}
Compress-Archive -Path (Join-Path $StageDir '*') -DestinationPath $ZipPath -CompressionLevel Optimal -Force
Write-Host "已生成便携 zip：$ZipPath" -ForegroundColor Cyan

# 校验 zip 条目：必须只有根目录下的文件，且包含程序与文档
Add-Type -AssemblyName System.IO.Compression.FileSystem
$archive = [System.IO.Compression.ZipFile]::OpenRead($ZipPath)
try {
    $entries = @($archive.Entries | ForEach-Object { $_.FullName })
} finally {
    $archive.Dispose()
}
foreach ($required in @($ExeName, 'README.md', 'LICENSE')) {
    if ($entries -notcontains $required) {
        throw "zip 根目录缺少 $required，实际条目：$($entries -join ', ')"
    }
}
$nested = @($entries | Where-Object { $_ -match '/' })
if ($nested.Count -gt 0) {
    throw "zip 内不应包含子目录：$($nested -join ', ')"
}

# ---------------------------------------------------------------------------
# 4. 安装程序（Inno Setup 6）
# ---------------------------------------------------------------------------
if ($SkipInstaller) {
    Write-Host '跳过 Inno Setup 编译（-SkipInstaller）' -ForegroundColor Yellow
} else {
    $iscc = Find-Iscc
    if (-not $iscc) {
        Write-Warning '未找到 Inno Setup 6 的 ISCC.exe，已跳过安装包编译。'
        Write-Host '安装 Inno Setup 6 后执行（在仓库根目录）：' -ForegroundColor Yellow
        Write-Host ('  "{0}" /DMyAppVersion={1} installer\ClassTools.iss' -f 'C:\Program Files (x86)\Inno Setup 6\ISCC.exe', $Version) -ForegroundColor Yellow
        Write-Host '或安装后重新执行：powershell -ExecutionPolicy Bypass -File scripts\package.ps1 -SkipBuild' -ForegroundColor Yellow
    } else {
        $issPath = Join-Path $RepoRoot 'installer\ClassTools.iss'
        if (-not (Test-Path -LiteralPath $issPath)) {
            throw "缺少安装脚本：$issPath"
        }
        Write-Host "编译安装程序：$iscc" -ForegroundColor Cyan
        & $iscc "/DMyAppVersion=$Version" $issPath
        if ($LASTEXITCODE -ne 0) {
            throw "ISCC 编译失败（退出码 $LASTEXITCODE）"
        }
        if (-not (Test-Path -LiteralPath $SetupPath)) {
            throw "未生成安装包：$SetupPath"
        }
    }
}

# ---------------------------------------------------------------------------
# 结果
# ---------------------------------------------------------------------------
Write-Host ''
Write-Host '打包完成：' -ForegroundColor Green
Write-Host "  目录：$StageDir"
foreach ($file in @($ZipPath, $SetupPath)) {
    if (Test-Path -LiteralPath $file) {
        $size = (Get-Item -LiteralPath $file).Length
        Write-Host ('  文件：{0}（{1:N0} 字节）' -f $file, $size)
    }
}
