# Đo hiệu năng overlay theo phương pháp của dbx (github.com/t8y2/dbx docs/performance/runtime-memory-audit.md):
# MỖI MẪU MỘT TIẾN TRÌNH MỚI, 3 mẫu / kịch bản, lấy TRUNG VỊ; RSS cộng cả CÂY tiến trình (exe + msedgewebview2 + con),
# CPU = thời gian CPU của cả cây trong cửa sổ đo / (thời gian thực × số lõi). So sánh trước/sau bằng -Compare.
#
# Chốt chặn máy chủ nhân:
#   * KHÔNG chạy khi League of Legends.exe đang chạy (đang trong trận) -> thoát ngay.
#   * KHÔNG đụng overlay người dùng đang mở (không bao giờ kill nó). Có overlay đang chạy -> thoát, trừ khi -Alongside:
#     exe MỚI với LOL_COACH_PERF=1 dùng mutex riêng nên chạy song song được (bộ cửa sổ thứ hai hiện ~30 s mỗi mẫu,
#     đè lên header thật). Exe cũ (trước bản này) không có mutex riêng -> chỉ đo được khi overlay người dùng đã đóng.
#   * USERPROFILE của tiến trình đo trỏ vào thư mục tạm: log [PERF] không trộn vào lol_coach_logs của người dùng.
#   * Không chụp/quay màn hình, không cửa sổ toàn màn hình, không SendInput: chỉ đọc bộ đếm tiến trình + file log.
#   * Tiến trình đo chạy BelowNormal (overlay tự đặt), mỗi mẫu tối đa ~35 s.
#
#   powershell -ExecutionPolicy Bypass -File tools\perf_measure.ps1 -Label after
#   powershell -ExecutionPolicy Bypass -File tools\perf_measure.ps1 -Label before -Exe C:\path\overlay_before.exe -Scenarios idle,demo
#   powershell -ExecutionPolicy Bypass -File tools\perf_measure.ps1 -Compare tools\perf_results\before_*.json,tools\perf_results\after_*.json
#
# Kịch bản (biến môi trường cho overlay):
#   idle  : không dữ liệu (header hiện, log/thẻ ẩn) — overlay "rảnh" suốt trận
#   demo  : LOL_COACH_DEMO=1 — 1 tip + 3 thẻ lõi (log + thẻ hiện)
#   burst : LOL_COACH_DEMO=burst — thêm 300 tip, 20 tip/s (DOM/heap không được phình theo số tip). Exe cũ không hiểu
#           "burst" (chạy như idle) nên chỉ so idle/demo với exe cũ.
# Mặc định engine Python bị TẮT (LOL_COACH_PYTHON trỏ tới exe không tồn tại) để chỉ đo overlay; -Engine để bật.
# LOL_COACH_PERF=1: exe mới ghi "[PERF] page=.. nodes=.. heap_mb=.." vào overlay_tauri.log (số nút DOM + JS heap).
param(
    [string]$Exe = (Join-Path (Split-Path -Parent $PSScriptRoot) 'overlay-tauri\src-tauri\target\release\lol-coach-overlay-tauri.exe'),
    [string]$Label = 'run',
    [string[]]$Scenarios = @('idle', 'demo', 'burst'),
    [ValidateRange(1, 9)][int]$Samples = 3,
    [ValidateRange(3, 20)][int]$Seconds = 10,
    [switch]$Engine,
    [switch]$Alongside,
    [string[]]$Compare = @(),
    [string]$OutDir = (Join-Path $PSScriptRoot 'perf_results')
)
$ErrorActionPreference = 'Stop'

function Median([double[]]$a) {
    $a = @($a | Where-Object { $_ -ne $null } | Sort-Object)
    if ($a.Count -eq 0) { return $null }
    $m = [math]::Floor($a.Count / 2)
    if ($a.Count % 2) { return $a[$m] } else { return ($a[$m - 1] + $a[$m]) / 2 }
}

# ---------------------------------------------------------------- so sánh hai file kết quả
if ($Compare.Count) {
    $files = @($Compare | ForEach-Object { Get-ChildItem $_ } | Sort-Object LastWriteTime)
    if ($files.Count -ne 2) { throw "-Compare cần đúng 2 file (trước, sau); nhận $($files.Count)" }
    $a = Get-Content $files[0] -Raw | ConvertFrom-Json
    $b = Get-Content $files[1] -Raw | ConvertFrom-Json
    Write-Host ("TRƯỚC: {0} ({1})`nSAU  : {2} ({3})" -f $a.label, $a.exe_bytes, $b.label, $b.exe_bytes)
    $rows = foreach ($s in $b.scenarios) {
        $o = $a.scenarios | Where-Object name -eq $s.name
        if (-not $o) { continue }
        foreach ($k in 'rss_tree_mb', 'private_tree_mb', 'rss_exe_mb', 'rss_webview_mb', 'cpu_tree_pct', 'procs', 'dom_nodes', 'js_heap_mb') {
            $x = $o.median.$k; $y = $s.median.$k
            [pscustomobject]@{
                'kịch bản' = $s.name; 'chỉ số' = $k; 'trước' = $x; 'sau' = $y
                'delta'    = if ($x -ne $null -and $y -ne $null) { [math]::Round($y - $x, 2) } else { '' }
                'delta %'  = if ($x) { [math]::Round(100 * ($y - $x) / $x, 1) } else { '' }
            }
        }
    }
    $rows | Format-Table -AutoSize
    exit 0
}

# ---------------------------------------------------------------- chốt chặn
if (Get-Process -Name 'League of Legends' -ErrorAction SilentlyContinue) {
    Write-Host 'League of Legends.exe đang chạy -> KHÔNG đo. Thoát trận rồi chạy lại.' -ForegroundColor Yellow
    exit 1
}
$userOverlay = @(Get-Process -Name 'lol-coach-overlay-tauri', ([IO.Path]::GetFileNameWithoutExtension($Exe)) -ErrorAction SilentlyContinue)
if ($userOverlay.Count -and -not $Alongside) {
    Write-Host 'Đang có overlay chạy (của người dùng): đóng nó trước, hoặc dùng -Alongside với exe mới. Script này KHÔNG kill nó.' -ForegroundColor Yellow
    exit 1
}
$protect = @($userOverlay | ForEach-Object { $_.Id })
if (-not (Test-Path $Exe)) { Write-Host "Không thấy exe: $Exe" -ForegroundColor Red; exit 1 }
try { (Get-Process -Id $PID).PriorityClass = 'BelowNormal' } catch { }

$cores = [Environment]::ProcessorCount
$fakeHome = Join-Path $env:TEMP 'lolcoach_perf_home'
New-Item -ItemType Directory -Force (Join-Path $fakeHome 'lol_coach_logs') | Out-Null
$logFile = Join-Path $fakeHome 'lol_coach_logs\overlay_tauri.log'
$exeBytes = (Get-Item $Exe).Length

function Get-Tree([int]$rootPid) {
    $all = Get-CimInstance Win32_Process -Property ProcessId, ParentProcessId
    $set = @{ $rootPid = $true }
    do {
        $added = $false
        foreach ($p in $all) {
            if ($set.ContainsKey([int]$p.ParentProcessId) -and -not $set.ContainsKey([int]$p.ProcessId)) { $set[[int]$p.ProcessId] = $true; $added = $true }
        }
    } while ($added)
    return @($set.Keys)
}

function Snap([int[]]$ids) {
    $ps = @(Get-Process -Id $ids -ErrorAction SilentlyContinue)
    [pscustomobject]@{
        cpu     = ($ps | ForEach-Object { try { $_.TotalProcessorTime.TotalSeconds } catch { 0 } } | Measure-Object -Sum).Sum
        rss     = ($ps | Measure-Object WorkingSet64 -Sum).Sum
        priv    = ($ps | Measure-Object PrivateMemorySize64 -Sum).Sum
        rssExe  = ($ps | Where-Object ProcessName -notmatch 'msedgewebview2|python|conhost' | Measure-Object WorkingSet64 -Sum).Sum
        rssWv   = ($ps | Where-Object ProcessName -eq 'msedgewebview2' | Measure-Object WorkingSet64 -Sum).Sum
        count   = $ps.Count
        t       = [DateTime]::UtcNow
    }
}

function Run-Sample([string]$scenario, [int]$i) {
    $env:LOL_COACH_PERF = '1'
    $env:LOL_COACH_DEMO = switch ($scenario) { 'demo' { '1' } 'burst' { 'burst' } default { '' } }
    if ($Engine) { Remove-Item Env:LOL_COACH_PYTHON -ErrorAction SilentlyContinue; $env:LOL_COACH_DIR = (Split-Path -Parent (Split-Path -Parent $PSScriptRoot)) }
    else { $env:LOL_COACH_PYTHON = 'C:\__perf_no_engine__\python.exe' }
    $warm = if ($scenario -eq 'burst') { 20 } else { 8 }
    $logStart = if (Test-Path $logFile) { (Get-Item $logFile).Length } else { 0 }

    # thư mục dữ liệu WebView2 riêng: cùng thư mục với overlay người dùng thì WebView2 GỘP vào tiến trình browser
    # của nó (cây tiến trình đo sẽ thiếu msedgewebview2). Biến môi trường này ghi đè userDataFolder của ứng dụng.
    $realHome = $env:USERPROFILE
    $env:USERPROFILE = $fakeHome
    $env:WEBVIEW2_USER_DATA_FOLDER = Join-Path $fakeHome 'EBWebView'
    try { $p = Start-Process -FilePath $Exe -PassThru -WorkingDirectory (Split-Path $Exe) }
    finally { $env:USERPROFILE = $realHome; Remove-Item Env:WEBVIEW2_USER_DATA_FOLDER -ErrorAction SilentlyContinue }
    try {
        Start-Sleep -Seconds $warm
        if ($p.HasExited) { throw "overlay thoát sớm (mã $($p.ExitCode)) — xem $logFile" }
        $tree = Get-Tree $p.Id
        $s0 = Snap $tree
        Start-Sleep -Seconds $Seconds
        $tree = Get-Tree $p.Id
        $s1 = Snap $tree
        $wall = ($s1.t - $s0.t).TotalSeconds
        # [PERF] của các trang (exe mới): lấy dòng cuối mỗi trang, cộng số nút / heap của 3 trang
        $nodes = $null; $heap = $null
        if (Test-Path $logFile) {
            $fs = [IO.File]::Open($logFile, 'Open', 'Read', 'ReadWrite')
            try {
                [void]$fs.Seek($logStart, 'Begin')
                $txt = (New-Object IO.StreamReader($fs, [Text.Encoding]::UTF8)).ReadToEnd()
            } finally { $fs.Dispose() }
            $last = @{}
            foreach ($m in [regex]::Matches($txt, '\[PERF\] page=(\S+) nodes=(\d+) heap_mb=([\d.]+)')) { $last[$m.Groups[1].Value] = $m }
            if ($last.Count) {
                $nodes = ($last.Values | ForEach-Object { [int]$_.Groups[2].Value } | Measure-Object -Sum).Sum
                $heap = ($last.Values | ForEach-Object { [double]$_.Groups[3].Value } | Measure-Object -Sum).Sum
            }
        }
        [pscustomobject]@{
            rss_tree_mb     = [math]::Round($s1.rss / 1MB, 1)
            private_tree_mb = [math]::Round($s1.priv / 1MB, 1)
            rss_exe_mb      = [math]::Round($s1.rssExe / 1MB, 1)
            rss_webview_mb  = [math]::Round($s1.rssWv / 1MB, 1)
            cpu_tree_pct    = [math]::Round(100 * ($s1.cpu - $s0.cpu) / ($wall * $cores), 3)
            procs           = $s1.count
            dom_nodes       = $nodes
            js_heap_mb      = if ($heap -ne $null) { [math]::Round($heap, 2) } else { $null }
        }
    } finally {
        $ids = @(Get-Tree $p.Id | Where-Object { $protect -notcontains $_ })
        Stop-Process -Id $p.Id -ErrorAction SilentlyContinue
        Start-Sleep -Milliseconds 1500
        # exe cũ không có job object: dọn nốt cây con nếu còn (chỉ cây của tiến trình do script này mở)
        Get-Process -Id $ids -ErrorAction SilentlyContinue | Stop-Process -ErrorAction SilentlyContinue
        Start-Sleep -Seconds 2
    }
}

$result = [ordered]@{ label = $Label; exe = $Exe; exe_bytes = $exeBytes; when = (Get-Date -Format 'yyyy-MM-ddTHH:mm:sszzz'); cores = $cores; seconds = $Seconds; engine = [bool]$Engine; scenarios = @() }
foreach ($sc in $Scenarios) {
    $runs = @()
    for ($i = 1; $i -le $Samples; $i++) {
        if (Get-Process -Name 'League of Legends' -ErrorAction SilentlyContinue) { Write-Host 'League vừa mở -> dừng đo.' -ForegroundColor Yellow; exit 1 }
        Write-Host ("== {0} mẫu {1}/{2}" -f $sc, $i, $Samples) -ForegroundColor Cyan
        $r = Run-Sample $sc $i
        $r | Format-List | Out-String | Write-Host
        $runs += $r
    }
    $med = [ordered]@{}
    foreach ($k in $runs[0].PSObject.Properties.Name) { $med[$k] = Median ($runs | ForEach-Object { $_.$k }) }
    $result.scenarios += [pscustomobject]@{ name = $sc; median = [pscustomobject]$med; samples = $runs }
}
Remove-Item Env:LOL_COACH_PERF, Env:LOL_COACH_DEMO, Env:LOL_COACH_PYTHON -ErrorAction SilentlyContinue

Write-Host ("`nexe: {0} ({1:n0} byte)  — trung vị {2} mẫu, cửa sổ đo {3} s" -f $Exe, $exeBytes, $Samples, $Seconds) -ForegroundColor Green
$result.scenarios | ForEach-Object { $n = $_.name; $_.median | Select-Object @{ n = 'kich_ban'; e = { $n } }, * } | Format-Table -AutoSize
New-Item -ItemType Directory -Force $OutDir | Out-Null
$out = Join-Path $OutDir ("{0}_{1}.json" -f $Label, (Get-Date -Format 'yyyyMMddTHHmmss'))
$result | ConvertTo-Json -Depth 6 | Set-Content -Encoding UTF8 $out
Write-Host "đã lưu $out"
