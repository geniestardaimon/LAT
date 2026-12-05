param(
    [string]$Target = "http://127.0.0.1:8099/",
    [int]$Rate = 500,
    [string]$Duration = "1h",
    [int]$SampleSeconds = 10,
    [string]$Out = "bench/soak.csv",
    [string]$Json = "bench/soak.json"
)

$exe = Join-Path $PSScriptRoot "..\target\release\laost.exe"
if (-not (Test-Path $exe)) {
    throw "release binary missing; run: cargo build --release"
}
New-Item -ItemType Directory -Force (Split-Path -Parent $Out) | Out-Null

$process = Start-Process -FilePath $exe `
    -ArgumentList @($Target, "--rate", "$Rate", "-d", $Duration, "--no-tui", "--unlimited", "--json", $Json) `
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

if ($process.ExitCode -ne 0) {
    throw "laost exited with $($process.ExitCode)"
}

$rows = Import-Csv $Out
if ($rows.Count -ge 2) {
    $first = [double]$rows[0].rss_bytes
    $last = [double]$rows[-1].rss_bytes
    $drift = if ($first -gt 0) { ($last - $first) / $first * 100 } else { 0 }
    Write-Host ("samples: {0}, rss {1:N0} -> {2:N0} bytes, drift {3:N2}%" -f $rows.Count, $first, $last, $drift)
}
