[CmdletBinding()]
param(
    [string[]]$Examples = @(
        "simple-net-intercept",
        "simple-js-bridge",
        "rune-cef-playground"
    ),
    [string]$OutputDir = "",
    [double]$DurationSeconds = 4.5,
    [int]$TimeoutSeconds = 90,
    [switch]$SkipBuild
)
$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest
. (Join-Path $PSScriptRoot "common.ps1")

function Write-Utf8NoBom([string]$Path, [string]$Text) {
    [System.IO.File]::WriteAllText($Path, $Text, [System.Text.UTF8Encoding]::new($false))
}

function Assert-ValidPng([string]$Path) {
    if (-not (Test-Path -LiteralPath $Path)) {
        throw "Missing headless snapshot PNG: $Path"
    }
    $bytes = [System.IO.File]::ReadAllBytes($Path)
    if ($bytes.Length -lt 64) {
        throw "Headless snapshot PNG is unexpectedly small ($($bytes.Length) B): $Path"
    }
    if ($bytes[0] -ne 0x89 -or $bytes[1] -ne 0x50 -or $bytes[2] -ne 0x4E -or $bytes[3] -ne 0x47) {
        throw "Invalid PNG header in $Path"
    }
}

function New-SmokeScriptJson([string]$ExampleName) {
    switch ($ExampleName) {
        "simple-net-intercept" {
            return (ConvertTo-Json -InputObject @(
                @{ t = 1.4; type = "tap"; x = 100; y = 128 },
                @{ t = 2.4; type = "tap"; x = 275; y = 128 },
                @{ t = 3.4; type = "tap"; x = 490; y = 128 }
            ) -Depth 4)
        }
        "simple-js-bridge" {
            return (ConvertTo-Json -InputObject @(
                @{ t = 1.4; type = "tap"; key = "sb-call-js"; wait_s = 2.0 },
                @{ t = 2.6; type = "tap"; x = 130; y = 200 }
            ) -Depth 4)
        }
        "rune-cef-playground" {
            return (ConvertTo-Json -InputObject @(
                @{ t = 1.5; type = "tap"; key = "pg-run-net-demo"; wait_s = 2.0 },
                @{ t = 3.0; type = "tap"; key = "pg-run-upload-demo"; wait_s = 2.0 }
            ) -Depth 4)
        }
        default { return $null }
    }
}

Push-Location $PocRoot
try {
    $null = Ensure-CefSdk ""
    if ([string]::IsNullOrWhiteSpace($env:CARGO_TARGET_DIR)) {
        $env:CARGO_TARGET_DIR = Resolve-TargetDir ""
    }
    $targetDir = Resolve-TargetDir ""
    if ([string]::IsNullOrWhiteSpace($OutputDir)) {
        $OutputDir = New-PocDirectory (Resolve-ValidationDir "smoke-headless" "")
    } else {
        $OutputDir = New-PocDirectory $OutputDir
    }
    if ([string]::IsNullOrWhiteSpace($env:CEF_RS_DISABLE_GPU)) {
        $env:CEF_RS_DISABLE_GPU = "swiftshader"
    }

    $passed = 0
    foreach ($ex in $Examples) {
        Write-Host "=== [Smoke: $ex] Preparing ==="
        $stagedExe = $null
        if ($ex -eq "rune-cef-playground") {
            if (-not $SkipBuild) {
                & (Join-Path $PSScriptRoot "run-playground.ps1") -BuildOnly
                if ($LASTEXITCODE -ne 0) { throw "run-playground.ps1 -BuildOnly failed ($LASTEXITCODE)" }
            }
            $stagedExe = Join-Path $targetDir "playground-staging\debug\rune-cef-playground.exe"
        } else {
            if (-not $SkipBuild) {
                & (Join-Path $PSScriptRoot "run-simple.ps1") -Example $ex -BuildOnly
                if ($LASTEXITCODE -ne 0) { throw "run-simple.ps1 -Example $ex -BuildOnly failed ($LASTEXITCODE)" }
            }
            $stagedExe = Join-Path $targetDir "simple-staging\$ex-debug\$ex.exe"
        }
        if (-not (Test-Path -LiteralPath $stagedExe)) {
            throw "Staged executable missing for ${ex}: $stagedExe"
        }

        $snapPath = Join-Path $OutputDir "$ex.png"
        $treePath = Join-Path $OutputDir "$ex-tree.json"
        if (Test-Path -LiteralPath $snapPath) { Remove-Item -Force -LiteralPath $snapPath }
        if (Test-Path -LiteralPath $treePath) { Remove-Item -Force -LiteralPath $treePath }

        $cliArgs = @(
            "--snap", $snapPath,
            "--tree", $treePath,
            "--realtime",
            "--duration", "$DurationSeconds",
            "--fps", "15"
        )
        $scriptJson = New-SmokeScriptJson $ex
        if ($null -ne $scriptJson) {
            $scriptPath = Join-Path $OutputDir "$ex-script.json"
            Write-Utf8NoBom -Path $scriptPath -Text $scriptJson
            $cliArgs += @("--script", $scriptPath)
        }

        Write-Host "Running headless smoke for $ex (${DurationSeconds}s)..."
        $proc = Start-Process -FilePath $stagedExe -ArgumentList $cliArgs -WorkingDirectory (Split-Path -Parent $stagedExe) -PassThru -NoNewWindow
        $null = $proc.Handle
        $exited = $proc.WaitForExit($TimeoutSeconds * 1000)
        if (-not $exited) {
            try { $proc.Kill() } catch {}
            throw "Headless smoke for $ex timed out after ${TimeoutSeconds}s"
        }
        $proc.WaitForExit()
        $exitCode = $proc.ExitCode
        if ($exitCode -ne 0) {
            throw "Headless smoke for $ex failed with exit code $exitCode"
        }
        Assert-ValidPng $snapPath
        if (-not (Test-Path -LiteralPath $treePath)) {
            throw "Missing headless UI tree dump: $treePath"
        }
        $treeRaw = Get-Content -Raw -LiteralPath $treePath
        if ($treeRaw -match "CEF failed to start:") {
            throw "Headless smoke for $ex reported startup failure in UI tree!"
        }
        $sizeKb = [Math]::Round(((Get-Item $snapPath).Length / 1KB), 1)
        Write-Host "SMOKE_OK name=$ex snap_kb=$sizeKb tree_bytes=$($treeRaw.Length)"
        $passed += 1
    }
    Write-Host "ALL_HEADLESS_SMOKE_OK ($passed/$($Examples.Count))"
} finally {
    Pop-Location
}