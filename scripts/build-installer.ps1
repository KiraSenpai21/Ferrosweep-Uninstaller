# Build the Ferrosweep setup (Ferrosweep-Setup-*.exe) around an already
# built ferrosweep.exe. The version comes from Cargo.toml, so the installer
# and the program always agree. Installs NSIS (with Chocolatey) if needed.
param(
    [Parameter(Mandatory)] [string] $Exe,
    [Parameter(Mandatory)] [string] $Out
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$makensis = 'C:\Program Files (x86)\NSIS\makensis.exe'
if (-not (Test-Path $makensis)) {
    choco install nsis -y --no-progress | Out-Null
}
if (-not (Test-Path $makensis)) { throw "NSIS is not installed ($makensis missing)" }

$version = (Select-String -Path (Join-Path $root 'Cargo.toml') -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
# makensis works from the script's folder, so pass full paths.
$exePath = (Resolve-Path $Exe).Path
$outPath = [IO.Path]::GetFullPath($Out)
& $makensis "-DVERSION=$version" "-DEXE=$exePath" "-DOUTFILE=$outPath" (Join-Path $root 'installer\ferrosweep.nsi')
if ($LASTEXITCODE -ne 0) { throw "makensis failed with exit code $LASTEXITCODE" }
Write-Host "Built $outPath (version $version)"
