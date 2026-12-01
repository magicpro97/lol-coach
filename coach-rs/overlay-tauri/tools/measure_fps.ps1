# Đo chi phí của overlay (CPU / GPU / RAM) trước và sau khi bật — CHỈ chạy khi đã TẮT game.
# Không chụp màn hình, không cửa sổ toàn màn hình, không benchmark GPU, không SendInput.
# Mỗi pha <= 15 s. Dùng lớp CIM (không phụ thuộc tên counter đã dịch sang tiếng Việt).
#
#   powershell -ExecutionPolicy Bypass -File tools\measure_fps.ps1
#   powershell -ExecutionPolicy Bypass -File tools\measure_fps.ps1 -Exe ..\..\overlay-rs\target\release\lol-coach-overlay.exe   # so với overlay-rs
#   tham số: -Seconds 12 (<=15)  -Exe <đường dẫn exe overlay>  -PresentMon <PresentMon.exe, tuỳ chọn: đo nhịp khung hình của dwm>
param(
    [ValidateRange(3, 15)][int]$Seconds = 12,
    [string]$Exe = (Join-Path (Split-Path -Parent $PSScriptRoot) 'src-tauri\target\release\lol-coach-overlay-tauri.exe'),
    [string]$PresentMon = ''
)
$ErrorActionPreference = 'Stop'

if (Get-Process -Name 'League*' -ErrorAction SilentlyContinue) {
    Write-Host 'League đang chạy -> KHÔNG đo (script này chỉ dùng khi đã tắt game).' -ForegroundColor Yellow
    exit 1
}
if (-not (Test-Path $Exe)) { Write-Host "Không thấy exe: $Exe (build trước bằng tools\build.ps1)" -ForegroundColor Red; exit 1 }

$cores = (Get-CimInstance Win32_ComputerSystem).NumberOfLogicalProcessors

function Get-Tree([int]$rootPid) {
    $all = Get-CimInstance Win32_Process -Property ProcessId, ParentProcessId, Name
    $set = @{ $rootPid = $true }
    do {
        $added = $false
        foreach ($p in $all) {
            if ($set.ContainsKey([int]$p.ParentProcessId) -and -not $set.ContainsKey([int]$p.ProcessId)) { $set[[int]$p.ProcessId] = $true; $added = $true }
        }
    } while ($added)
    return @($set.Keys)
}

function Sample([string]$label, [int[]]$pids) {
    Write-Host "== $label ($Seconds s)" -ForegroundColor Cyan
    $cpuTree = @(); $cpuDwm = @(); $cpuAll = @(); $gpuTree = @(); $gpu3d = @(); $ram = 0
    $dwmPid = (Get-Process dwm -ErrorAction SilentlyContinue | Select-Object -First 1).Id
    for ($i = 0; $i -lt $Seconds; $i++) {
        Start-Sleep -Seconds 1
        $procs = Get-CimInstance Win32_PerfFormattedData_PerfProc_Process -Property IDProcess, Name, PercentProcessorTime, WorkingSetPrivate
        $tot = ($procs | Where-Object Name -eq '_Total').PercentProcessorTime
        $idle = ($procs | Where-Object Name -eq 'Idle').PercentProcessorTime
        $cpuAll += [math]::Max(0, ($tot - $idle) / $cores)
        $cpuDwm += (($procs | Where-Object IDProcess -eq $dwmPid | Measure-Object PercentProcessorTime -Sum).Sum / $cores)
        if ($pids.Count) {
            $mine = $procs | Where-Object { $pids -contains [int]$_.IDProcess }
            $cpuTree += (($mine | Measure-Object PercentProcessorTime -Sum).Sum / $cores)
            $ram = [math]::Max($ram, ($mine | Measure-Object WorkingSetPrivate -Sum).Sum)
        }
        $eng = Get-CimInstance Win32_PerfFormattedData_GPUPerformanceCounters_GPUEngine -Property Name, UtilizationPercentage -ErrorAction SilentlyContinue
        $gpu3d += (($eng | Where-Object Name -like '*engtype_3D*' | Measure-Object UtilizationPercentage -Sum).Sum)
        if ($pids.Count) {
            $gpuTree += (($eng | Where-Object { $_.Name -match 'pid_(\d+)_' -and ($pids -contains [int]$Matches[1]) } | Measure-Object UtilizationPercentage -Sum).Sum)
        }
    }
    $avg = { param($a) if ($a.Count) { [math]::Round(($a | Measure-Object -Average).Average, 2) } else { 'n/a' } }
    $max = { param($a) if ($a.Count) { [math]::Round(($a | Measure-Object -Maximum).Maximum, 2) } else { 'n/a' } }
    [pscustomobject]@{
        'Pha'                       = $label
        'CPU máy % (tb)'            = & $avg $cpuAll
        'CPU dwm % (tb)'            = & $avg $cpuDwm
        'GPU 3D tổng % (tb/max)'    = "$(& $avg $gpu3d) / $(& $max $gpu3d)"
        'CPU overlay+con % (tb/max)'= if ($pids.Count) { "$(& $avg $cpuTree) / $(& $max $cpuTree)" } else { '-' }
        'GPU overlay+con % (tb)'    = if ($pids.Count) { & $avg $gpuTree } else { '-' }
        'RAM riêng overlay+con MB'  = if ($pids.Count) { [math]::Round($ram / 1MB, 1) } else { '-' }
    }
}

function Run-PresentMon([string]$tag) {
    if (-not $PresentMon -or -not (Test-Path $PresentMon)) { return }
    $csv = Join-Path $env:TEMP "lolcoach_pm_$tag.csv"
    & $PresentMon --process_name dwm.exe --timed ([math]::Min($Seconds, 10)) --terminate_after_timed --output_file $csv --stop_existing_session 2>$null | Out-Null
    if (Test-Path $csv) {
        $rows = Import-Csv $csv
        $col = @('MsBetweenPresents', 'FrameTime') | Where-Object { $rows[0].PSObject.Properties.Name -contains $_ } | Select-Object -First 1
        if ($col) {
            $ms = ($rows | ForEach-Object { [double]$_.$col } | Measure-Object -Average).Average
            Write-Host ("   PresentMon dwm [{0}]: {1:n1} khung/s (tb {2:n2} ms)" -f $tag, (1000 / $ms), $ms)
        }
    }
}

$results = @()
$already = Get-Process -Name ([IO.Path]::GetFileNameWithoutExtension($Exe)) -ErrorAction SilentlyContinue
if ($already) { Write-Host 'Overlay đang chạy: đóng nó trước để đo pha "trước".' -ForegroundColor Yellow; exit 1 }

$results += Sample 'TRƯỚC (không overlay)' @()
Run-PresentMon 'truoc'

$p = Start-Process -FilePath $Exe -PassThru -WorkingDirectory (Split-Path $Exe)
Write-Host "overlay pid $($p.Id): chờ 5 s khởi động (WebView2 + engine Python)..."
Start-Sleep -Seconds 5
$tree = Get-Tree $p.Id
Write-Host ("tiến trình theo dõi: " + ((Get-Process -Id $tree -ErrorAction SilentlyContinue | ForEach-Object { "$($_.ProcessName)#$($_.Id)" }) -join ', '))
$results += Sample 'SAU (overlay rảnh/hiện tip)' $tree
Run-PresentMon 'sau'

Write-Host 'đóng overlay...'
Stop-Process -Id $p.Id -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 800
Get-Process -Id $tree -ErrorAction SilentlyContinue | Where-Object { $_.ProcessName -match 'msedgewebview2|python' } | Stop-Process -ErrorAction SilentlyContinue

$results | Format-List
$out = Join-Path (Split-Path -Parent $PSScriptRoot) ("measure_{0}.json" -f (Get-Date -Format 'yyyyMMddTHHmmss'))
$results | ConvertTo-Json | Set-Content -Encoding UTF8 $out
Write-Host "đã lưu $out"
