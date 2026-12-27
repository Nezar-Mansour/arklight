# Installs the release build for this user and starts it at logon.
# Run it from a normal terminal: a packaged (MSIX) app has its own private copy of %LOCALAPPDATA%.
# -Build quick installs the one from `cargo build --profile quick`.
param([ValidateSet('release', 'quick')][string]$Build = 'release')
$ErrorActionPreference = 'Stop'
$src = Join-Path $PSScriptRoot "..\target\$Build\arklight.exe"
$dir = Join-Path $env:LOCALAPPDATA 'Programs\Arklight'
$exe = Join-Path $dir 'arklight.exe'

Get-Process arklight -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 500
New-Item -ItemType Directory -Force $dir | Out-Null
Copy-Item $src $exe -Force

# A logon task starts right away; Windows can take minutes to reach the Startup folder.
$lnk = Join-Path ([Environment]::GetFolderPath('Startup')) 'Arklight.lnk'
$shell = New-Object -ComObject WScript.Shell
try {
    $user = "$env:USERDOMAIN\$env:USERNAME"
    # No time limit (the default ends it after 3 days) and normal priority (the default is below normal).
    $settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -ExecutionTimeLimit 0 -Priority 5
    Register-ScheduledTask -TaskName 'Arklight' -Force -Settings $settings `
        -Action (New-ScheduledTaskAction -Execute $exe -Argument '--background' -WorkingDirectory $dir) `
        -Trigger (New-ScheduledTaskTrigger -AtLogOn -User $user) `
        -Principal (New-ScheduledTaskPrincipal -UserId $user -LogonType Interactive) | Out-Null
    if (Test-Path $lnk) { Remove-Item $lnk }
    $how = 'a logon task'
} catch {
    $link = $shell.CreateShortcut($lnk)
    $link.TargetPath = $exe
    $link.Arguments = '--background'
    $link.WorkingDirectory = $dir
    $link.Save()
    $how = "the Startup folder (no logon task: $_)"
}

# Desktop shortcut: opens the launcher (starting Arklight first if it isn't running).
$desk = $shell.CreateShortcut((Join-Path ([Environment]::GetFolderPath('Desktop')) 'Arklight.lnk'))
$desk.TargetPath = $exe
$desk.WorkingDirectory = $dir
$desk.IconLocation = "$exe,0"
$desk.Description = 'Arklight launcher'
$desk.Save()

Start-Process $exe -ArgumentList '--background'
"Installed $exe, set it to start with Windows through $how, added it to the desktop, and started it."
