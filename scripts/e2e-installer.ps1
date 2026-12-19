# End-to-end test of the setup on a real Windows machine (run as
# administrator): installs Ferrosweep silently, checks the files, Start menu
# shortcut and installed-programs entry, runs the installed program, then
# uninstalls silently and checks everything is gone.
param([Parameter(Mandatory)] [string] $Setup)
$ErrorActionPreference = 'Stop'
$Setup = (Resolve-Path $Setup).Path

$dir      = 'C:\FerrosweepTest'
$exe      = Join-Path $dir 'ferrosweep.exe'
$key      = 'HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Ferrosweep'
$shortcut = Join-Path $env:ProgramData 'Microsoft\Windows\Start Menu\Programs\Ferrosweep.lnk'

function Check($cond, $what) {
    if (-not $cond) { throw "FAILED: $what" }
    Write-Host "ok: $what"
}

# --- install (/D must come last, without quotes)
$p = Start-Process $Setup -ArgumentList '/S', "/D=$dir" -Wait -PassThru
Check ($p.ExitCode -eq 0) "setup finished (exit code $($p.ExitCode))"
Check (Test-Path $exe) 'program installed'
Check (Test-Path (Join-Path $dir 'uninstall.exe')) 'uninstaller installed'
Check (Test-Path (Join-Path $dir 'LICENSE.txt')) 'licence installed'
Check (Test-Path $shortcut) 'Start menu shortcut created'
$entry = Get-ItemProperty $key -ErrorAction SilentlyContinue
Check ($null -ne $entry) 'installed-programs entry created'
Check ($entry.DisplayName -eq 'Ferrosweep') 'entry has the right name'
Check ($entry.InstallLocation -eq $dir) 'entry has the install folder'
Check ($entry.QuietUninstallString -like '*uninstall.exe*/S') 'entry has a silent uninstall command'
Check ([int]$entry.EstimatedSize -gt 0) "entry has a size ($($entry.EstimatedSize) KB)"

# --- the installed program runs and finds itself
# Ferrosweep is a window program; capturing its output makes PowerShell wait.
$version = & $exe --version | Out-String
Check ($version.Trim() -eq "ferrosweep $($entry.DisplayVersion)") "installed program runs ($($version.Trim()))"
$list = & $exe list ferrosweep | Out-String
Check ($list -match 'Ferrosweep') 'Ferrosweep lists itself as installed'

# --- uninstall. _? makes the uninstaller run in place and wait; it then
# leaves itself and the folder behind, which are removed afterwards.
$p = Start-Process (Join-Path $dir 'uninstall.exe') -ArgumentList '/S', "_?=$dir" -Wait -PassThru
Check ($p.ExitCode -eq 0) "uninstaller finished (exit code $($p.ExitCode))"
Check (-not (Test-Path $exe)) 'program removed'
Check (-not (Test-Path $shortcut)) 'Start menu shortcut removed'
Check ($null -eq (Get-ItemProperty $key -ErrorAction SilentlyContinue)) 'installed-programs entry removed'
Remove-Item (Join-Path $dir 'uninstall.exe') -ErrorAction SilentlyContinue
Remove-Item $dir -ErrorAction SilentlyContinue
Check (-not (Test-Path $dir)) 'install folder empty and removed'

Write-Host 'All installer checks passed.'
