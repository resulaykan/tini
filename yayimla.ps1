# Yeni sürümü yayımlar: paketi hazırlar, herkese açık depoya koyar. Açık olan Tını'lar kendisi kurar.
#   powershell -ExecutionPolicy Bypass -File yayimla.ps1 -Not "Neler değişti"
# Önce Cargo.toml'daki version satırını büyüt. GitHub'ın `gh` aracı kurulu ve girişi yapılmış olmalı.
param([string]$Not = 'Küçük düzeltmeler')
$ErrorActionPreference = 'Stop'

$kaynak = [IO.File]::ReadAllText("$PSScriptRoot\src\update.rs")
$depo = [regex]::Match($kaynak, 'repos/([\w.-]+/[\w.-]+)/releases').Groups[1].Value
$surum = [regex]::Match([IO.File]::ReadAllText("$PSScriptRoot\Cargo.toml"), '(?m)^version = "([\d.]+)"').Groups[1].Value
$gh = (Get-Command gh -ErrorAction SilentlyContinue).Source
if (-not $gh) { $gh = (Get-Item "$env:LOCALAPPDATA\Microsoft\WinGet\Packages\GitHub.cli_*\bin\gh.exe")[0].FullName }

& "$PSScriptRoot\paketle.ps1"
$exe = "$PSScriptRoot\paket\Tini.exe"
$yazan = (& $exe --surum | Out-String).Trim()
if ($yazan -ne $surum) { throw "Paketten $yazan çıktı, $surum olmalıydı" }

& $gh release create "v$surum" $exe --repo $depo --title "Tını $surum" --notes $Not
if ($LASTEXITCODE) { throw 'Yayımlanamadı' }
