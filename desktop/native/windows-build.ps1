param([switch]$Rehearsal)
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
if ($Rehearsal) { cargo build --locked --features rehearsal } else { cargo build --locked }
if ($LASTEXITCODE) { exit $LASTEXITCODE }
dotnet publish windows/LabelKit.csproj -c Release -o target/windows
if ($LASTEXITCODE) { exit $LASTEXITCODE }
cargo build --locked -p labelkit-verify --bin labelkit-launch
if ($LASTEXITCODE) { exit $LASTEXITCODE }
Copy-Item target/debug/labelkit-launch.exe target/windows/ -Force
if (!$Rehearsal) { Compress-Archive -Path target/windows/* -DestinationPath target/LabelKit-windows.zip -Force }
