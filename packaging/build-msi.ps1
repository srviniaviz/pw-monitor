# Compila o programa e gera dist\pw-monitor-<versão>-x64.msi
#Requires -Version 7
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$root = Split-Path $PSScriptRoot
Push-Location $root
try {
    $version = (cargo metadata --no-deps --format-version 1 --locked | ConvertFrom-Json).packages[0].version
    cargo build --release --locked
    dotnet tool restore
    dotnet wix extension add WixToolset.UI.wixext/5.0.2
    New-Item -ItemType Directory -Force dist | Out-Null
    $msi = "dist\pw-monitor-$version-x64.msi"
    dotnet wix build packaging\pw-monitor.wxs -arch x64 -culture pt-BR -ext WixToolset.UI.wixext `
        -d "Version=$version" -d "Root=$root" -d "Exe=$root\target\release\pw-monitor.exe" -pdbtype none -o $msi
    Write-Output $msi
} finally { Pop-Location }
