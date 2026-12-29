#requires -Version 5.1
<#
.SYNOPSIS
    Builds, tests, packages, and optionally signs Print to Markdown into a single installer EXE.
.AUTHOR
    Jaco Smit & Google Gemini
.DATE
    2026-12-26
.NOTES
    Produces an EDR-friendly Inno Setup installer EXE (no --onefile self-extractor, no UPX).
    Requires Rust (MSVC toolchain) and Inno Setup 6 (ISCC.exe).
#>

[CmdletBinding()]
param(
    [switch]$Sign,
    [string]$TimestampUrl = 'http://timestamp.digicert.com',
    [switch]$SkipTests
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$RepoRoot = Split-Path -Parent $PSScriptRoot
$LogDir = Join-Path $env:LOCALAPPDATA 'PrintToMarkdown\logs'
$LogFile = Join-Path $LogDir ("build-package-{0}.log" -f (Get-Date -Format 'yyyy-MM-dd'))

if (-not (Test-Path -LiteralPath $LogDir)) {
    New-Item -ItemType Directory -Path $LogDir -Force | Out-Null
}

# Prune build logs older than 2 days.
$Cutoff = (Get-Date).AddDays(-2)
Get-ChildItem -LiteralPath $LogDir -Filter 'build-package-*.log' -File -ErrorAction SilentlyContinue |
    Where-Object { $_.LastWriteTime -lt $Cutoff } |
    ForEach-Object { Remove-Item -LiteralPath $_.FullName -Force -ErrorAction SilentlyContinue }

function Write-Log {
    param(
        [Parameter(Mandatory)][string]$Level,
        [Parameter(Mandatory)][string]$Message
    )
    $stamp = (Get-Date).ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ')
    $line = "$stamp [$Level] $Message"
    Write-Host $line
    Add-Content -LiteralPath $LogFile -Value $line -Encoding UTF8
}

function Find-Iscc {
    $cmd = Get-Command 'ISCC.exe' -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    foreach ($candidate in @(
        (Join-Path $env:LOCALAPPDATA 'Programs\Inno Setup 6\ISCC.exe'),
        (Join-Path $env:LOCALAPPDATA 'Programs\Inno Setup 7\ISCC.exe'),
        'C:\Program Files (x86)\Inno Setup 6\ISCC.exe',
        'C:\Program Files\Inno Setup 6\ISCC.exe',
        'C:\Program Files (x86)\Inno Setup 7\ISCC.exe',
        'C:\Program Files\Inno Setup 7\ISCC.exe'
    )) {
        if (Test-Path -LiteralPath $candidate) { return $candidate }
    }
    return $null
}

function Invoke-CodeSign {
    param(
        [Parameter(Mandatory)][string]$FilePath,
        [Parameter(Mandatory)][string]$SignToolPath
    )
    Write-Log -Level 'INFO' -Message "Signing $FilePath"
    & $SignToolPath sign /fd SHA256 /tr $TimestampUrl /td SHA256 /a $FilePath
    if ($LASTEXITCODE -ne 0) {
        throw "signtool.exe failed while signing $FilePath (exit code $LASTEXITCODE)"
    }
    & $SignToolPath verify /pa /v $FilePath
    if ($LASTEXITCODE -ne 0) {
        throw "signtool.exe verification failed for $FilePath (exit code $LASTEXITCODE)"
    }
}

function Import-MsvcEnvironment {
    if (Get-Command 'link.exe' -ErrorAction SilentlyContinue) { return }
    foreach ($vc in @(
        'C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat',
        'C:\Program Files\Microsoft Visual Studio\2022\Community\VC\Auxiliary\Build\vcvars64.bat',
        'C:\Program Files\Microsoft Visual Studio\2022\Professional\VC\Auxiliary\Build\vcvars64.bat',
        'C:\Program Files\Microsoft Visual Studio\2022\Enterprise\VC\Auxiliary\Build\vcvars64.bat'
    )) {
        if (Test-Path -LiteralPath $vc) {
            cmd /c "`"$vc`" >nul && set" | ForEach-Object {
                if ($_ -match '^([^=]+)=(.*)$') {
                    Set-Item -Path "Env:$($matches[1])" -Value $matches[2]
                }
            }
            Write-Log -Level 'INFO' -Message "Loaded MSVC environment from $vc"
            return
        }
    }
}

Push-Location $RepoRoot
try {
    Write-Log -Level 'INFO' -Message "Starting Print to Markdown build and packaging in $RepoRoot"
    Import-MsvcEnvironment

    $cargoCmd = Get-Command 'cargo' -ErrorAction SilentlyContinue
    $cargoPath = if ($cargoCmd) {
        $cargoCmd.Source
    }
    elseif (Test-Path -LiteralPath (Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe')) {
        Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe'
    }
    else {
        $null
    }
    if (-not $cargoPath) {
        throw "Rust toolchain ('cargo') not found in PATH or $env:USERPROFILE\.cargo\bin. Install it first with: winget install Rustlang.Rustup"
    }
    $env:PATH = "$(Split-Path -Parent $cargoPath);$env:PATH"

    $iscc = Find-Iscc
    if (-not $iscc) {
        throw "Inno Setup 6 ('ISCC.exe') not found. Install it first with: winget install JRSoftware.InnoSetup"
    }

    $signTool = $null
    if ($Sign) {
        $st = Get-Command 'signtool.exe' -ErrorAction SilentlyContinue
        if (-not $st) {
            throw "'-Sign' was requested but 'signtool.exe' was not found in PATH (install Windows SDK)."
        }
        $signTool = $st.Source
    }

    if (-not $SkipTests) {
        Write-Log -Level 'INFO' -Message 'Running cargo fmt --check'
        & cargo fmt --check
        if ($LASTEXITCODE -ne 0) { throw "cargo fmt --check failed (exit code $LASTEXITCODE)" }

        Write-Log -Level 'INFO' -Message 'Running cargo clippy --all-targets -- -D warnings'
        & cargo clippy --all-targets -- -D warnings
        if ($LASTEXITCODE -ne 0) { throw "cargo clippy failed (exit code $LASTEXITCODE)" }

        Write-Log -Level 'INFO' -Message 'Running cargo test --release'
        & cargo test --release
        if ($LASTEXITCODE -ne 0) { throw "cargo test --release failed (exit code $LASTEXITCODE)" }
    }

    Write-Log -Level 'INFO' -Message 'Running cargo build --release'
    & cargo build --release
    if ($LASTEXITCODE -ne 0) { throw "cargo build --release failed (exit code $LASTEXITCODE)" }

    $appExe = Join-Path $RepoRoot 'target\release\print-to-markdown.exe'
    if (-not (Test-Path -LiteralPath $appExe)) {
        throw "Expected release binary not found: $appExe"
    }

    # Maintain an always-current standalone copy under dist\ for direct launching without reinstalling.
    $distDir = Join-Path $RepoRoot 'dist'
    if (-not (Test-Path -LiteralPath $distDir)) {
        New-Item -ItemType Directory -Path $distDir -Force | Out-Null
    }
    $distExe = Join-Path $distDir 'print-to-markdown.exe'
    Copy-Item -LiteralPath $appExe -Destination $distExe -Force
    Write-Log -Level 'INFO' -Message "Updated local latest binary: $distExe"

    if ($Sign -and $signTool) {
        Invoke-CodeSign -FilePath $appExe -SignToolPath $signTool
        foreach ($psFile in @(
            (Join-Path $RepoRoot 'scripts\Install-PrintToMarkdown.ps1'),
            (Join-Path $RepoRoot 'scripts\Uninstall-PrintToMarkdown.ps1')
        )) {
            Write-Log -Level 'INFO' -Message "Signing PowerShell script $psFile"
            $sig = Set-AuthenticodeSignature -FilePath $psFile -HashAlgorithm SHA256 -TimestampServer $TimestampUrl
            if ($sig.Status -ne 'Valid') {
                throw "Authenticode signing failed for $psFile (status: $($sig.Status))"
            }
        }
    }

    $issPath = Join-Path $RepoRoot 'packaging\print-to-markdown.iss'
    Write-Log -Level 'INFO' -Message "Compiling Inno Setup installer: $issPath"
    & $iscc $issPath
    if ($LASTEXITCODE -ne 0) { throw "ISCC.exe failed (exit code $LASTEXITCODE)" }

    $installerExe = Join-Path $RepoRoot 'packaging\Output\PrintToMarkdown-Setup-0.4.0.exe'
    if (-not (Test-Path -LiteralPath $installerExe)) {
        throw "Expected installer EXE not found: $installerExe"
    }

    if ($Sign -and $signTool) {
        Invoke-CodeSign -FilePath $installerExe -SignToolPath $signTool
    }

    Write-Log -Level 'INFO' -Message "Packaging complete: $installerExe"
}
catch {
    Write-Log -Level 'ERROR' -Message $_.Exception.Message
    exit 1
}
finally {
    Pop-Location
}
