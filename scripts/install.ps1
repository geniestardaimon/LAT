param(
    [string]$Version = "latest",
    [string]$InstallDir = "$env:LOCALAPPDATA\LAT"
)

$ErrorActionPreference = "Stop"
$repo = "geniestardaimon/LAT"
$target = "x86_64-pc-windows-msvc"

if (-not [Environment]::Is64BitOperatingSystem) {
    throw "LAT release builds require 64-bit Windows."
}

$api = if ($Version -eq "latest") {
    "https://api.github.com/repos/$repo/releases/latest"
} else {
    "https://api.github.com/repos/$repo/releases/tags/v$($Version.TrimStart('v'))"
}

Write-Host "Resolving $api"
$headers = @{ "User-Agent" = "lat-install" }
$token = $env:GH_TOKEN
if (-not $token) { $token = $env:GITHUB_TOKEN }
if (-not $token -and (Get-Command gh -ErrorAction SilentlyContinue)) {
    $token = & gh auth token 2>$null
}
if ($token) {
    $headers["Authorization"] = "Bearer $token"
}
$release = Invoke-RestMethod -Uri $api -Headers $headers
$asset = $release.assets | Where-Object { $_.name -like "*$target.zip" } | Select-Object -First 1
if (-not $asset) {
    throw "No Windows binary found in release $($release.tag_name)."
}
$sums = $release.assets | Where-Object { $_.name -eq "SHA256SUMS" } | Select-Object -First 1
if (-not $sums) {
    throw "Release $($release.tag_name) has no SHA256SUMS asset."
}

$tmp = Join-Path $env:TEMP ("lat-" + [guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force -Path $tmp | Out-Null
try {
    $zip = Join-Path $tmp $asset.name
    $sumFile = Join-Path $tmp "SHA256SUMS"
    Invoke-WebRequest -Uri $sums.browser_download_url -OutFile $sumFile -UseBasicParsing
    Invoke-WebRequest -Uri $asset.browser_download_url -OutFile $zip -UseBasicParsing

    $expected = (Select-String -Path $sumFile -SimpleMatch $asset.name |
        Select-Object -First 1).Line.Split(" ")[0].ToLower()
    $actual = (Get-FileHash -Path $zip -Algorithm SHA256).Hash.ToLower()
    if (-not $expected -or $expected -ne $actual) {
        throw "Checksum mismatch for $($asset.name)."
    }

    Expand-Archive -Path $zip -DestinationPath (Join-Path $tmp "unpacked") -Force
    $exe = Get-ChildItem -Path (Join-Path $tmp "unpacked") -Filter "lat.exe" -Recurse |
        Select-Object -First 1
    if (-not $exe) {
        throw "The archive does not contain lat.exe."
    }

    New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
    Copy-Item $exe.FullName (Join-Path $InstallDir "lat.exe") -Force

    $installed = Join-Path $InstallDir "lat.exe"
    Write-Host "Installed $(& $installed --version) to $installed"
    $pathParts = [Environment]::GetEnvironmentVariable("Path", "User") -split ";"
    if ($pathParts -notcontains $InstallDir) {
        Write-Host ""
        Write-Host "Add it to your PATH for this user with:"
        Write-Host "  [Environment]::SetEnvironmentVariable('Path', [Environment]::GetEnvironmentVariable('Path','User') + ';$InstallDir', 'User')"
    }
}
finally {
    Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
}
