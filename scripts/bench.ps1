param(
    [string]$Target = "http://127.0.0.1:8099/",
    [string]$Baseline,
    [string]$Candidate = (Join-Path $PSScriptRoot "..\target\release\lat.exe"),
    [int]$Concurrency = 64,
    [int]$Rate = 0,
    [int]$Seconds = 30,
    [int]$Warmup = 5,
    [int]$Rounds = 5,
    [string]$Server,
    [switch]$Raw,
    [int]$Affinity = 0,
    [string]$OutDir = "bench"
)

# Interleaved A/B protocol. Single runs on this machine swing by more than 5%,
# so every comparison alternates baseline and candidate, repeats, and reports
# the median with an interquartile range instead of a single number.

$ErrorActionPreference = "Stop"
New-Item -ItemType Directory -Force $OutDir | Out-Null

function Resolve-Exe([string]$path) {
    if ([string]::IsNullOrWhiteSpace($path)) { return $null }
    $full = (Resolve-Path -LiteralPath $path).Path
    if (-not (Test-Path $full)) { throw "binary missing: $full" }
    return $full
}

function Start-Server([string]$exe) {
    if ([string]::IsNullOrWhiteSpace($exe)) { return $null }
    Get-Process echo_server -ErrorAction SilentlyContinue | Stop-Process -Force
    Start-Sleep -Milliseconds 400
    $proc = Start-Process -FilePath (Resolve-Path -LiteralPath $exe).Path -PassThru -WindowStyle Hidden
    Start-Sleep -Seconds 1
    for ($i = 0; $i -lt 20; $i++) {
        try {
            $code = (Invoke-WebRequest -Uri $Target -TimeoutSec 2 -UseBasicParsing).StatusCode
            if ($code -ge 200) { return $proc }
        } catch { Start-Sleep -Milliseconds 250 }
    }
    throw "server did not answer on $Target"
}

function Invoke-Run([string]$exe, [int]$duration, [string]$json) {
    $argv = @($Target, "-d", "${duration}s", "--no-tui", "--unlimited", "--json", $json)
    if ($Rate -gt 0) { $argv += @("--rate", "$Rate", "--workers", "128") }
    else { $argv += @("-c", "$Concurrency") }
    if ($Raw) { $argv += "--transport"; $argv += "raw" }
    $quoted = $argv | ForEach-Object { if ($_ -match '\s') { '"' + $_ + '"' } else { $_ } }
    $info = [System.Diagnostics.ProcessStartInfo]::new($exe)
    $info.Arguments = $quoted -join ' '
    $info.UseShellExecute = $false
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    $proc = [System.Diagnostics.Process]::Start($info)
    if ($Affinity -gt 0) {
        # Keep the generator off the first core so the loopback server and the
        # kernel softirq work run elsewhere.
        $mask = [IntPtr]($Affinity -shl 1)
        try { $proc.ProcessorAffinity = $mask } catch { }
    }
    $stdout = $proc.StandardOutput.ReadToEndAsync()
    $stderr = $proc.StandardError.ReadToEndAsync()
    $proc.WaitForExit()
    $cpu = $proc.TotalProcessorTime.TotalSeconds
    if ($proc.ExitCode -ne 0) {
        throw "lat exited $($proc.ExitCode): $($stderr.Result)"
    }
    $null = $stdout.Result
    $report = (Get-Content -Raw $json | ConvertFrom-Json).summary
    return [pscustomobject]@{
        rps = [double]$report.rps
        p50 = [double]$report.latency_ms.p50
        p99 = [double]$report.latency_ms.p99
        errors = [double]$report.transport_errors + [double]$report.http_errors + [double]$report.server_errors
        cpu = $cpu
    }
}

function Median([double[]]$values) {
    $sorted = $values | Sort-Object
    $n = $sorted.Count
    if ($n -eq 0) { return 0 }
    if ($n % 2 -eq 1) { return $sorted[[int](($n - 1) / 2)] }
    return ($sorted[$n / 2 - 1] + $sorted[$n / 2]) / 2
}

function Describe([string]$label, $rows) {
    $rps = @($rows | ForEach-Object { $_.rps })
    $p50 = @($rows | ForEach-Object { $_.p50 })
    $p99 = @($rows | ForEach-Object { $_.p99 })
    $cpu = @($rows | ForEach-Object { $_.cpu })
    $sorted = $rps | Sort-Object
    $q1 = $sorted[[int][math]::Floor(($sorted.Count - 1) * 0.25)]
    $q3 = $sorted[[int][math]::Ceiling(($sorted.Count - 1) * 0.75)]
    [pscustomobject]@{
        label = $label
        rounds = $rows.Count
        median_rps = [math]::Round((Median $rps), 0)
        iqr = "$([math]::Round($q1,0))-$([math]::Round($q3,0))"
        median_p50 = [math]::Round((Median $p50), 3)
        median_p99 = [math]::Round((Median $p99), 3)
        median_cpu_s = [math]::Round((Median $cpu), 2)
        errors = ($rows | Measure-Object -Property errors -Sum).Sum
        runs = $rps
    }
}

$baseExe = Resolve-Exe $Baseline
$candExe = Resolve-Exe $Candidate
if (-not $candExe) { throw "candidate binary missing" }

$serverExe = $null
if ($Server) {
    $serverExe = (Resolve-Path -LiteralPath $Server).Path
} else {
    foreach ($candidate in @("examples\echo_server.exe", "examples\echo_server")) {
        $path = Join-Path (Join-Path $PSScriptRoot "..\target\release") $candidate
        if (Test-Path $path) { $serverExe = (Resolve-Path -LiteralPath $path).Path; break }
    }
    if (-not $serverExe) { throw "no -Server given and target\release\examples\echo_server was not found" }
}

$baseRows = @()
$candRows = @()
for ($round = 1; $round -le $Rounds; $round++) {
    # Alternate which binary runs first so heat soak and cache state cannot
    # favour one side across the whole run.
    $order = if ($round % 2 -eq 1) { @("base", "cand") } else { @("cand", "base") }
    foreach ($side in $order) {
        if ($side -eq "base" -and -not $baseExe) { continue }
        $exe = if ($side -eq "base") { $baseExe } else { $candExe }
        $serverProc = Start-Server $serverExe
        try {
            $null = Invoke-Run $exe $Warmup (Join-Path $OutDir "warmup.json")
            $json = Join-Path $OutDir "run-$side-$round.json"
            $row = Invoke-Run $exe $Seconds $json
            if ($side -eq "base") { $baseRows += $row } else { $candRows += $row }
            Write-Host ("round {0} {1}: {2:N0} req/s p50 {3:N3} ms p99 {4:N3} ms cpu {5:N2} s" -f $round, $side, $row.rps, $row.p50, $row.p99, $row.cpu)
        } finally {
            if ($serverProc) { $serverProc | Stop-Process -Force -ErrorAction SilentlyContinue }
        }
    }
}

$summary = @()
if ($baseRows.Count -gt 0) { $summary += Describe "baseline" $baseRows }
$summary += Describe "candidate" $candRows
$summary | Format-Table -AutoSize | Out-String | Write-Host

$stamp = Get-Date -Format "yyyyMMdd-HHmmss"
$summary | ConvertTo-Json -Depth 4 | Set-Content (Join-Path $OutDir "bench-$stamp.json")
Write-Host "saved bench/bench-$stamp.json"

if ($baseRows.Count -gt 0) {
    $b = (Median @($baseRows | ForEach-Object { $_.rps }))
    $c = (Median @($candRows | ForEach-Object { $_.rps }))
    Write-Host ("candidate vs baseline: {0:+0.0;-0.0;0}% ({1:N0} -> {2:N0} req/s)" -f (($c - $b) / $b * 100), $b, $c)
}
