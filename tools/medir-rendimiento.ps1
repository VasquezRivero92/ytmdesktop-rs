param([ValidateRange(3,600)][int]$Segundos=30)
$ErrorActionPreference = 'Stop'
$players = @(Get-Process -Name 'ytmdesktop*' -ErrorAction SilentlyContinue | Where-Object { $_.ProcessName -match '^ytmdesktop(-[0-9]+[.][0-9]+[.][0-9]+)?$' })
if ($players.Count -ne 1) { throw 'Se necesita una instancia abierta de YouTube Music Desktop.' }
$player = $players[0]
$start = $player.TotalProcessorTime.TotalSeconds
$clock = [Diagnostics.Stopwatch]::StartNew()
$ram = for ($i=0; $i -lt $Segundos; $i++) {
    Start-Sleep -Seconds 1
    $player.Refresh()
    if ($player.HasExited) { throw 'El reproductor se ha cerrado.' }
    $player.WorkingSet64 / 1MB
}
$usage = 100 * ($player.TotalProcessorTime.TotalSeconds - $start) / $clock.Elapsed.TotalSeconds / [Environment]::ProcessorCount
$summary = $ram | Measure-Object -Maximum -Average
[pscustomobject]@{
    PID = $player.Id
    Segundos = [math]::Round($clock.Elapsed.TotalSeconds,1)
    CPU_Porcentaje = [math]::Round($usage,2)
    RAM_Media_MiB = [math]::Round($summary.Average,1)
    RAM_Maxima_MiB = [math]::Round($summary.Maximum,1)
}
