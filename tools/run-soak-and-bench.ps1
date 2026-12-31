param(
    [Parameter(Mandatory = $true)]
    [string]$ProcessName,
    [int]$DurationSeconds = 60,
    [int]$IntervalSeconds = 2,
    [string]$Label = "ytmd",
    [string]$OutDir = "dist/bench"
)

$ErrorActionPreference = "Stop"
New-Item -ItemType Directory -Path $OutDir -Force | Out-Null

$ts = Get-Date -Format "yyyyMMdd-HHmmss"
$csvPath = Join-Path $OutDir "$Label-$ts.csv"
$jsonPath = Join-Path $OutDir "$Label-$ts-summary.json"

$samples = @()
$deadline = (Get-Date).AddSeconds($DurationSeconds)

"timestamp_utc,pid,private_bytes,working_set_bytes,handles,threads,cpu_secs" | Set-Content -LiteralPath $csvPath -Encoding utf8

while ((Get-Date) -lt $deadline) {
    $procs = Get-Process -Name $ProcessName -ErrorAction SilentlyContinue
    if ($procs) {
        $p = $procs | Select-Object -First 1
        $nowUtc = (Get-Date).ToUniversalTime().ToString("o")
        $priv = [int64]$p.PrivateMemorySize64
        $ws = [int64]$p.WorkingSet64
        $handles = [int]$p.HandleCount
        $threads = [int]$p.Threads.Count
        $cpu = [double]$p.CPU

        "$nowUtc,$($p.Id),$priv,$ws,$handles,$threads,$cpu" | Add-Content -LiteralPath $csvPath -Encoding utf8
        $samples += [PSCustomObject]@{
            private_bytes = $priv
            working_set_bytes = $ws
            handles = $handles
            threads = $threads
            cpu_secs = $cpu
        }
    }
    Start-Sleep -Seconds $IntervalSeconds
}

if ($samples.Count -eq 0) {
    Write-Warning "No samples collected for process '$ProcessName'."
    exit 1
}

$privSorted = $samples | Sort-Object private_bytes
$wsSorted = $samples | Sort-Object working_set_bytes
$p95Idx = [Math]::Min($samples.Count - 1, [int][Math]::Floor($samples.Count * 0.95))

$summary = [PSCustomObject]@{
    label = $Label
    process_name = $ProcessName
    sample_count = $samples.Count
    interval_seconds = $IntervalSeconds
    private_bytes_p50 = $privSorted[[int][Math]::Floor($samples.Count * 0.5)].private_bytes
    private_bytes_p95 = $privSorted[$p95Idx].private_bytes
    private_bytes_max = $privSorted[-1].private_bytes
    working_set_p50 = $wsSorted[[int][Math]::Floor($samples.Count * 0.5)].working_set_bytes
    working_set_p95 = $wsSorted[$p95Idx].working_set_bytes
    max_handles = ($samples | Measure-Object -Property handles -Maximum).Maximum
    max_threads = ($samples | Measure-Object -Property threads -Maximum).Maximum
    csv_path = $csvPath
}

$summary | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath $jsonPath -Encoding utf8
Write-Host "Harness complete: $csvPath ($($samples.Count) samples)" -ForegroundColor Green
