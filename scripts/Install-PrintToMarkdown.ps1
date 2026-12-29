#requires -Version 5.1
#requires -RunAsAdministrator
<#
.SYNOPSIS
    Installs the Print to Markdown virtual printer queue and prepares restricted spool/log folders.
.AUTHOR
    Jaco Smit & Google Gemini
.DATE
    2026-12-25
.NOTES
    Uses Windows' built-in signed 'Microsoft Print To PDF' driver on PORTPROMPT: so no custom
    kernel driver or WHQL attestation is required. Sets restrictive NTFS ACLs allowing only
    the current user, SYSTEM, and Administrators.
#>

[CmdletBinding()]
param(
    [string]$PrinterName = 'Print to Markdown',
    [string]$BaseDataDir = (Join-Path $env:LOCALAPPDATA 'PrintToMarkdown')
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$LogDir = Join-Path $BaseDataDir 'logs'
$SpoolDir = Join-Path $BaseDataDir 'spool'
$FailedDir = Join-Path $SpoolDir 'failed'
$LogFile = Join-Path $LogDir ("install-{0}.log" -f (Get-Date -Format 'yyyy-MM-dd'))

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

function Remove-OldLogs {
    param([string]$Directory, [int]$RetentionDays = 2)
    if (-not (Test-Path -LiteralPath $Directory)) { return }
    $cutoff = (Get-Date).AddDays(-$RetentionDays)
    Get-ChildItem -LiteralPath $Directory -Filter 'install-*.log' -File -ErrorAction SilentlyContinue |
        Where-Object { $_.LastWriteTime -lt $cutoff } |
        ForEach-Object { Remove-Item -LiteralPath $_.FullName -Force -ErrorAction SilentlyContinue }
}

function Set-RestrictedAcl {
    param([Parameter(Mandatory)][string]$Path)
    $currentUser = [System.Security.Principal.WindowsIdentity]::GetCurrent().Name
    $acl = Get-Acl -LiteralPath $Path
    $acl.SetAccessRuleProtection($true, $false)

    $existing = @($acl.Access)
    foreach ($rule in $existing) {
        [void]$acl.RemoveAccessRule($rule)
    }

    $inherit = [System.Security.AccessControl.InheritanceFlags]'ContainerInherit, ObjectInherit'
    $prop = [System.Security.AccessControl.PropagationFlags]::None
    $allow = [System.Security.AccessControl.AccessControlType]::Allow

    $principals = @(
        @{ Identity = $currentUser; Rights = [System.Security.AccessControl.FileSystemRights]::Modify },
        @{ Identity = 'NT AUTHORITY\SYSTEM'; Rights = [System.Security.AccessControl.FileSystemRights]::FullControl },
        @{ Identity = 'BUILTIN\Administrators'; Rights = [System.Security.AccessControl.FileSystemRights]::FullControl }
    )

    foreach ($p in $principals) {
        $rule = New-Object System.Security.AccessControl.FileSystemAccessRule(
            $p.Identity,
            $p.Rights,
            $inherit,
            $prop,
            $allow
        )
        $acl.AddAccessRule($rule)
    }

    Set-Acl -LiteralPath $Path -AclObject $acl
}

try {
    foreach ($dir in @($BaseDataDir, $LogDir, $SpoolDir, $FailedDir)) {
        if (-not (Test-Path -LiteralPath $dir)) {
            New-Item -ItemType Directory -Path $dir -Force | Out-Null
        }
    }

    Remove-OldLogs -Directory $LogDir -RetentionDays 2
    Write-Log -Level 'INFO' -Message "Initialising Print to Markdown setup under $BaseDataDir"

    foreach ($dir in @($BaseDataDir, $LogDir, $SpoolDir, $FailedDir)) {
        Set-RestrictedAcl -Path $dir
        Write-Log -Level 'INFO' -Message "Applied restrictive NTFS ACL to $dir"
    }

    $driverName = 'Microsoft Print To PDF'
    $driver = Get-PrinterDriver -Name $driverName -ErrorAction SilentlyContinue
    if (-not $driver) {
        throw "Required signed inbox driver '$driverName' is not installed. Enable 'Microsoft Print to PDF' in Windows Features first."
    }

    # Use a silent Windows Local File Port inside the restricted spool folder so
    # printing does NOT prompt "Save Print Output As PDF". The signed inbox
    # 'Microsoft Print To PDF' driver writes directly here, and the tray watcher
    # moves each job out immediately, converts it to .md, and prompts for the .md folder.
    $portName = Join-Path $SpoolDir 'incoming.pdf'
    if (-not (Get-PrinterPort -Name $portName -ErrorAction SilentlyContinue)) {
        Add-PrinterPort -Name $portName
        Write-Log -Level 'INFO' -Message "Created silent local file port: $portName"
    }

    $existingPrinter = Get-Printer -Name $PrinterName -ErrorAction SilentlyContinue
    if ($existingPrinter) {
        if ($existingPrinter.PortName -ne $portName) {
            Set-Printer -Name $PrinterName -PortName $portName -Comment 'Prints silently to the Print to Markdown spool watcher (outputs .md).'
            Write-Log -Level 'INFO' -Message "Updated printer queue '$PrinterName' from port '$($existingPrinter.PortName)' to silent file port '$portName'."
        }
        else {
            Write-Log -Level 'INFO' -Message "Printer queue '$PrinterName' already configured on silent file port '$portName'."
        }
    }
    else {
        Add-Printer -Name $PrinterName -DriverName $driverName -PortName $portName -Comment 'Prints silently to the Print to Markdown spool watcher (outputs .md).'
        Write-Log -Level 'INFO' -Message "Created printer queue '$PrinterName' using signed driver '$driverName' on silent file port '$portName'."
    }

    Write-Log -Level 'INFO' -Message "Setup complete. Print to '$PrinterName' and save PDFs into: $SpoolDir"

    # Add a "Send to -> Print to Markdown" Explorer shortcut for direct conversion
    # without re-printing or rasterising existing PDF/Office/image files.
    $appExe = Join-Path (Split-Path -Parent $PSScriptRoot) 'print-to-markdown.exe'
    if (-not (Test-Path -LiteralPath $appExe)) {
        $appExe = Join-Path (Split-Path -Parent $PSScriptRoot) 'dist\print-to-markdown.exe'
    }
    if (Test-Path -LiteralPath $appExe) {
        $sendToDir = Join-Path $env:APPDATA 'Microsoft\Windows\SendTo'
        if (Test-Path -LiteralPath $sendToDir) {
            $shortcutPath = Join-Path $sendToDir 'Print to Markdown.lnk'
            $wsh = New-Object -ComObject WScript.Shell
            $shortcut = $wsh.CreateShortcut($shortcutPath)
            $shortcut.TargetPath = $appExe
            $shortcut.IconLocation = "$appExe,0"
            $shortcut.WorkingDirectory = Split-Path -Parent $appExe
            $shortcut.Description = 'Convert file directly to Markdown (no re-printing)'
            $shortcut.Save()
            Write-Log -Level 'INFO' -Message "Created Send To shortcut: $shortcutPath"
        }
    }
}
catch {
    if (Test-Path -LiteralPath $LogDir) {
        Write-Log -Level 'ERROR' -Message $_.Exception.Message
    }
    else {
        Write-Error $_.Exception.Message
    }
    exit 1
}
