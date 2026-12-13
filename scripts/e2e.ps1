# End-to-end test on a real Windows machine: registers a fake program,
# uninstalls it with Ferrosweep and checks the leftovers are gone, then
# restores the backup and checks they are back.
param([Parameter(Mandatory)] [string] $Exe)
$ErrorActionPreference = 'Stop'
$Exe = (Resolve-Path $Exe).Path
$env:FERROSWEEP_BACKUP_DIR = Join-Path $env:RUNNER_TEMP 'ferrosweep-backups'

$install   = Join-Path $env:LOCALAPPDATA 'Programs\Widgetron'
$appdata   = Join-Path $env:APPDATA 'Acme'
$unrelated = Join-Path $env:APPDATA 'SomethingElse'
$uninstKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Widgetron_is1'
$runKey    = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$settings  = 'HKCU:\Software\Acme\Widgetron'

function Check($cond, $what) {
    if (-not $cond) { throw "FAILED: $what" }
    Write-Host "ok: $what"
}

# --- fake install
New-Item -ItemType Directory -Force "$install\bin", "$appdata\Widgetron", $unrelated | Out-Null
Set-Content "$install\bin\widgetron.exe" 'x'
Set-Content "$appdata\Widgetron\settings.ini" 'theme=dark'
Set-Content "$unrelated\keep.txt" 'keep'
New-Item -Force $uninstKey | Out-Null
Set-ItemProperty $uninstKey DisplayName 'Widgetron 2.1 (x64)'
Set-ItemProperty $uninstKey DisplayVersion '2.1'
Set-ItemProperty $uninstKey Publisher 'Acme Inc.'
Set-ItemProperty $uninstKey InstallLocation $install
# The "uninstaller" removes the program files and its own entry, but leaves
# settings, the AppData folder and the autostart entry behind.
$regPath = 'HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\Widgetron_is1'
Set-ItemProperty $uninstKey UninstallString "cmd.exe /c rmdir /s /q `"$install\bin`" && reg delete `"$regPath`" /f"
New-Item -Force $settings | Out-Null
Set-ItemProperty $settings Theme 'dark'
Set-ItemProperty $runKey WidgetronTray "`"$install\bin\widgetron.exe`" --tray"

# --- listing and scanning
$list = & $Exe list widgetron | Out-String
Write-Host $list
Check ($list -match 'Widgetron 2.1') 'program is listed'
$scan = & $Exe scan widgetron --json | ConvertFrom-Json
Check ($scan.Count -ge 4) "scan finds leftovers ($($scan.Count))"

# --- uninstall
$out = & $Exe uninstall widgetron --yes | Out-String
Write-Host $out
Check ($LASTEXITCODE -eq 0) 'uninstall succeeded'
Check (-not (Test-Path $install)) 'install folder removed'
Check (-not (Test-Path $appdata)) 'AppData folder removed'
Check (-not (Test-Path 'HKCU:\Software\Acme')) 'settings key removed'
Check ($null -eq (Get-ItemProperty $runKey -Name WidgetronTray -ErrorAction SilentlyContinue)) 'autostart entry removed'
Check (Test-Path "$unrelated\keep.txt") 'unrelated data untouched'

# --- restore
$id = [regex]::Match($out, 'ferrosweep restore (\S+)').Groups[1].Value
Check ($id -ne '') "backup id reported ($id)"
& $Exe restore $id
Check ($LASTEXITCODE -eq 0) 'restore succeeded'
Check (Test-Path "$appdata\Widgetron\settings.ini") 'AppData folder restored'
Check ((Get-ItemProperty $settings).Theme -eq 'dark') 'settings key restored'
Check ($null -ne (Get-ItemProperty $runKey -Name WidgetronTray -ErrorAction SilentlyContinue)) 'autostart entry restored'
Write-Host 'All end-to-end checks passed.'
