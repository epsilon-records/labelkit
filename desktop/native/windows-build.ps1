param([switch]$Rehearsal)
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
if ($Rehearsal) { cargo build --locked --features rehearsal } else { cargo build --locked }
if ($LASTEXITCODE) { exit $LASTEXITCODE }
dotnet publish windows/LabelKit.csproj -c Release -o target/windows
if ($LASTEXITCODE) { exit $LASTEXITCODE }
if (!$Rehearsal) { Compress-Archive -Path target/windows/* -DestinationPath target/LabelKit-windows.zip -Force }
