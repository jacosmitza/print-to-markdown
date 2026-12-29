#requires -Version 5.1
#requires -RunAsAdministrator
<#
.SYNOPSIS
    Removes the Print to Markdown virtual printer queue. Optionally removes local data folders.
.AUTHOR
    Jaco Smit & Google Gemini
.DATE
    2026-12-25
#>

[CmdletBinding()]
param(
    [string]$PrinterName = 'Print to Markdown',
    [string]$BaseDataDir = (Join-Path $env:LOCALAPPDATA 'PrintToMarkdown'),
    [switch]$RemoveData
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$LogDir = Join-Path $BaseDataDir 'logs'
$LogFile = Join-Path $LogDir ("uninstall-{0}.log" -f (Get-Date -Format 'yyyy-MM-dd'))

function Write-Log {
    param(
        [Parameter(Mandatory)][string]$Level,
        [Parameter(Mandatory)][string]$Message
    )
    $stamp = (Get-Date).ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ')
    $line = "$stamp [$Level] $Message"
    Write-Host $line
    if (Test-Path -LiteralPath $LogDir) {
        Add-Content -LiteralPath $LogFile -Value $line -Encoding UTF8
    }
}

try {
    if (-not (Test-Path -LiteralPath $LogDir) -and -not $RemoveData) {
        New-Item -ItemType Directory -Path $LogDir -Force | Out-Null
    }

    $printer = Get-Printer -Name $PrinterName -ErrorAction SilentlyContinue
    if ($printer) {
        $oldPort = $printer.PortName
        Remove-Printer -Name $PrinterName
        Write-Log -Level 'INFO' -Message "Removed printer queue '$PrinterName'."
        $localFilePort = Join-Path (Join-Path $BaseDataDir 'spool') 'incoming.pdf'
        if ($oldPort -eq $localFilePort -and (Get-PrinterPort -Name $oldPort -ErrorAction SilentlyContinue)) {
            Remove-PrinterPort -Name $oldPort -ErrorAction SilentlyContinue
            Write-Log -Level 'INFO' -Message "Removed silent local file port '$oldPort'."
        }
    }
    else {
        Write-Log -Level 'INFO' -Message "Printer queue '$PrinterName' was not present."
    }

    if ($RemoveData -and (Test-Path -LiteralPath $BaseDataDir)) {
        Remove-Item -LiteralPath $BaseDataDir -Recurse -Force
        Write-Host "Removed local data folder: $BaseDataDir"
    }
    else {
        Write-Log -Level 'INFO' -Message "Retained local data and logs at $BaseDataDir"
    }
}
catch {
    Write-Log -Level 'ERROR' -Message $_.Exception.Message
    exit 1
}
