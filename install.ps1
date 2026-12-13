# SPDX-License-Identifier: GPL-3.0-only
<#
.SYNOPSIS
    Install the prolink CLI on Windows from a verified GitHub release.

.DESCRIPTION
    Downloads the x64 or Arm64 package, checks it against the release's
    SHA256SUMS before extracting, and installs prolink.exe (wired LINK) and
    prolink-offline.exe (local files) for the current user only. Adds the
    install directory to the user PATH. No administrator rights, service,
    firewall or port change.

    irm https://raw.githubusercontent.com/fantuz/prolink/main/install.ps1 | iex
    & ([scriptblock]::Create((irm https://raw.githubusercontent.com/fantuz/prolink/main/install.ps1))) -Version v0.6.0
    .\install.ps1 -Uninstall

.PARAMETER Version
    Release tag such as v0.6.0, or "latest" (default).

.PARAMETER InstallDir
    Defaults to %LOCALAPPDATA%\Programs\prolink\bin.

.PARAMETER Uninstall
    Remove the executables and the PATH entry this script added.

.PARAMETER NoModifyPath
    Leave the process and user PATH unchanged during install and uninstall.
#>
[CmdletBinding()]
param(
    [ValidatePattern('^(latest|v\d+\.\d+\.\d+)$')]
    [string] $Version = 'latest',
    [string] $InstallDir = (Join-Path $env:LOCALAPPDATA 'Programs\prolink\bin'),
    [switch] $Uninstall,
    [switch] $NoModifyPath
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$Repo = 'fantuz/prolink'
$Executables = @('prolink.exe', 'prolink-offline.exe')

function Write-Step([string] $Message) { Write-Host "prolink-install: $Message" }

function Get-UserPathList {
    $current = [Environment]::GetEnvironmentVariable('Path', 'User')
    if ([string]::IsNullOrEmpty($current)) { return @() }
    return @($current.Split(';') | Where-Object { $_ -ne '' })
}

function Write-UserPathList([string[]] $Entries) {
    [Environment]::SetEnvironmentVariable('Path', ($Entries -join ';'), 'User')
}

if ($Uninstall) {
    foreach ($name in $Executables) {
        $path = Join-Path $InstallDir $name
        if (Test-Path -LiteralPath $path) {
            Remove-Item -LiteralPath $path -Force
            Write-Step "removed $path"
        }
    }
    if ((Test-Path -LiteralPath $InstallDir) -and -not (Get-ChildItem -LiteralPath $InstallDir -Force)) {
        Remove-Item -LiteralPath $InstallDir -Force
    }
    if (-not $NoModifyPath) {
        $entries = @(Get-UserPathList)
        if ($entries -contains $InstallDir) {
            Write-UserPathList @($entries | Where-Object { $_ -ne $InstallDir })
            Write-Step "removed $InstallDir from the user PATH"
        }
    }
    return
}

$arch = $env:PROCESSOR_ARCHITEW6432
if (-not $arch) { $arch = $env:PROCESSOR_ARCHITECTURE }
switch ($arch) {
    'AMD64' { $target = 'x86_64-pc-windows-msvc' }
    'ARM64' { $target = 'aarch64-pc-windows-msvc' }
    default { throw "No prebuilt prolink for Windows on $arch" }
}

if ($Version -eq 'latest') {
    $base = "https://github.com/$Repo/releases/latest/download"
} else {
    $base = "https://github.com/$Repo/releases/download/$Version"
}

$work = Join-Path ([IO.Path]::GetTempPath()) ("prolink-install-" + [guid]::NewGuid())
New-Item -ItemType Directory -Path $work | Out-Null
try {
    Write-Step "fetching SHA256SUMS for $Version"
    $sumsPath = Join-Path $work 'SHA256SUMS'
    Invoke-WebRequest -UseBasicParsing -Uri "$base/SHA256SUMS" -OutFile $sumsPath
    $sums = @{}
    foreach ($line in Get-Content -LiteralPath $sumsPath) {
        $parts = $line -split '\s+', 2
        if ($parts.Count -eq 2) { $sums[$parts[1].Trim()] = $parts[0].ToLowerInvariant() }
    }

    # Version-free alias from 0.6.0; older releases only have the versioned name.
    $asset = "prolink-$target.zip"
    if (-not $sums.ContainsKey($asset)) {
        $asset = $sums.Keys | Where-Object { $_ -like "prolink-$target-*.zip" } | Select-Object -First 1
        if (-not $asset) { throw "Release $Version has no package for $target" }
    }

    Write-Step "downloading $asset"
    $zip = Join-Path $work $asset
    Invoke-WebRequest -UseBasicParsing -Uri "$base/$asset" -OutFile $zip
    $actual = (Get-FileHash -Algorithm SHA256 -LiteralPath $zip).Hash.ToLowerInvariant()
    if ($actual -ne $sums[$asset]) {
        throw "Checksum mismatch for $asset (expected $($sums[$asset]), got $actual)"
    }
    Write-Step "checksum verified ($actual)"

    $extract = Join-Path $work 'x'
    # The portable ZIP includes a vendored source tree. Only stage the two
    # helpers, and check both before touching an existing installation.
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    New-Item -ItemType Directory -Path $extract | Out-Null
    $archive = [IO.Compression.ZipFile]::OpenRead($zip)
    try {
        foreach ($name in $Executables) {
            $entry = $archive.GetEntry("bin/$name")
            if ($null -eq $entry -or $entry.Length -eq 0) { throw "Archive has no usable bin/$name" }
            [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, (Join-Path $extract $name))
        }
    } finally {
        $archive.Dispose()
    }
    New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
    foreach ($name in $Executables) {
        $source = Join-Path $extract $name
        Copy-Item -LiteralPath $source -Destination (Join-Path $InstallDir $name) -Force
    }
    $installed = & (Join-Path $InstallDir 'prolink-offline.exe') --version
    Write-Step "installed $installed to $InstallDir"

    if (-not $NoModifyPath) {
        $entries = @(Get-UserPathList)
        if ($entries -notcontains $InstallDir) {
            Write-UserPathList ($entries + $InstallDir)
            Write-Step "added $InstallDir to the user PATH (open a new terminal to use it)"
        }
        if (($env:Path -split ';') -notcontains $InstallDir) { $env:Path = "$env:Path;$InstallDir" }
    }
} finally {
    Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue
}
