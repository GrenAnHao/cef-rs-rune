[CmdletBinding()]
param(
    [ValidateSet("minimal-browser", "simple-tabs", "simple-js-bridge", "simple-net-intercept")][string]$Example = "minimal-browser",
    [string]$Url = "",
    [int]$SmokeSeconds = 0,
    [switch]$Release,
    [switch]$BuildOnly,
    [string]$CefPath = ""
)
$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest

. (Join-Path $PSScriptRoot "common.ps1")

Push-Location $PocRoot
try {
    $ninja = Resolve-Ninja
    $env:PATH = (Split-Path -Parent $ninja) + ";" + $env:PATH
    Import-MsvcEnvironment
    Set-Utf8CompilerFlag

    if ([string]::IsNullOrWhiteSpace($env:CARGO_TARGET_DIR)) {
        $env:CARGO_TARGET_DIR = Resolve-TargetDir ""
    }
    $targetTriple = "x86_64-pc-windows-msvc"
    $profileDir = if ($Release) { "release" } else { "debug" }
    $cefPath = Ensure-CefSdk $CefPath
    $env:CEF_PATH = $cefPath

    Write-Host "Building cef-rs-helper ($profileDir)..."
    $helperArgs = @("build", "--locked", "--target", $targetTriple, "-p", "cef-rs-rune-helper", "--bin", "cef-rs-helper")
    if ($Release) { $helperArgs += "--release" }
    & cargo @helperArgs
    if ($LASTEXITCODE -ne 0) { throw "Failed to build cef-rs-helper ($LASTEXITCODE)" }

    Write-Host "Building $Example ($profileDir)..."
    $binArgs = @("build", "--locked", "--target", $targetTriple, "-p", "cef-rs-rune-simple", "--bin", $Example)
    if ($Release) { $binArgs += "--release" }
    & cargo @binArgs
    if ($LASTEXITCODE -ne 0) { throw "Failed to build $Example ($LASTEXITCODE)" }

    $binDir = Join-Path (Join-Path $env:CARGO_TARGET_DIR $targetTriple) $profileDir
    $hostExe = Join-Path $binDir "$Example.exe"
    $helperExe = Join-Path $binDir "cef-rs-helper.exe"
    $stageDir = Join-Path (Join-Path $env:CARGO_TARGET_DIR "simple-staging") "$Example-$profileDir"

    & (Join-Path $PSScriptRoot "package-component.ps1") `
        -HostExecutable $hostExe `
        -HelperExecutable $helperExe `
        -CefPath $cefPath `
        -OutputDirectory $stageDir `
        -HostBuildVersion "0.1.0"
    if ($LASTEXITCODE -ne 0) { throw "package-component.ps1 failed ($LASTEXITCODE)" }

    $stagedExe = Join-Path $stageDir "$Example.exe"
    if ($BuildOnly) {
        Write-Host "Staged $Example bundle at: $stagedExe"
        exit 0
    }

    $runArgs = @()
    if ($Example -eq "minimal-browser") {
        if (-not [string]::IsNullOrWhiteSpace($Url)) {
            $runArgs += @("--url", $Url)
        }
        if ($SmokeSeconds -gt 0) {
            $runArgs += @("--smoke-ms", "$($SmokeSeconds * 1000)")
        }
    }

    Write-Host "Launching $stagedExe $($runArgs -join ' ')"
    & $stagedExe @runArgs
    exit $LASTEXITCODE
} finally {
    Pop-Location
}
