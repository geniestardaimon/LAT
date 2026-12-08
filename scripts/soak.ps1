param(
    [string]$Target = "http://127.0.0.1:8099/",
    [int]$Rate = 500,
    [string]$Duration = "1h",
    [int]$SampleSeconds = 10,
    [int]$WarmupSeconds = 600,
    [string]$Out = "bench/soak.csv",
    [string]$Json = "bench/soak.json"
)

$exe = Join-Path $PSScriptRoot "..\target\release\lat.exe"
if (-not (Test-Path $exe)) {
    throw "release binary missing; run: cargo build --release"
}
New-Item -ItemType Directory -Force (Split-Path -Parent $Out) | Out-Null

$process = Start-Process -FilePath $exe `
    -ArgumentList @($Target, "--rate", "$Rate", "-d", $Duration, "--no-tui", "--unlimited", "--acknowledge-risk", "--json", $Json) `
    -PassThru -NoNewWindow

"elapsed_s,rss_bytes" | Set-Content $Out
$clock = [Diagnostics.Stopwatch]::StartNew()
while (-not $process.HasExited) {
    $sample = Get-Process -Id $process.Id -ErrorAction SilentlyContinue
    if ($sample) {
        "$([int]$clock.Elapsed.TotalSeconds),$($sample.WorkingSet64)" | Add-Content $Out
    }
    Start-Sleep -Seconds $SampleSeconds
}

$process.WaitForExit()
$exitCode = $process.ExitCode
if ($null -ne $exitCode -and $exitCode -ne 0) {
    throw "lat exited with $exitCode"
}

$rows = Import-Csv $Out
if ($rows.Count -lt 2) {
    throw "not enough samples in $Out"
}
$first = [double]$rows[0].rss_bytes
$last = [double]$rows[-1].rss_bytes
$warm = $rows | Where-Object { [int]$_.elapsed_s -ge $WarmupSeconds } | Select-Object -First 1
$baseline = if ($warm) { [double]$warm.rss_bytes } else { $first }
$drift = if ($baseline -gt 0) { ($last - $baseline) / $baseline * 100 } else { 0 }
$peak = ($rows | ForEach-Object { [double]$_.rss_bytes } | Measure-Object -Maximum).Maximum
$totalSeconds = [int]$rows[-1].elapsed_s
if ($totalSeconds -gt 300) {
    $tailStart = $totalSeconds - 300
    $tail = $rows | Where-Object { [int]$_.elapsed_s -ge $tailStart }
} else {
    $tail = @()
}
$tailDrift = if ($tail.Count -ge 2) {
    $tailFirst = [double]$tail[0].rss_bytes
    ($last - $tailFirst) / $tailFirst * 100
} else { $null }

Write-Host ("samples: {0}, rss {1:N0} -> {2:N0} bytes" -f $rows.Count, $first, $last)
Write-Host ("warmup baseline at {0}s: {1:N0} bytes, drift {2:N2}%" -f $WarmupSeconds, $baseline, $drift)
if ($null -ne $tailDrift) {
    Write-Host ("last 5 min drift {0:N2}%, peak {1:N0} bytes" -f $tailDrift, $peak)
} else {
    Write-Host ("peak {0:N0} bytes" -f $peak)
}
if ([math]::Abs($drift) -gt 5) {
    Write-Warning "RSS drift exceeds the 5% target"
}
