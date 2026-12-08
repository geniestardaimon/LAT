# Regenerates docs/cli-reference.md from the built binary.
# The CI docs job runs this script and fails when the committed file differs.
param(
    [string]$Binary = "target/debug/lat.exe"
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$candidate = if ([System.IO.Path]::IsPathRooted($Binary)) { $Binary } else { Join-Path $root $Binary }
if (-not (Test-Path $candidate)) {
    $alt = Join-Path $root "target/debug/lat"
    if (Test-Path $alt) { $candidate = $alt } else { throw "build the binary first: cargo build --bin lat" }
}

$blocks = @()
$blocks += ,@("lat --help", "--help")
$blocks += ,@("lat agent --help", "agent --help")
$blocks += ,@("lat compare --help", "compare --help")
$blocks += ,@("lat import --help", "import --help")
$blocks += ,@("lat import har --help", "import har --help")
$blocks += ,@("lat import openapi --help", "import openapi --help")

$out = New-Object System.Collections.Generic.List[string]
$out.Add("# CLI reference")
$out.Add("")
$out.Add("Generated from the binary. Do not edit by hand: run ``scripts/gen-cli-reference.ps1``")
$out.Add("after changing a flag. The docs job in CI regenerates the file and fails when it drifts.")
$out.Add("")

foreach ($block in $blocks) {
    $title = $block[0]
    $argString = $block[1]
    $text = (& $candidate $argString.Split(" ") | Out-String).TrimEnd()
    # Keep the reference identical across Windows and Unix checkouts.
    $text = $text -replace 'lat\.exe', 'lat'
    $out.Add("## " + $title)
    $out.Add("")
    $out.Add('```text')
    foreach ($line in ($text -split "`r?`n")) { $out.Add($line) }
    $out.Add('```')
    $out.Add("")
}

$target = Join-Path $root "docs/cli-reference.md"
$body = ($out -join "`n") + "`n"
[System.IO.File]::WriteAllText($target, $body, (New-Object System.Text.UTF8Encoding($false)))
Write-Host "wrote docs/cli-reference.md"
