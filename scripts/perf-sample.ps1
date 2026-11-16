<#
.SYNOPSIS
  Measures how much CPU and GPU the running Relie desktop app uses, so a UI change can be judged by numbers
  instead of by feel.

.DESCRIPTION
  Samples once a second for -Seconds and reports, per Relie process (desktop host, WebView2 browser, GPU
  process, page renderer...), the average and peak CPU (as % of ONE core, so 100 = a full core) and the 3D
  engine utilization of the GPU (%). The WebView2 processes are found by their --user-data-dir, so other
  Edge/WebView2 apps are ignored. Uses the language-neutral WMI perf classes, so it works on a Spanish Windows.

  Run the same scenario before and after a change, with the same -Label, and compare the TOTAL lines:

    powershell -NoProfile -File scripts/perf-sample.ps1 -Label "map idle" -Seconds 20
    powershell -NoProfile -File scripts/perf-sample.ps1 -Label "chat scroll" -Seconds 15 -Csv perf.csv

  Start the scenario first (leave the map idle, keep dragging, keep scrolling a chat...), then start the script.

.PARAMETER Seconds  How long to sample (default 15).
.PARAMETER Label    A name for the scenario, printed and written to the CSV.
.PARAMETER Csv      Optional CSV file to append the TOTAL row to (for before/after tables).
#>
param(
  [int]$Seconds = 15,
  [string]$Label = 'sample',
  [string]$Csv = ''
)
$ErrorActionPreference = 'Stop'

function Get-RelieProcesses {
  $all = Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe' OR Name='relie-desktop.exe'"
  foreach ($p in $all) {
    $cl = [string]$p.CommandLine
    if ($p.Name -eq 'relie-desktop.exe') { $role = 'desktop host' }
    elseif ($cl -notmatch 'dev\.relie\.desktop') { continue }
    elseif ($cl -match '--type=gpu-process') { $role = 'gpu' }
    elseif ($cl -match '--type=renderer') { $role = 'renderer (page)' }
    elseif ($cl -match '--utility-sub-type=([\w.]+)') { $role = "utility $($Matches[1])" }
    elseif ($cl -match '--type=(\S+)') { $role = $Matches[1] }
    else { $role = 'browser' }
    [pscustomobject]@{ Id = [int]$p.ProcessId; Role = $role }
  }
}

$procs = @(Get-RelieProcesses)
if (-not $procs) { Write-Error 'Relie is not running (no relie-desktop.exe / Relie WebView2 processes found).' }

$cores = [Environment]::ProcessorCount
$stats = @{}
foreach ($p in $procs) { $stats[$p.Id] = [pscustomobject]@{ Id = $p.Id; Role = $p.Role; Cpu = @(); Gpu = @() } }

function Get-CpuTimes {
  $t = @{}
  foreach ($id in $stats.Keys) {
    try { $t[$id] = (Get-Process -Id $id).TotalProcessorTime.TotalMilliseconds } catch { }
  }
  $t
}
function Get-Gpu3D {
  $g = @{}
  foreach ($e in Get-CimInstance Win32_PerfFormattedData_GPUPerformanceCounters_GPUEngine) {
    if ($e.Name -match '^pid_(\d+)_.*engtype_3D$') {
      $id = [int]$Matches[1]
      if ($stats.ContainsKey($id)) { $g[$id] = ($g[$id] + [double]$e.UtilizationPercentage) }
    }
  }
  $g
}

Write-Host "Sampling '$Label' for $Seconds s ($($procs.Count) Relie processes, $cores logical cores)..."
$prev = Get-CpuTimes
$prevAt = [Diagnostics.Stopwatch]::StartNew()
for ($i = 0; $i -lt $Seconds; $i++) {
  Start-Sleep -Milliseconds 1000
  $now = Get-CpuTimes
  $elapsed = $prevAt.Elapsed.TotalMilliseconds
  $prevAt.Restart()
  $gpu = Get-Gpu3D
  foreach ($id in @($stats.Keys)) {
    if ($now.ContainsKey($id) -and $prev.ContainsKey($id)) {
      $stats[$id].Cpu += (($now[$id] - $prev[$id]) / $elapsed) * 100
    }
    $stats[$id].Gpu += [double]($gpu[$id])
  }
  $prev = $now
}

function Avg($a) { if ($a.Count) { ($a | Measure-Object -Average).Average } else { 0 } }
function Max($a) { if ($a.Count) { ($a | Measure-Object -Maximum).Maximum } else { 0 } }

$rows = foreach ($s in $stats.Values) {
  [pscustomobject]@{
    Process   = "$($s.Role) ($($s.Id))"
    'CPU avg' = [math]::Round((Avg $s.Cpu), 1)
    'CPU max' = [math]::Round((Max $s.Cpu), 1)
    'GPU3D avg' = [math]::Round((Avg $s.Gpu), 1)
    'GPU3D max' = [math]::Round((Max $s.Gpu), 1)
  }
}
$rows = $rows | Where-Object { $_.'CPU avg' -ge 0.5 -or $_.'GPU3D avg' -ge 0.5 } | Sort-Object 'CPU avg' -Descending
$cpuTotal = [math]::Round((($stats.Values | ForEach-Object { Avg $_.Cpu }) | Measure-Object -Sum).Sum, 1)
$gpuTotal = [math]::Round((($stats.Values | ForEach-Object { Avg $_.Gpu }) | Measure-Object -Sum).Sum, 1)

Write-Host ''
Write-Host "== $Label =="
$rows | Format-Table -AutoSize | Out-String -Width 160 | Write-Host
Write-Host ("TOTAL  CPU {0}% of one core ({1}% of the machine)  |  GPU 3D {2}%" -f $cpuTotal, [math]::Round($cpuTotal / $cores, 1), $gpuTotal)

if ($Csv) {
  $exists = Test-Path $Csv
  $line = '{0},{1},{2},{3},{4}' -f (Get-Date -Format s), ('"' + $Label.Replace('"', "'") + '"'), $Seconds, $cpuTotal, $gpuTotal
  if (-not $exists) { 'time,label,seconds,cpu_pct_of_one_core,gpu3d_pct' | Out-File -FilePath $Csv -Encoding utf8 }
  $line | Out-File -FilePath $Csv -Encoding utf8 -Append
  Write-Host "Appended to $Csv"
}
