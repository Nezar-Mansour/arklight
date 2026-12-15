# Installs the release build for this user and starts it at logon.
# Run from a real terminal: files written from inside Claude Desktop land in its private
# (MSIX-virtualized) copy of %LOCALAPPDATA% and wouldn't be seen at logon.
$ErrorActionPreference = 'Stop'
$src = Join-Path $PSScriptRoot '..\target\release\arklight.exe'
$dir = Join-Path $env:LOCALAPPDATA 'Programs\Arklight'
$exe = Join-Path $dir 'arklight.exe'

Get-Process arklight -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 500
New-Item -ItemType Directory -Force $dir | Out-Null
Copy-Item $src $exe -Force

$startup = [Environment]::GetFolderPath('Startup')
$shell = New-Object -ComObject WScript.Shell
$link = $shell.CreateShortcut((Join-Path $startup 'Arklight.lnk'))
$link.TargetPath = $exe
$link.WorkingDirectory = $dir
$link.Save()

Start-Process $exe
"Installed $exe, added it to Startup, and started it."
