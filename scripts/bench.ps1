param(
    [string]$Target = "http://127.0.0.1:8099/",
    [int]$Rate = 0,
    [int]$Concurrency = 64,
    [string]$Duration = "10s",
    [string]$Out = "bench/result.json"
)

$exe = Join-Path $PSScriptRoot "..\target\release\lat.exe"
if (-not (Test-Path $exe)) {
    throw "release binary missing; run: cargo build --release"
}
New-Item -ItemType Directory -Force (Split-Path -Parent $Out) | Out-Null

$latArgs = @($Target, "-d", $Duration, "--no-tui", "--unlimited", "--json", $Out)
if ($Rate -gt 0) {
    $latArgs += @("--rate", "$Rate", "--workers", "128")
} else {
    $latArgs += @("-c", "$Concurrency")
}

& $exe @latArgs
if ($LASTEXITCODE -ne 0) {
    throw "lat exited with $LASTEXITCODE"
}
Write-Host "report: $Out"
