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
$version = $release.tag_name.TrimStart('v')
$expectedAsset = "lat-$version-$target.zip"
$asset = $release.assets | Where-Object { $_.name -eq $expectedAsset } | Select-Object -First 1
if (-not $asset) {
    throw "No Windows binary named $expectedAsset found in release $($release.tag_name)."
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

    if ($env:LAT_SKIP_ATTESTATION -ne "1") {
        if (Get-Command gh -ErrorAction SilentlyContinue) {
            $digest = & gh api "repos/$repo/commits/$($release.tag_name)" --jq .sha 2>$null
            $verifyArgs = @("attestation", "verify", $zip, "--repo", $repo, "--signer-workflow", "$repo/.github/workflows/release.yml")
            if ($digest) { $verifyArgs += @("--source-digest", $digest.Trim()) }
            & gh @verifyArgs | Out-Null
            if ($LASTEXITCODE -ne 0) {
                throw "Build attestation verification failed for $($asset.name)."
            }
        }
        else {
            Write-Host "Note: install the GitHub CLI (gh) to verify the build attestation."
        }
    }

    $unpacked = Join-Path $tmp "unpacked"
    New-Item -ItemType Directory -Force -Path $unpacked | Out-Null
    $root = (Resolve-Path $unpacked).Path.TrimEnd('\')
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $archive = [System.IO.Compression.ZipFile]::OpenRead($zip)
    $stem = [System.IO.Path]::GetFileNameWithoutExtension($asset.name)
    $allowed = @("lat.exe", "README.md", "LICENSE-MIT", "LICENSE-APACHE", "SECURITY.md", "$stem/", "$stem/lat.exe", "$stem/README.md", "$stem/LICENSE-MIT", "$stem/LICENSE-APACHE", "$stem/SECURITY.md")
    try {
        foreach ($entry in $archive.Entries) {
            $entryName = $entry.FullName.Replace('\', '/')
            if ($entryName.StartsWith("/") -or $entryName -match '(^|/)\.\.(/|$)') {
                throw "Archive entry escapes the extraction directory: $($entry.FullName)"
            }
            if ($allowed -notcontains $entryName) {
                throw "Archive contains an unexpected entry: $($entry.FullName)"
            }
            $full = [System.IO.Path]::GetFullPath((Join-Path $root $entryName))
            if (-not $full.StartsWith($root + [System.IO.Path]::DirectorySeparatorChar)) {
                throw "Archive entry escapes the extraction directory: $($entry.FullName)"
            }
        }
    }
    finally {
        $archive.Dispose()
    }
    Expand-Archive -Path $zip -DestinationPath $unpacked -Force

    $exe = @(
        (Join-Path $unpacked "lat.exe"),
        (Join-Path (Join-Path $unpacked $stem) "lat.exe")
    ) | Where-Object { Test-Path $_ } | Select-Object -First 1
    if (-not $exe) {
        $found = Get-ChildItem -Path $unpacked -Filter "lat.exe" -Recurse -File |
            Select-Object -First 1
        if ($found) { $exe = $found.FullName }
    }
    if (-not $exe) {
        throw "The archive does not contain lat.exe."
    }

    New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
    Copy-Item $exe (Join-Path $InstallDir "lat.exe") -Force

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
