# Build overlay Tauri một lượt: MỘT exe, engine Rust in-process (crate lol-coach), KHÔNG cần Python.
# Chặn khi đang trong trận (League of Legends.exe); LeagueClient mở thì build ở BelowNormal, cargo -j 2.
#   powershell -ExecutionPolicy Bypass -File tools\build.ps1          # bản release (--no-bundle)
#   powershell -ExecutionPolicy Bypass -File tools\build.ps1 -Test    # chỉ test cầu nối engine <-> giao diện (không GUI)
#   powershell -ExecutionPolicy Bypass -File tools\build.ps1 -Dev     # chạy dev (vite + cửa sổ debug)
param([switch]$Dev, [switch]$Test)
$ErrorActionPreference = 'Stop'

# Chỉ chặn khi ĐANG TRONG TRẬN (League of Legends.exe). LeagueClient mở vẫn build được, ở ưu tiên thấp.
if (Get-Process -Name 'League of Legends' -ErrorAction SilentlyContinue) {
    Write-Host 'Đang trong trận (League of Legends.exe) -> KHÔNG build. Thoát trận rồi chạy lại.' -ForegroundColor Yellow
    exit 1
}
# BelowNormal cho chính PowerShell: npm/vite/cargo/rustc con kế thừa -> client/game vẫn được CPU trước
try { (Get-Process -Id $PID).PriorityClass = 'BelowNormal' } catch { }

Remove-Item Env:CARGO_TARGET_DIR -ErrorAction SilentlyContinue
# LeagueClient mở: giới hạn 2 job song song để client không giật (máy chủ nhân)
if (Get-Process -Name 'LeagueClient' -ErrorAction SilentlyContinue) { $env:CARGO_BUILD_JOBS = '2'; Write-Host 'LeagueClient đang mở: cargo -j 2, BelowNormal' -ForegroundColor Yellow }
if ((Test-Path 'C:\llvm-mingw\bin') -and ($env:PATH -notlike '*llvm-mingw*')) { $env:PATH = "C:\llvm-mingw\bin;$env:PATH" }

$root = Split-Path -Parent $PSScriptRoot   # overlay-tauri
Set-Location $root
$t0 = Get-Date

if (-not (Test-Path (Join-Path $root 'node_modules'))) {
    Write-Host '== npm install' -ForegroundColor Cyan
    npm install --no-audit --no-fund
    if ($LASTEXITCODE) { throw "npm install lỗi ($LASTEXITCODE)" }
}

if ($Test) {
    Write-Host '== cargo test (cầu nối engine in-process <-> giao diện, không mở cửa sổ)' -ForegroundColor Cyan
    Push-Location (Join-Path $root 'src-tauri')
    cargo test --bin lol-coach-overlay-tauri
    $code = $LASTEXITCODE
    Pop-Location
    exit $code
}

if ($Dev) {
    Write-Host '== tauri dev (Ctrl+C để dừng)' -ForegroundColor Cyan
    npx tauri dev
    exit $LASTEXITCODE
}

# exe đang chạy (bản cũ) thì không ghi đè được: đổi tên nó (Windows cho đổi tên exe đang chạy), KHÔNG kill
$oldExe = Join-Path $root 'src-tauri\target\release\lol-coach-overlay-tauri.exe'
if ((Test-Path $oldExe) -and (Get-Process -Name 'lol-coach-overlay-tauri' -ErrorAction SilentlyContinue)) {
    $bak = $oldExe -replace '\.exe$', (".old-{0}.exe" -f (Get-Date -Format 'yyyyMMddTHHmmss'))
    Rename-Item $oldExe $bak
    Write-Host "overlay cũ đang chạy: đã đổi tên exe cũ thành $bak (đóng overlay cũ rồi mở exe mới)" -ForegroundColor Yellow
}
if (Get-Process -Name 'lol-coach-overlay-tauri' -ErrorAction SilentlyContinue) {
    # tauri-build chép lại WebView2Loader.dll vào target\release mỗi lần build script chạy lại; overlay cũ đang nạp nó
    # -> "os error 32". Đổi tên DLL đang nạp (Windows cho phép), overlay cũ vẫn chạy bình thường.
    $dll = Join-Path (Split-Path $oldExe) 'WebView2Loader.dll'
    if (Test-Path $dll) { Rename-Item $dll ($dll -replace '\.dll$', (".old-{0}.dll" -f (Get-Date -Format 'yyyyMMddTHHmmss'))) -ErrorAction SilentlyContinue }
}
Write-Host '== tauri build --no-bundle (vite build + cargo build --release)' -ForegroundColor Cyan
npx tauri build --no-bundle
if ($LASTEXITCODE) { throw "tauri build lỗi ($LASTEXITCODE)" }

$rel = Join-Path $root 'src-tauri\target\release'
$exe = Join-Path $rel 'lol-coach-overlay-tauri.exe'
Write-Host ("== xong sau {0:n0} s: {1}" -f ((Get-Date) - $t0).TotalSeconds, $exe) -ForegroundColor Green
# toolchain GNU: webview2-com nạp WebView2Loader.dll động -> phải nằm cạnh exe
if (-not (Test-Path (Join-Path $rel 'WebView2Loader.dll'))) {
    $dll = Get-ChildItem -Path (Join-Path $root 'src-tauri\target') -Recurse -Filter 'WebView2Loader.dll' -ErrorAction SilentlyContinue |
        Where-Object { $_.FullName -match '\\x64\\' } | Select-Object -First 1   # KHÔNG lấy bản arm64/x86
    if ($dll) { Copy-Item $dll.FullName $rel; Write-Host "đã chép $($dll.FullName) cạnh exe" }
    else { Write-Host 'Không thấy WebView2Loader.dll (bình thường nếu loader được link tĩnh). Nếu exe báo thiếu DLL, xem README.' -ForegroundColor Yellow }
}
Write-Host "Chạy: & '$exe'   (engine Rust in-process, không cần Python; log: %USERPROFILE%\lol_coach_logs\overlay_tauri.log)"
