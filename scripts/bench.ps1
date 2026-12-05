param(
    [string]$Target = "http://127.0.0.1:8099/",
    [int]$Rate = 0,
    [int]$Concurrency = 64,
    [string]$Duration = "10s",
    [string]$Out = "bench/result.json"
)

$exe = Join-Path $PSScriptRoot "..\target\release\laost.exe"
if (-not (Test-Path $exe)) {
    throw "release binary missing; run: cargo build --release"
}
New-Item -ItemType Directory -Force (Split-Path -Parent $Out) | Out-Null

$laostArgs = @($Target, "-d", $Duration, "--no-tui", "--unlimited", "--json", $Out)
if ($Rate -gt 0) {
    $laostArgs += @("--rate", "$Rate", "--workers", "128")
} else {
    $laostArgs += @("-c", "$Concurrency")
}

& $exe @laostArgs
if ($LASTEXITCODE -ne 0) {
    throw "laost exited with $LASTEXITCODE"
}
Write-Host "report: $Out"
