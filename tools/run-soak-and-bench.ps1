param(
    [string]$ProcessName = "",
    [int]$ProcessId = 0,
    [int]$DurationSeconds = 60,
    [int]$IntervalSeconds = 2,
    [string]$Label = "ytmd",
    [string]$Scenario = "soak",
    [string]$GitSha = "",
    [string]$ArtifactPath = "",
    [string]$OutDir = "dist/bench",
    [int]$MaxMissedIntervals = 0,
    [switch]$SelfTest
)

$ErrorActionPreference = "Stop"

function Measure-CpuUtilizationPct {
    param(
        [double]$DeltaCpuSecs,
        [double]$DeltaWallSecs,
        [int]$LogicalCores
    )
    if ($DeltaWallSecs -le 0.0 -or $LogicalCores -le 0 -or $DeltaCpuSecs -lt 0.0) {
        return 0.0
    }
    return [Math]::Round(($DeltaCpuSecs / ($DeltaWallSecs * $LogicalCores)) * 100.0, 2)
}

function Get-Percentile {
    param(
        [double[]]$SortedValues,
        [double]$Fraction
    )
    if (-not $SortedValues -or $SortedValues.Count -eq 0) {
        return 0.0
    }
    $idx = [Math]::Min($SortedValues.Count - 1, [int][Math]::Floor($SortedValues.Count * $Fraction))
    return $SortedValues[$idx]
}

if ($SelfTest) {
    $cpuPct = Measure-CpuUtilizationPct -DeltaCpuSecs 2.0 -DeltaWallSecs 4.0 -LogicalCores 8
    if ([Math]::Abs($cpuPct - 6.25) -gt 0.001) {
        throw "SelfTest failed: expected CPU 6.25%, got $cpuPct%"
    }

    $tmpDir = Join-Path ([System.IO.Path]::GetTempPath()) ("ytmd-soak-selftest-" + [Guid]::NewGuid().ToString("N"))
    New-Item -ItemType Directory -Path $tmpDir -Force | Out-Null
    try {
        $child = Start-Process -FilePath "powershell.exe" -ArgumentList @("-NoProfile", "-Command", "Start-Sleep -Seconds 2") -PassThru -WindowStyle Hidden
        $null = & powershell.exe -NoProfile -ExecutionPolicy Bypass -File $PSCommandPath `
            -ProcessId $child.Id `
            -DurationSeconds 8 `
            -IntervalSeconds 1 `
            -Label "selftest" `
            -Scenario "crash-detection" `
            -OutDir $tmpDir
        $exitCode = $LASTEXITCODE
        if ($exitCode -eq 0) {
            throw "SelfTest failed: expected non-zero exit code when target process exited mid-run."
        }
        $summaryFile = Get-ChildItem -Path $tmpDir -Filter "*-summary.json" | Select-Object -First 1
        if (-not $summaryFile) {
            throw "SelfTest failed: summary JSON was not created."
        }
        $summary = Get-Content -LiteralPath $summaryFile.FullName -Raw | ConvertFrom-Json
        if ($summary.passed -ne $false) {
            throw "SelfTest failed: expected summary.passed == false, got $($summary.passed)."
        }
        if ($summary.exit_reason -ne "EXITED") {
            throw "SelfTest failed: expected summary.exit_reason == 'EXITED', got '$($summary.exit_reason)'."
        }
        Write-Host "Soak harness SelfTest PASSED (CPU fixture=6.25%, mid-run exit detected: exit_code=$exitCode, reason=$($summary.exit_reason))." -ForegroundColor Green
        exit 0
    }
    finally {
        Remove-Item -LiteralPath $tmpDir -Recurse -Force -ErrorAction SilentlyContinue
    }
}

if ($ProcessId -le 0 -and [string]::IsNullOrWhiteSpace($ProcessName)) {
    throw "Must specify either -ProcessId or -ProcessName (or use -SelfTest)."
}

if ([string]::IsNullOrWhiteSpace($GitSha)) {
    try {
        $GitSha = (git rev-parse --short HEAD 2>$null).Trim()
    }
    catch {
        $GitSha = "unknown"
    }
}

$targetProc = $null
if ($ProcessId -gt 0) {
    $targetProc = Get-Process -Id $ProcessId -ErrorAction SilentlyContinue
    if (-not $targetProc) {
        throw "Target process PID $ProcessId not found."
    }
}
else {
    $matches = @(Get-Process -Name $ProcessName -ErrorAction SilentlyContinue)
    if ($matches.Count -eq 0) {
        throw "No running process named '$ProcessName' found."
    }
    if ($matches.Count -gt 1) {
        $pids = ($matches | ForEach-Object { $_.Id }) -join ", "
        throw "Multiple processes named '$ProcessName' found (PIDs: $pids). Pass -ProcessId explicitly to avoid mixing samples."
    }
    $targetProc = $matches[0]
}

$targetPid = $targetProc.Id
$targetName = $targetProc.ProcessName
$targetStartUtc = $targetProc.StartTime.ToUniversalTime().ToString("o")
$logicalCores = [Math]::Max(1, [Environment]::ProcessorCount)

New-Item -ItemType Directory -Path $OutDir -Force | Out-Null
$ts = Get-Date -Format "yyyyMMdd-HHmmss"
$csvPath = Join-Path $OutDir "$Label-$ts.csv"
$jsonPath = Join-Path $OutDir "$Label-$ts-summary.json"

$runStart = Get-Date
$deadline = $runStart.AddSeconds($DurationSeconds)
$prevCpu = [double]$targetProc.CPU
$prevWall = $runStart
$sampleCount = 0
$missedIntervals = 0
$unresponsiveSamples = 0
$exitReason = "COMPLETED"
$passed = $true

$writer = [System.IO.StreamWriter]::new($csvPath, $false, [System.Text.UTF8Encoding]::new($false))
try {
    $writer.WriteLine("timestamp_utc,pid,start_time_utc,responding,private_bytes,working_set_bytes,handles,threads,cpu_secs,cpu_pct,child_count,child_private_bytes,status")
    $writer.Flush()

    while ((Get-Date) -lt $deadline) {
        $now = Get-Date
        $proc = Get-Process -Id $targetPid -ErrorAction SilentlyContinue
        if (-not $proc) {
            $missedIntervals++
            $exitReason = "EXITED"
            $passed = $false
            $writer.WriteLine("$($now.ToUniversalTime().ToString('o')),$targetPid,$targetStartUtc,false,0,0,0,0,0,0,0,0,EXITED")
            $writer.Flush()
            break
        }

        $curStartUtc = $proc.StartTime.ToUniversalTime().ToString("o")
        if ($curStartUtc -ne $targetStartUtc) {
            $missedIntervals++
            $exitReason = "RESTARTED"
            $passed = $false
            $writer.WriteLine("$($now.ToUniversalTime().ToString('o')),$targetPid,$curStartUtc,false,0,0,0,0,0,0,0,0,RESTARTED")
            $writer.Flush()
            break
        }

        $responding = [bool]$proc.Responding
        if (-not $responding) {
            $unresponsiveSamples++
        }

        $priv = [int64]$proc.PrivateMemorySize64
        $ws = [int64]$proc.WorkingSet64
        $handles = [int]$proc.HandleCount
        $threads = [int]$proc.Threads.Count
        $cpu = [double]$proc.CPU
        $deltaWall = ($now - $prevWall).TotalSeconds
        $deltaCpu = $cpu - $prevCpu
        $cpuPct = if ($sampleCount -eq 0) { 0.0 } else { Measure-CpuUtilizationPct -DeltaCpuSecs $deltaCpu -DeltaWallSecs $deltaWall -LogicalCores $logicalCores }
        $prevCpu = $cpu
        $prevWall = $now

        $childCount = 0
        $childPriv = [int64]0
        try {
            $children = @(Get-CimInstance -ClassName Win32_Process -Filter "ParentProcessId = $targetPid" -ErrorAction SilentlyContinue)
            $childCount = $children.Count
            foreach ($c in $children) {
                $childPriv += [int64]$c.PrivatePageCount
            }
        }
        catch {
            $childCount = 0
            $childPriv = 0
        }

        $writer.WriteLine("$($now.ToUniversalTime().ToString('o')),$targetPid,$curStartUtc,$($responding.ToString().ToLowerInvariant()),$priv,$ws,$handles,$threads,$([Math]::Round($cpu, 3)),$cpuPct,$childCount,$childPriv,OK")
        $writer.Flush()
        $sampleCount++

        Start-Sleep -Seconds $IntervalSeconds
    }
}
finally {
    $writer.Dispose()
}

$actualDurationSecs = [Math]::Round(((Get-Date) - $runStart).TotalSeconds, 2)
if ($sampleCount -eq 0 -or $missedIntervals -gt $MaxMissedIntervals) {
    $passed = $false
}

$rows = @(Import-Csv -LiteralPath $csvPath | Where-Object { $_.status -eq "OK" })
$privSorted = @($rows | ForEach-Object { [double]$_.private_bytes } | Sort-Object)
$wsSorted = @($rows | ForEach-Object { [double]$_.working_set_bytes } | Sort-Object)
$cpuSorted = @($rows | ForEach-Object { [double]$_.cpu_pct } | Sort-Object)
$handleMax = if ($rows.Count -gt 0) { ($rows | ForEach-Object { [int]$_.handles } | Measure-Object -Maximum).Maximum } else { 0 }
$threadMax = if ($rows.Count -gt 0) { ($rows | ForEach-Object { [int]$_.threads } | Measure-Object -Maximum).Maximum } else { 0 }

$summary = [PSCustomObject]@{
    label = $Label
    scenario = $Scenario
    git_sha = $GitSha
    artifact_path = $ArtifactPath
    process_name = $targetName
    pid = $targetPid
    start_time_utc = $targetStartUtc
    logical_cores = $logicalCores
    requested_duration_seconds = $DurationSeconds
    actual_duration_secs = $actualDurationSecs
    interval_seconds = $IntervalSeconds
    sample_count = $sampleCount
    missed_intervals = $missedIntervals
    unresponsive_samples = $unresponsiveSamples
    exit_reason = $exitReason
    passed = $passed
    private_bytes_p50 = Get-Percentile -SortedValues $privSorted -Fraction 0.50
    private_bytes_p95 = Get-Percentile -SortedValues $privSorted -Fraction 0.95
    private_bytes_max = if ($privSorted.Count -gt 0) { $privSorted[-1] } else { 0 }
    working_set_p50 = Get-Percentile -SortedValues $wsSorted -Fraction 0.50
    working_set_p95 = Get-Percentile -SortedValues $wsSorted -Fraction 0.95
    cpu_pct_p50 = Get-Percentile -SortedValues $cpuSorted -Fraction 0.50
    cpu_pct_p95 = Get-Percentile -SortedValues $cpuSorted -Fraction 0.95
    cpu_pct_max = if ($cpuSorted.Count -gt 0) { $cpuSorted[-1] } else { 0 }
    max_handles = $handleMax
    max_threads = $threadMax
    csv_path = $csvPath
}

$summary | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath $jsonPath -Encoding utf8

if (-not $passed) {
    Write-Warning "Soak harness FAILED (reason=$exitReason, samples=$sampleCount, missed=$missedIntervals): $jsonPath"
    exit 1
}

Write-Host "Soak harness PASSED: $csvPath ($sampleCount samples, duration=${actualDurationSecs}s)" -ForegroundColor Green
exit 0
