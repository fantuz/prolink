# SPDX-License-Identifier: GPL-3.0-only
# Build the per-user Windows Setup for the native Prolink Desktop and exercise
# it: silent install, launch smoke, upgrade (install twice), uninstall.
#
#   windows-setup.ps1 -Target x86_64-pc-windows-msvc -Version 0.7.0 `
#       -BinDir target\x86_64-pc-windows-msvc\release -OutDir dist
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][ValidateSet('x86_64-pc-windows-msvc', 'aarch64-pc-windows-msvc')][string] $Target,
    [Parameter(Mandatory = $true)][string] $Version,
    [Parameter(Mandatory = $true)][string] $BinDir,
    [Parameter(Mandatory = $true)][string] $OutDir,
    [string] $Makensis,
    # CI only: a folder of Mesa llvmpipe DLLs (opengl32.dll, ...). Windows runners
    # have no GPU and only the OpenGL 1.1 GDI renderer, which egui_glow rejects.
    # The DLLs are copied beside the installed exe for the window smoke and
    # removed again before uninstall; they are never part of the package.
    [string] $MesaDir,
    # Skip the window launch (the GL context), keeping --version.
    [switch] $SkipWindowSmoke
)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
$machine = if ($Target -like 'aarch64*') { 43620 } else { 34404 }   # 0xAA64 / 0x8664

if (-not $Makensis) {
    $cmd = Get-Command makensis.exe -ErrorAction SilentlyContinue
    if ($cmd) { $Makensis = $cmd.Source } else { $Makensis = "${env:ProgramFiles(x86)}\NSIS\makensis.exe" }
}
if (-not (Test-Path -LiteralPath $Makensis)) {
    choco install nsis --version=3.11 --yes --no-progress
    if ($LASTEXITCODE -ne 0) { throw "NSIS install failed" }
}
if (-not (Test-Path -LiteralPath $Makensis)) { throw 'NSIS compiler was not installed' }

$stage = Join-Path ([IO.Path]::GetTempPath()) ("prolink-desktop-setup-" + [guid]::NewGuid())
New-Item -ItemType Directory -Path "$stage\payload" | Out-Null
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$out = (Resolve-Path $OutDir).Path
Copy-Item -LiteralPath (Join-Path $BinDir 'prolink-desktop.exe') "$stage\payload\"
Copy-Item -LiteralPath (Join-Path $BinDir 'prolink.exe') "$stage\payload\"
Copy-Item -LiteralPath "$root\LICENSE" "$stage\payload\LICENSE"
Copy-Item -LiteralPath "$PSScriptRoot\prolink-desktop.nsi" "$stage\prolink-desktop.nsi"

$name = "Prolink-Desktop-$Version-$Target-setup.exe"
$setup = Join-Path $out $name
Push-Location $stage
try {
    & $Makensis /NOCD "/DAPP_VERSION=$Version" "/DNATIVE_ARCH=$machine" "/DOUT_FILE=$setup" prolink-desktop.nsi
    if ($LASTEXITCODE -ne 0) { throw "makensis failed ($LASTEXITCODE)" }
} finally { Pop-Location }

$install = Join-Path $env:LOCALAPPDATA 'Programs\Prolink Desktop Preview'
$tkInstall = Join-Path $env:LOCALAPPDATA 'Programs\Prolink Desktop'
$shortcut = Join-Path ([Environment]::GetFolderPath('Programs')) 'Prolink Desktop (preview)\Prolink Desktop (preview).lnk'
$uninstallKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\fantuz.ProlinkDesktopPreview'
$tkKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\fantuz.ProlinkDesktop'
if (Test-Path -LiteralPath $install) { throw "Refusing to test over an existing install: $install" }
if ((Test-Path -LiteralPath $tkInstall) -or (Test-Path -LiteralPath $tkKey)) { throw "Refusing to test beside an existing Tk install" }

# Coexistence: a Tk-shaped install (same dir and key the Tk Setup uses) must survive
# the preview's install, upgrade and uninstall untouched.
New-Item -ItemType Directory -Path $tkInstall | Out-Null
Set-Content -LiteralPath "$tkInstall\ProlinkDesktop.exe" -Value "fake tk payload"
New-Item -Path $tkKey -Force | Out-Null
Set-ItemProperty -Path $tkKey -Name DisplayName -Value "Prolink Desktop"
Set-ItemProperty -Path $tkKey -Name DisplayVersion -Value "0.0.0-tk"

function Invoke-Setup([string] $Exe, [string[]] $SetupArgs) {
    $p = Start-Process -FilePath $Exe -ArgumentList $SetupArgs -Wait -PassThru
    if ($p.ExitCode -ne 0) { throw "$Exe $SetupArgs exited $($p.ExitCode)" }
}

# prolink-desktop.exe is a GUI-subsystem program: PowerShell neither waits for
# it nor captures its output with `& exe`, so redirect stdout to a file.
function Get-GuiOutput([string] $Exe, [string[]] $Arguments) {
    $out = Join-Path $stage "gui-output.txt"
    $p = Start-Process -FilePath $Exe -ArgumentList $Arguments -Wait -PassThru -NoNewWindow -RedirectStandardOutput $out
    if ($p.ExitCode -ne 0) { throw "$Exe $Arguments exited $($p.ExitCode)" }
    return (Get-Content -LiteralPath $out -Raw).Trim()
}
# Silent install; installed binaries run; the window opens and closes itself.
Invoke-Setup $setup @('/S')
foreach ($f in 'prolink-desktop.exe', 'prolink.exe', 'LICENSE', 'Uninstall.exe') {
    if (-not (Test-Path -LiteralPath (Join-Path $install $f))) { throw "Missing after install: $f" }
}
$ver = Get-GuiOutput "$install\prolink-desktop.exe" @("--version")
if ($ver -ne "prolink-desktop $Version") { throw "Unexpected desktop version: $ver" }
$helper = (& "$install\prolink.exe" --version).Trim()
if ($helper -ne "prolink $Version") { throw "Unexpected helper version: $helper" }
if (-not $SkipWindowSmoke) {
    $mesa = @()
    if ($MesaDir) {
        foreach ($dll in Get-ChildItem -LiteralPath $MesaDir -Filter *.dll -File -Recurse) {
            Copy-Item -LiteralPath $dll.FullName "$install\"
            $mesa += Join-Path $install $dll.Name
        }
        if (-not (Test-Path -LiteralPath "$install\opengl32.dll")) { throw "No opengl32.dll in -MesaDir" }
    }
    $err = Join-Path $stage "smoke.err"
    $p = Start-Process -FilePath "$install\prolink-desktop.exe" -ArgumentList "--role", "test-deck", "--smoke-exit" -PassThru -RedirectStandardError $err
    if (-not $p.WaitForExit(60000)) { $p.Kill(); throw "prolink-desktop --smoke-exit did not exit within 60 s" }
    $code = $p.ExitCode
    # Remove the CI-only Mesa DLLs before anything else: they are not payload.
    $mesa | Remove-Item -Force
    if ($code -ne 0) {
        Get-Content -LiteralPath $err -ErrorAction SilentlyContinue | ForEach-Object { Write-Host "stderr: $_" }
        throw "prolink-desktop --smoke-exit exited $code"
    }
}

# Upgrade: installing again over the existing install succeeds.
Invoke-Setup $setup @("/S")
if (-not (Test-Path -LiteralPath "$install\prolink-desktop.exe")) { throw "Upgrade lost the application" }
if ((Get-ItemPropertyValue -Path $uninstallKey -Name DisplayVersion) -ne $Version) { throw "DisplayVersion after upgrade is not $Version" }
if (-not (Test-Path -LiteralPath $shortcut)) { throw "Start Menu shortcut missing after install" }

# Uninstall: the install directory is gone (the uninstaller copies itself, so wait).
Invoke-Setup "$install\Uninstall.exe" @('/S')
$deadline = (Get-Date).AddSeconds(60)
while ((Test-Path -LiteralPath $install) -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 500 }
if (Test-Path -LiteralPath $install) { throw "Install directory still exists: $install" }
if (Test-Path -LiteralPath $uninstallKey) { throw "Uninstall registry key still exists" }
if (Test-Path -LiteralPath $shortcut) { throw "Start Menu shortcut still exists" }
if (Test-Path -LiteralPath (Split-Path $shortcut)) { throw "Start Menu folder still exists" }
if (-not (Test-Path -LiteralPath "$tkInstall\ProlinkDesktop.exe")) { throw "Preview uninstall removed the Tk install" }
if ((Get-ItemPropertyValue -Path $tkKey -Name DisplayVersion) -ne "0.0.0-tk") { throw "Preview changed the Tk uninstall key" }
Remove-Item -Recurse -Force $tkInstall
Remove-Item -Force -Path $tkKey

Remove-Item -Recurse -Force $stage
Write-Host "Setup built and exercised: $setup"
