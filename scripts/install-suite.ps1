<#
.SYNOPSIS
    Installs Arklight and its Core Trio of open-source Rust desktop companions
    (Arke, Argus, FrameRust) directly from their official GitHub Releases.

.DESCRIPTION
    Downloads the latest Windows x64 release of each selected tool from GitHub:
      - Arklight  (Nezar-Mansour/arklight) — GPUI Launcher + Liquid Glass Bar & Snipper
      - Arke      (Koimsurai/Arke)         — Ultra-fast Rust File Manager & PC-wide index
      - Argus     (Ray-lea/Argus)          — Native Rust Task Manager & Process Monitor
      - FrameRust (aliumutidiz/frame-rust) — Lightweight Rust Live Wallpaper Engine

.EXAMPLE
    irm https://raw.githubusercontent.com/Nezar-Mansour/arklight/main/scripts/install-suite.ps1 | iex

.EXAMPLE
    .\install-suite.ps1 -SkipFrameRust
#>
[CmdletBinding()]
param(
    [switch]$OnlyCompanions,
    [switch]$SkipArke,
    [switch]$SkipArgus,
    [switch]$SkipFrameRust
)

$ErrorActionPreference = 'Stop'
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

$Headers = @{ 'User-Agent' = 'Arklight-Suite-Installer/1.1' }
$TempDir = Join-Path $env:TEMP 'arklight-suite-install'
New-Item -ItemType Directory -Force -Path $TempDir | Out-Null

function Get-LatestRelease {
    param([string]$Repo)
    $uri = "https://api.github.com/repos/$Repo/releases/latest"
    return Invoke-RestMethod -Uri $uri -Headers $Headers
}

function Select-WindowsAsset {
    param(
        [object[]]$Assets,
        [string]$Kind
    )
    $best = $null
    $bestScore = -1
    foreach ($a in $Assets) {
        $name = $a.name.ToLowerInvariant()
        if ($name -match '\.(sig|sha256|asc|pdb|zip|tar\.gz|dmg|appimage|deb|rpm)$' -or $name -match 'arm64|aarch64') {
            continue
        }
        $score = -1
        if ($Kind -eq 'arklight' -and $name -eq 'arklight.exe') {
            $score = 100
        } elseif ($name.EndsWith('.exe') -or $name.EndsWith('.msi')) {
            $score = 10
            if ($name -match 'setup|installer') { $score += 40 }
            if ($name -match 'x64|win64|amd64|x86_64') { $score += 20 }
            if ($name.EndsWith('.exe')) { $score += 5 }
        }
        if ($score -gt $bestScore) {
            $bestScore = $score
            $best = $a
        }
    }
    return $best
}

function Install-Arklight {
    Write-Host "`n[Arklight] Checking latest release..." -ForegroundColor Cyan
    $rel = Get-LatestRelease -Repo 'Nezar-Mansour/arklight'
    $asset = Select-WindowsAsset -Assets $rel.assets -Kind 'arklight'
    if (-not $asset) { throw 'Could not find arklight.exe in the latest Arklight release.' }

    $installDir = Join-Path $env:LOCALAPPDATA 'Programs\Arklight'
    New-Item -ItemType Directory -Force -Path $installDir | Out-Null
    $dest = Join-Path $installDir 'arklight.exe'

    Get-Process -Name arklight -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
    Start-Sleep -Milliseconds 300

    Write-Host "  Downloading Arklight $($rel.tag_name)..." -ForegroundColor Gray
    Invoke-WebRequest -Uri $asset.browser_download_url -Headers $Headers -OutFile $dest -UseBasicParsing

    Write-Host "  Installed to $dest" -ForegroundColor Green
    Start-Process -FilePath $dest
}

function Install-Companion {
    param(
        [string]$Name,
        [string]$Repo,
        [string[]]$DetectPaths
    )
    foreach ($p in $DetectPaths) {
        if ($p -and (Test-Path -LiteralPath $p -PathType Leaf)) {
            Write-Host "`n[$Name] Already installed at $p (skipping)." -ForegroundColor Green
            return
        }
    }
    Write-Host "`n[$Name] Checking latest release ($Repo)..." -ForegroundColor Cyan
    $rel = Get-LatestRelease -Repo $Repo
    $asset = Select-WindowsAsset -Assets $rel.assets -Kind $Name
    if (-not $asset) {
        Write-Warning "No Windows installer found in $Repo $($rel.tag_name). Visit https://github.com/$Repo/releases"
        return
    }
    $out = Join-Path $TempDir $asset.name
    Write-Host "  Downloading $($asset.name) ($($rel.tag_name))..." -ForegroundColor Gray
    Invoke-WebRequest -Uri $asset.browser_download_url -Headers $Headers -OutFile $out -UseBasicParsing
    Write-Host "  Launching $Name installer..." -ForegroundColor Yellow
    if ($out.EndsWith('.msi', [StringComparison]::OrdinalIgnoreCase)) {
        Start-Process -FilePath 'msiexec.exe' -ArgumentList @('/i', "`"$out`"") -Wait
    } else {
        Start-Process -FilePath $out -Wait
    }
    Write-Host "  Finished $Name." -ForegroundColor Green
}

Write-Host '=== Arklight Rust Desktop Suite Installer ===' -ForegroundColor Magenta

if (-not $OnlyCompanions) {
    Install-Arklight
}

if (-not $SkipArke) {
    Install-Companion -Name 'Arke' -Repo 'Koimsurai/Arke' -DetectPaths @(
        (Join-Path $env:LOCALAPPDATA 'Programs\Arke\arke.exe'),
        (Join-Path $env:ProgramFiles 'Arke\arke.exe')
    )
}

if (-not $SkipArgus) {
    Install-Companion -Name 'Argus' -Repo 'Ray-lea/Argus' -DetectPaths @(
        (Join-Path $env:ProgramFiles 'Argus\argus.exe'),
        (Join-Path $env:LOCALAPPDATA 'Programs\Argus\argus.exe'),
        (Join-Path $env:LOCALAPPDATA 'Argus\argus.exe')
    )
}

if (-not $SkipFrameRust) {
    Install-Companion -Name 'FrameRust' -Repo 'aliumutidiz/frame-rust' -DetectPaths @(
        (Join-Path $env:LOCALAPPDATA 'Programs\FrameRust\frame-rust.exe'),
        (Join-Path $env:LOCALAPPDATA 'Programs\FrameRust\FrameRust.exe'),
        (Join-Path $env:ProgramFiles 'FrameRust\frame-rust.exe'),
        (Join-Path $env:ProgramFiles 'FrameRust\FrameRust.exe')
    )
}

Write-Host "`nAll done! Press Alt+Space (or Win) to open Arklight, or type 'suite' anytime." -ForegroundColor Green
