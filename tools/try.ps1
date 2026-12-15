# try.ps1 <query> <png>: clear Arklight's box, type a query, capture its window.
param([string]$Query, [string]$Png)
$w = "$PSScriptRoot\winprobe.ps1"
1..40 | ForEach-Object { & $w key 08 }
& $w type $Query
Start-Sleep -Milliseconds 1500
& $w shot $Png | Out-Null
