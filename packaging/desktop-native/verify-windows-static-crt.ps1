# SPDX-License-Identifier: GPL-3.0-only
# Adapted from OpenTheremin-Bridge scripts/verify-windows-static-crt.ps1.
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [ValidateNotNullOrEmpty()]
    [string] $Binary,

    [string] $Dumpbin
)

$ErrorActionPreference = 'Stop'

$resolvedBinary = (Resolve-Path -LiteralPath $Binary).Path
$redistributablePattern = '^(?:(?:VCRUNTIME|MSVCP|MSVCR|CONCRT|VCOMP|VCCORLIB|VCAMP)\d[A-Z0-9_]*|MFCM?\d[A-Z0-9_]*|ATL\d[A-Z0-9_]*)\.DLL$'

function Test-VisualCppRedistributableDependency {
    param([Parameter(Mandatory = $true)][string] $Name)

    return $Name -match $redistributablePattern
}

# Keep the policy precise: versioned redistributable names must fail, while
# similarly prefixed Windows system DLLs must remain allowed.
$policyExamples = [ordered]@{
    'VCRUNTIME140.DLL'         = $true
    'VCRUNTIME140_1.DLL'       = $true
    'MSVCP140_ATOMIC_WAIT.DLL' = $true
    'MSVCR120.DLL'             = $true
    'CONCRT140.DLL'            = $true
    'VCOMP140.DLL'             = $true
    'VCCORLIB140.DLL'          = $true
    'VCAMP140.DLL'             = $true
    'MFC140U.DLL'              = $true
    'MFCM140U.DLL'             = $true
    'ATL140.DLL'               = $true
    'MFCORE.DLL'               = $false
    'MSVCP_WIN.DLL'            = $false
    'KERNEL32.DLL'             = $false
}

foreach ($example in $policyExamples.GetEnumerator()) {
    $actual = Test-VisualCppRedistributableDependency -Name $example.Key
    if ($actual -ne $example.Value) {
        throw "Internal dependency-policy check failed for $($example.Key)."
    }
}

if (-not $Dumpbin) {
    $dumpbinCommand = Get-Command dumpbin.exe -ErrorAction SilentlyContinue
    if ($dumpbinCommand) {
        $Dumpbin = $dumpbinCommand.Source
    }
}

if (-not $Dumpbin) {
    $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
    if (Test-Path -LiteralPath $vswhere) {
        # Any host/target pair: an Arm64 runner has no Hostx64 tools.
        $Dumpbin = @(
            & $vswhere -latest -products '*' -find 'VC\Tools\MSVC\**\bin\Host*\*\dumpbin.exe' 2>$null
        ) | Where-Object { $_ -and (Test-Path -LiteralPath $_) } | Select-Object -First 1
    }
}


if (-not $Dumpbin) {
    throw 'dumpbin.exe was not found. Install the Visual C++ x64 build tools or pass -Dumpbin explicitly.'
}

$resolvedDumpbin = (Resolve-Path -LiteralPath $Dumpbin).Path
$dumpOutput = @(& $resolvedDumpbin /NOLOGO /DEPENDENTS $resolvedBinary 2>&1)
$dumpExitCode = $LASTEXITCODE

if ($dumpExitCode -ne 0) {
    throw "dumpbin.exe failed with exit code $dumpExitCode.`n$($dumpOutput -join "`n")"
}

$dependencies = @(
    foreach ($line in $dumpOutput) {
        if ($line -match '^\s*([A-Za-z0-9._+-]+\.dll)\s*$') {
            $Matches[1].ToUpperInvariant()
        }
    }
) | Sort-Object -Unique

if ($dependencies.Count -eq 0) {
    throw 'No PE dependencies were parsed from dumpbin output; refusing a false pass.'
}

$forbidden = @(
    $dependencies | Where-Object {
        Test-VisualCppRedistributableDependency -Name $_
    }
)

Write-Host "PE dependencies for $resolvedBinary"
$dependencies | ForEach-Object { Write-Host "  $_" }

if ($forbidden.Count -gt 0) {
    throw "The Windows binary imports Visual C++ Redistributable DLLs: $($forbidden -join ', '). Build x86_64-pc-windows-msvc with crt-static enabled."
}

Write-Host 'Static CRT verification passed: no versioned Visual C++ Redistributable-family imports.'
