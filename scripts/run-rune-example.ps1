[CmdletBinding()]
param(
    [ValidateSet('Threaded', 'Integrated')][string]$Mode = 'Threaded',
    [ValidateSet('D3d11', 'Software', 'Auto')][string]$Backend = 'D3d11',
    [switch]$NativeHwnd,
    [ValidateSet('Rune', 'Win32', 'Cef')][string]$ContextMenu = 'Rune',
    [string]$Url = '',
    [ValidateRange(0, 60)][int]$SmokeSeconds = 0,
    [switch]$VerifyTests,
    [switch]$Release,
    [switch]$BuildOnly,
    [string]$CefPath = '',
    [string]$TargetDir = '',
    [string]$StagingRoot = ''
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
. (Join-Path $PSScriptRoot 'common.ps1')

$oldCef = $env:CEF_PATH
$oldTarget = $env:CARGO_TARGET_DIR
$oldCl = $env:CL
$oldPath = $env:PATH
$oldLoc = Get-Location

try {
    Set-Location $PocRoot
    $ninja = Resolve-Ninja
    $env:PATH = (Split-Path -Parent $ninja) + ';' + $env:PATH
    Import-MsvcEnvironment
    Set-Utf8CompilerFlag

    if ([string]::IsNullOrWhiteSpace($CefPath)) {
        if ($env:CEF_PATH) { $CefPath = $env:CEF_PATH }
        else { $CefPath = Join-Path $PocRoot ".cef\${PocCefVersion}_windows_x86_64" }
    }
    $cef = Resolve-CefPath ([IO.Path]::GetFullPath($CefPath))
    $target = if (-not [string]::IsNullOrWhiteSpace($TargetDir)) {
        Resolve-TargetDir $TargetDir
    } elseif (-not [string]::IsNullOrWhiteSpace($env:CARGO_TARGET_DIR)) {
        Get-PocFullPath $env:CARGO_TARGET_DIR
    } else {
        Resolve-TargetDir ''
    }
    $env:CEF_PATH = $cef
    $env:CARGO_TARGET_DIR = $target

    $profile = if ($Release) { 'release' } else { 'debug' }
    $cargoArgs = @('build', '--locked', '--target', $PocTarget)
    if ($Release) { $cargoArgs += '--release' }

    Write-Host "Building cef-rs-helper ($profile)..."
    Invoke-Checked 'cargo' ($cargoArgs + @('-p', 'cef-rs-rune-helper', '--bin', 'cef-rs-helper'))

    Write-Host "Building rune-cef-example ($profile)..."
    Invoke-Checked 'cargo' ($cargoArgs + @('-p', 'cef-rs-rune-examples', '--bin', 'rune-cef-example'))

    $binDir = Join-Path $target "$PocTarget\$profile"
    $hostExe = Join-Path $binDir 'rune-cef-example.exe'
    $helperExe = Join-Path $binDir 'cef-rs-helper.exe'
    $resolvedStaging = if (-not [string]::IsNullOrWhiteSpace($StagingRoot) -and -not [IO.Path]::IsPathRooted($StagingRoot)) {
        [IO.Path]::GetFullPath((Join-Path $PocRoot $StagingRoot))
    } else {
        $StagingRoot
    }
    $bundleDir = Join-Path (Resolve-ComponentBundlesRoot $resolvedStaging) "rune-cef-example-$profile"

    $packed = & (Join-Path $PSScriptRoot 'package-component.ps1') `
        -HostExecutable $hostExe `
        -HelperExecutable $helperExe `
        -CefPath $cef `
        -OutputDirectory $bundleDir `
        -HostBuildVersion "rune-cef-example-$profile"
    if ($LASTEXITCODE -ne 0) { throw "package-component.ps1 failed ($LASTEXITCODE)" }

    Write-Host "Packaged rune-cef-example: $packed"
    if ($BuildOnly) {
        Write-Output $packed
        return
    }

    $cacheRoot = if ($VerifyTests) {
        Resolve-PocTempDir "rune-cef-example-verify-$profile-$PID"
    } else {
        Resolve-PocTempDir "rune-cef-example-cache-$profile"
    }
    $stagedExe = Join-Path $packed 'rune-cef-example.exe'
    $cliArgs = @(
        '--bundle', $packed,
        '--helper', (Join-Path $packed 'cef-rs-helper.exe'),
        '--cache-root', $cacheRoot,
        '--mode', $Mode,
        '--backend', $Backend,
        '--context-menu', $ContextMenu.ToLowerInvariant()
    )
    if ($NativeHwnd) { $cliArgs += @('--host-mode', 'native-hwnd') }
    if (-not [string]::IsNullOrWhiteSpace($Url)) { $cliArgs += @('--url', $Url) }
    if ($SmokeSeconds -gt 0) { $cliArgs += @('--smoke-ms', [string]($SmokeSeconds * 1000)) }
    if ($VerifyTests) { $cliArgs += @('--verify-tests', 'true') }

    Invoke-Checked $stagedExe $cliArgs
} finally {
    Set-Location $oldLoc
    $env:CEF_PATH = $oldCef
    $env:CARGO_TARGET_DIR = $oldTarget
    $env:CL = $oldCl
    $env:PATH = $oldPath
}
