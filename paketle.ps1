# Başkasına gönderilecek tek dosyayı üretir: paket\Tini.exe
#   powershell -ExecutionPolicy Bypass -File paketle.ps1
# Derleyici hata mesajları için kaynak dosyaların yolunu exe'ye yazıyor, içinde Windows
# kullanıcı adın geçiyor. Burada o kısım kırpılıyor.
$ErrorActionPreference = 'Stop'
$ev = $env:USERPROFILE
$env:RUSTFLAGS = "-C target-feature=+crt-static --remap-path-prefix=$ev=~"
$env:CFLAGS_x86_64_pc_windows_msvc = "/d1trimfile:$ev\"
$env:TINI_PAKET = '1' # yalnızca bu dosya kendini kuruyor (src\install.rs)
$env:CARGO_PROFILE_RELEASE_LTO = 'fat'
$env:CARGO_PROFILE_RELEASE_CODEGEN_UNITS = '1'
if (-not $env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR = "$PSScriptRoot\target\paket" }

Push-Location $PSScriptRoot
try {
    cargo build --release
    if ($LASTEXITCODE) { throw 'Derlenemedi' }
} finally { Pop-Location }

$exe = "$env:CARGO_TARGET_DIR\release\tini.exe"
$icerik = [Text.Encoding]::GetEncoding(28591).GetString([IO.File]::ReadAllBytes($exe))
if ($icerik.IndexOf($ev, [StringComparison]::OrdinalIgnoreCase) -ge 0) { throw "Dosyada hâlâ $ev geçiyor" }
if ($icerik.IndexOf('VCRUNTIME140', [StringComparison]::OrdinalIgnoreCase) -ge 0) { throw 'Visual C++ dosyaları içine girmemiş' }

$klasor = New-Item -ItemType Directory -Force "$PSScriptRoot\paket"
Copy-Item $exe "$klasor\Tini.exe" -Force
$boy = (Get-Item "$klasor\Tini.exe").Length / 1MB
"{0}\Tini.exe hazır, {1:N1} MB" -f $klasor, $boy
