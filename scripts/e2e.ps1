# End-to-end test on a real Windows machine: registers two fake programs,
# uninstalls both in one batch with Ferrosweep and checks the leftovers are
# gone, then restores the backup and checks they are back.
# (System Restore does not exist on Windows Server, so it is skipped here.)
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
$gizmo     = Join-Path $env:LOCALAPPDATA 'Programs\Gizmotron'
$gizmoData = Join-Path $env:LOCALAPPDATA 'Gizmotron'
$gizmoKey  = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Gizmotron'

function Check($cond, $what) {
    if (-not $cond) { throw "FAILED: $what" }
    Write-Host "ok: $what"
}

# reg.exe treats '*' literally (PowerShell's registry paths would not).
function RegAdd([string]$key, [string]$value, [string]$data) {
    if ($value) { reg.exe add $key /v $value /d $data /f | Out-Null }
    else { reg.exe add $key /ve /d $data /f | Out-Null }
    if ($LASTEXITCODE -ne 0) { throw "reg add $key failed" }
}
function RegExists([string]$key, [string]$value) {
    if ($value) { reg.exe query $key /v $value 2>&1 | Out-Null } else { reg.exe query $key 2>&1 | Out-Null }
    return $LASTEXITCODE -eq 0
}
$classes = 'HKCU\Software\Classes'
$clsid   = '{6F0A1D2E-6C1B-4F7A-9D3E-0F5E2A7B8C91}'
$service = 'FerrosweepTestWidgetron'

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
Set-ItemProperty $uninstKey DisplayIcon "$env:SystemRoot\System32\notepad.exe,0"
# The "uninstaller" removes the program files and its own entry, but leaves
# settings, the AppData folder and the autostart entry behind.
$regPath = 'HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\Widgetron_is1'
Set-ItemProperty $uninstKey UninstallString "cmd.exe /c rmdir /s /q `"$install\bin`" && reg delete `"$regPath`" /f"
New-Item -Force $settings | Out-Null
Set-ItemProperty $settings Theme 'dark'
Set-ItemProperty $runKey WidgetronTray "`"$install\bin\widgetron.exe`" --tray"
# File type, extension links, COM component, right-click handler, service.
RegAdd "$classes\Widgetron.Document\shell\open\command" '' "`"$install\bin\widgetron.exe`" `"%1`""
RegAdd "$classes\.wgt" '' 'Widgetron.Document'
RegAdd "$classes\.txt\OpenWithProgids" 'Widgetron.Document' 'x'
RegAdd "$classes\CLSID\$clsid\InprocServer32" '' "$install\bin\shellext.dll"
RegAdd "$classes\*\shellex\ContextMenuHandlers\Widgetron" '' $clsid
# The runner's install path has no spaces, so the path needs no inner quotes.
sc.exe create $service binPath= "$install\bin\widgetron.exe --service" start= demand | Out-Null
Check ($LASTEXITCODE -eq 0) 'test service created'
schtasks.exe /Create /TN '\Widgetron\Updater' /TR "$install\bin\widgetron.exe --update" /SC ONLOGON /F | Out-Null
Check ($LASTEXITCODE -eq 0) 'test scheduled task created'
New-NetFirewallRule -Name 'FerrosweepTestRule' -DisplayName 'Widgetron' -Direction Inbound `
    -Program "$install\bin\widgetron.exe" -Action Allow | Out-Null
$fwRules = 'HKLM\SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy\FirewallRules'

# Second fake program, removed in the same batch.
New-Item -ItemType Directory -Force "$gizmo\app", $gizmoData | Out-Null
Set-Content "$gizmo\app\gizmo.exe" 'x'
Set-Content "$gizmoData\cache.bin" 'cache'
New-Item -Force $gizmoKey | Out-Null
Set-ItemProperty $gizmoKey DisplayName 'Gizmotron'
Set-ItemProperty $gizmoKey Publisher 'Gizmo Works'
Set-ItemProperty $gizmoKey InstallLocation $gizmo
$gizmoReg = 'HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\Gizmotron'
Set-ItemProperty $gizmoKey UninstallString "cmd.exe /c rmdir /s /q `"$gizmo\app`" && reg delete `"$gizmoReg`" /f"

# --- one program: commands work from the same .exe that opens the window
$version = & $Exe --version | Out-String
Check ($LASTEXITCODE -eq 0 -and $version -match 'ferrosweep \d') "commands run from the single exe ($($version.Trim()))"

# --- the program's icon is read from its DisplayIcon
$info = & $Exe info widgetron | Out-String
$m = [regex]::Match($info, 'Icon:\s+32 x 32 pixels, (\d+) visible')
Check ($m.Success -and [int]$m.Groups[1].Value -gt 100) "program icon extracted ($($m.Value))"

# --- the full list, including Microsoft Store apps, is valid JSON
$all = & $Exe list --all --json | Out-String
$parsed = $all | ConvertFrom-Json
$storeApps = @($parsed | Where-Object { $_.store })
Check ($LASTEXITCODE -eq 0 -and $parsed.Count -gt 0) "full program list readable ($($parsed.Count) programs, $($storeApps.Count) Store apps)"

# --- listing and scanning
$list = & $Exe list widgetron | Out-String
Write-Host $list
Check ($list -match 'Widgetron 2.1') 'program is listed'
$scan = & $Exe scan widgetron --json | ConvertFrom-Json
Check ($scan.Count -ge 4) "scan finds leftovers ($($scan.Count))"

# --- uninstall
$out = & $Exe uninstall widgetron gizmotron --yes --no-restore-point | Out-String
Write-Host $out
Check ($LASTEXITCODE -eq 0) 'uninstall succeeded'
Check (-not (Test-Path $install)) 'install folder removed'
Check (-not (Test-Path $appdata)) 'AppData folder removed'
Check (-not (Test-Path 'HKCU:\Software\Acme')) 'settings key removed'
Check ($null -eq (Get-ItemProperty $runKey -Name WidgetronTray -ErrorAction SilentlyContinue)) 'autostart entry removed'
Check (-not (Test-Path $gizmo)) 'second program folder removed'
Check (-not (Test-Path $gizmoData)) 'second program data removed'
Check (Test-Path "$unrelated\keep.txt") 'unrelated data untouched'
Check (-not (RegExists "$classes\Widgetron.Document")) 'file type removed'
# Only the link (the default value) goes; the .wgt key itself is kept.
Check ($null -eq (Get-ItemProperty -LiteralPath 'HKCU:\Software\Classes\.wgt' -ErrorAction SilentlyContinue).'(default)') '.wgt link to the file type removed'
Check (-not (RegExists "$classes\.txt\OpenWithProgids" 'Widgetron.Document')) '"Open with" entry for .txt removed'
Check (RegExists "$classes\.txt") '.txt key itself kept'
Check (-not (RegExists "$classes\CLSID\$clsid")) 'COM component removed'
Check (-not (RegExists "$classes\*\shellex\ContextMenuHandlers\Widgetron")) 'right-click handler removed'
sc.exe query $service | Out-Null
Check ($LASTEXITCODE -ne 0) 'service removed'
schtasks.exe /Query /TN '\Widgetron\Updater' 2>&1 | Out-Null
Check ($LASTEXITCODE -ne 0) 'scheduled task removed'
Check ($null -eq (Get-NetFirewallRule -Name 'FerrosweepTestRule' -ErrorAction SilentlyContinue)) 'firewall rule removed'

# --- restore
$id = [regex]::Match($out, 'ferrosweep restore (\S+)').Groups[1].Value
Check ($id -ne '') "backup id reported ($id)"
# Ferrosweep is a window program; capturing its output makes PowerShell wait.
& $Exe restore $id | Out-String | Write-Host
Check ($LASTEXITCODE -eq 0) 'restore succeeded'
Check (Test-Path "$appdata\Widgetron\settings.ini") 'AppData folder restored'
Check ((Get-ItemProperty $settings).Theme -eq 'dark') 'settings key restored'
Check ($null -ne (Get-ItemProperty $runKey -Name WidgetronTray -ErrorAction SilentlyContinue)) 'autostart entry restored'
Check (Test-Path "$gizmoData\cache.bin") 'second program data restored'
Check (RegExists "$classes\Widgetron.Document\shell\open\command") 'file type restored'
Check (RegExists "$classes\.txt\OpenWithProgids" 'Widgetron.Document') '"Open with" entry restored'
Check ((Get-ItemProperty -LiteralPath 'HKCU:\Software\Classes\.wgt').'(default)' -eq 'Widgetron.Document') '.wgt link restored'
Check (RegExists "$classes\CLSID\$clsid\InprocServer32") 'COM component restored'
Check (RegExists "$classes\*\shellex\ContextMenuHandlers\Widgetron") 'right-click handler restored'
# A restored service is back in the registry; Windows loads it at the next restart.
Check (RegExists "HKLM\SYSTEM\CurrentControlSet\Services\$service") 'service registration restored'
reg.exe delete "HKLM\SYSTEM\CurrentControlSet\Services\$service" /f | Out-Null
schtasks.exe /Query /TN '\Widgetron\Updater' 2>&1 | Out-Null
Check ($LASTEXITCODE -eq 0) 'scheduled task restored'
# A restored rule is back in the firewall's store; it applies after a restart.
Check (RegExists $fwRules 'FerrosweepTestRule') 'firewall rule restored'
schtasks.exe /Delete /TN '\Widgetron\Updater' /F | Out-Null
reg.exe delete $fwRules /v FerrosweepTestRule /f | Out-Null
# --- startup manager
$approved = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run'
Set-ItemProperty $runKey FerrosweepStartupTest 'C:\Windows\System32\notepad.exe'
$list = & $Exe startup list | Out-String
Check ($list -match 'FerrosweepStartupTest') 'startup entry listed'
& $Exe startup disable FerrosweepStartupTest | Out-Null
Check ($LASTEXITCODE -eq 0) 'startup entry disabled'
$flag = (Get-ItemProperty $approved -Name FerrosweepStartupTest).FerrosweepStartupTest
Check ($flag[0] -eq 3) 'Task Manager switch says off'
& $Exe startup enable FerrosweepStartupTest | Out-Null
$flag = (Get-ItemProperty $approved -Name FerrosweepStartupTest).FerrosweepStartupTest
Check ($flag[0] -eq 2) 'Task Manager switch says on'
$out = & $Exe startup remove FerrosweepStartupTest --yes | Out-String
Check ($null -eq (Get-ItemProperty $runKey -Name FerrosweepStartupTest -ErrorAction SilentlyContinue)) 'startup entry removed'
$id = [regex]::Match($out, 'ferrosweep restore (\S+)').Groups[1].Value
& $Exe restore $id | Out-Null
Check ((Get-ItemProperty $runKey -Name FerrosweepStartupTest -ErrorAction SilentlyContinue).FerrosweepStartupTest -eq 'C:\Windows\System32\notepad.exe') 'startup entry restored'
Remove-ItemProperty $runKey -Name FerrosweepStartupTest
Remove-ItemProperty $approved -Name FerrosweepStartupTest -ErrorAction SilentlyContinue

# --- disk usage and quick cleaner
$diskOut = & $Exe disk $PSScriptRoot --depth 1 | Out-String
Check ($LASTEXITCODE -eq 0 -and $diskOut -match 'e2e.ps1') 'disk usage scan lists files'
$old = Join-Path $env:TEMP 'ferrosweep-e2e-old.tmp'
$new = Join-Path $env:TEMP 'ferrosweep-e2e-new.tmp'
Set-Content $old 'old'; Set-Content $new 'new'
(Get-Item $old).LastWriteTime = (Get-Date).AddDays(-3)
& $Exe clean --dry-run | Out-Null
Check ($LASTEXITCODE -eq 0 -and (Test-Path $old)) 'cleaner dry run changes nothing'
& $Exe clean --only user-temp --yes | Out-Null
Check (-not (Test-Path $old)) 'cleaner removed an old temporary file'
Check (Test-Path $new) 'cleaner kept a fresh temporary file'
Remove-Item $new

# --- tweaks: apply, then undo puts the exact previous values back
$env:FERROSWEEP_TWEAKS_FILE = Join-Path $env:RUNNER_TEMP 'ferrosweep-tweaks.json'
$adv = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced'
$desk = 'HKCU:\Control Panel\Desktop'
$beforeExt = (Get-ItemProperty $adv -Name HideFileExt -ErrorAction SilentlyContinue).HideFileExt
$beforeMenu = (Get-ItemProperty $desk -Name MenuShowDelay -ErrorAction SilentlyContinue).MenuShowDelay
$tweakList = & $Exe tweaks list | Out-String
Check ($tweakList -match 'file-extensions' -and $tweakList -match 'menu-delay') 'tweaks listed'
& $Exe tweaks apply file-extensions | Out-Null
& $Exe tweaks apply menu-delay | Out-Null
Check ((Get-ItemProperty $adv).HideFileExt -eq 0) 'tweak applied: file extensions shown'
Check ((Get-ItemProperty $desk).MenuShowDelay -eq '100') 'tweak applied: faster menus'
& $Exe tweaks undo-all | Out-Null
$afterExt = (Get-ItemProperty $adv -Name HideFileExt -ErrorAction SilentlyContinue).HideFileExt
$afterMenu = (Get-ItemProperty $desk -Name MenuShowDelay -ErrorAction SilentlyContinue).MenuShowDelay
Check ("$afterExt" -eq "$beforeExt") "tweak undone: HideFileExt back to '$beforeExt'"
Check ("$afterMenu" -eq "$beforeMenu") "tweak undone: MenuShowDelay back to '$beforeMenu'"

# --- startup recommendations: switch off, then revert
$env:FERROSWEEP_CONFIG_DIR = Join-Path $env:RUNNER_TEMP 'ferrosweep-config'
Set-ItemProperty $runKey FerrosweepTestUpdater 'C:\Windows\System32\notepad.exe --updater'
$recs = & $Exe startup recommend | Out-String
Check ($recs -match 'FerrosweepTestUpdater') 'updater recommended for switching off'
& $Exe startup apply-recommended | Out-Null
$flag = (Get-ItemProperty $approved -Name FerrosweepTestUpdater).FerrosweepTestUpdater
Check ($flag[0] -eq 3) 'recommended entry switched off'
& $Exe startup revert | Out-Null
$flag = (Get-ItemProperty $approved -Name FerrosweepTestUpdater).FerrosweepTestUpdater
Check ($flag[0] -eq 2) 'revert turned it back on'
Remove-ItemProperty $runKey -Name FerrosweepTestUpdater
Remove-ItemProperty $approved -Name FerrosweepTestUpdater -ErrorAction SilentlyContinue

# --- the program list as CSV
$csv = & $Exe list --csv | Out-String
Check ($csv.StartsWith('Name,Version,Publisher')) 'program list exported as CSV'

Write-Host 'All end-to-end checks passed.'
