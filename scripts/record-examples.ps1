[CmdletBinding()]
param(
    [string[]]$Examples = @(
        "rune-cef-demo",
        "rune-cef-example",
        "rune-cef-playground",
        "minimal-browser",
        "simple-tabs",
        "simple-js-bridge",
        "simple-net-intercept"
    ),
    [string]$OutputDir = "",
    [string]$StripDir = "",
    [double]$StartSeconds = 2.0,
    [double]$DurationSeconds = 4.0,
    [int]$Fps = 30,
    [double]$Scale = 1.0,
    [int]$Crf = 20,
    [switch]$GenerateWebp,
    [int]$WebpWidth = 1200,
    [int]$WebpFps = 12,
    [string]$FfmpegDir = "",
    [switch]$SkipBuild
)
$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest

$validExamples = @(
    "rune-cef-demo",
    "rune-cef-example",
    "rune-cef-playground",
    "minimal-browser",
    "simple-tabs",
    "simple-js-bridge",
    "simple-net-intercept"
)
$Examples = @(
    foreach ($item in $Examples) {
        foreach ($part in ($item -split ',')) {
            $trimmed = $part.Trim()
            if (-not [string]::IsNullOrWhiteSpace($trimmed)) {
                if ($validExamples -notcontains $trimmed) {
                    throw "Unknown example '$trimmed'. Valid values: $($validExamples -join ', ')"
                }
                $trimmed
            }
        }
    }
)

. (Join-Path $PSScriptRoot "common.ps1")

function Resolve-FfmpegBinDir {
    param([string]$ExplicitDir)
    if (-not [string]::IsNullOrWhiteSpace($ExplicitDir)) {
        $cand = Join-Path $ExplicitDir "ffmpeg.exe"
        if (-not (Test-Path $cand)) { throw "ffmpeg.exe not found in explicit directory: $ExplicitDir" }
        return $ExplicitDir
    }
    $onPath = Get-Command "ffmpeg.exe" -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($onPath) {
        return (Split-Path -Parent $onPath.Source)
    }
    $searchRoots = @(
        (Join-Path $env:LOCALAPPDATA "Microsoft\WinGet\Packages"),
        "C:\ffmpeg\bin",
        (Join-Path $env:USERPROFILE "scoop\shims"),
        "C:\ProgramData\chocolatey\bin"
    )
    foreach ($root in $searchRoots) {
        if (Test-Path $root) {
            $hit = Get-ChildItem -Path $root -Filter "ffmpeg.exe" -Recurse -ErrorAction SilentlyContinue -Depth 4 |
                Select-Object -First 1
            if ($hit) {
                return $hit.DirectoryName
            }
        }
    }
    throw "ffmpeg.exe not found on PATH or standard install locations; pass -FfmpegDir"
}

function Write-Utf8NoBom {
    param([string]$Path, [string]$Text)
    $enc = [System.Text.UTF8Encoding]::new($false)
    [System.IO.File]::WriteAllText($Path, $Text, $enc)
}

function Get-DefaultDuration {
    param([string]$ExampleName, [double]$Fallback)
    switch ($ExampleName) {
        "rune-cef-playground" { return 7.0 }
        "simple-net-intercept" { return 5.0 }
        default { return $Fallback }
    }
}

function New-InteractiveScriptJson {
    param([string]$ExampleName, [double]$Start)
    $t = { param([double]$offset) [Math]::Round($Start + $offset, 3) }
    switch ($ExampleName) {
        "rune-cef-demo" {
            $events = @(
                @{ t = (& $t 0.6); type = "tap"; key = "find-toggle"; wait_s = 2.0 },
                @{ t = (& $t 1.6); type = "tap"; key = "zoom-in" },
                @{ t = (& $t 2.8); type = "tap"; key = "zoom-reset" }
            )
            return (ConvertTo-Json -InputObject @($events) -Depth 4)
        }
        "rune-cef-example" {
            $events = @(
                @{ t = (& $t 0.8); type = "tap"; key = "new-tab-btn"; wait_s = 2.0 },
                @{ t = (& $t 2.4); type = "tap"; key = "tab-1"; wait_s = 2.0 }
            )
            return (ConvertTo-Json -InputObject @($events) -Depth 4)
        }
        "rune-cef-playground" {
            $events = @(
                @{ t = (& $t 0.4); type = "tap"; key = "pg-run-net-demo"; wait_s = 2.0 },
                @{ t = (& $t 2.1); type = "tap"; key = "rule-file-dlg-btn"; wait_s = 2.0 },
                @{ t = (& $t 2.7); type = "tap"; x = 629; y = 305 },
                @{ t = (& $t 3.8); type = "tap"; key = "pg-run-upload-demo"; wait_s = 2.0 },
                @{ t = (& $t 5.5); type = "tap"; key = "pg-insp-events"; wait_s = 2.0 }
            )
            return (ConvertTo-Json -InputObject @($events) -Depth 4)
        }
        "simple-tabs" {
            $events = @(
                @{ t = (& $t 0.8); type = "tap"; key = "st-new"; wait_s = 2.0 },
                @{ t = (& $t 2.4); type = "tap"; key = "st-tab-1"; wait_s = 2.0 }
            )
            return (ConvertTo-Json -InputObject @($events) -Depth 4)
        }
        "simple-js-bridge" {
            $events = @(
                @{ t = (& $t 0.8); type = "tap"; key = "sb-call-js"; wait_s = 2.0 },
                @{ t = (& $t 2.0); type = "tap"; x = 130; y = 200 }
            )
            return (ConvertTo-Json -InputObject @($events) -Depth 4)
        }
        "simple-net-intercept" {
            $events = @(
                @{ t = (& $t 0.6); type = "tap"; x = 100; y = 128 },
                @{ t = (& $t 1.9); type = "tap"; x = 275; y = 128 },
                @{ t = (& $t 3.2); type = "tap"; x = 490; y = 128 }
            )
            return (ConvertTo-Json -InputObject @($events) -Depth 4)
        }
        default {
            return $null
        }
    }
}

$explicitDuration = $PSBoundParameters.ContainsKey('DurationSeconds')
$oldPath = $env:PATH
$tempScriptDir = Join-Path ([System.IO.Path]::GetTempPath()) "cef-rs-rune-rec-scripts-$PID"
New-Item -ItemType Directory -Force -Path $tempScriptDir | Out-Null

Push-Location $PocRoot
try {
    $ffmpegBin = Resolve-FfmpegBinDir -ExplicitDir $FfmpegDir
    $env:PATH = "$ffmpegBin;$env:PATH"
    $ffmpegExe = Join-Path $ffmpegBin "ffmpeg.exe"
    $ffprobeExe = Join-Path $ffmpegBin "ffprobe.exe"
    $hasFfprobe = Test-Path $ffprobeExe

    if ([string]::IsNullOrWhiteSpace($OutputDir)) {
        $OutputDir = Join-Path $PocRoot "recordings"
    } elseif (-not [System.IO.Path]::IsPathRooted($OutputDir)) {
        $OutputDir = [System.IO.Path]::GetFullPath((Join-Path $PocRoot $OutputDir))
    }
    if ([string]::IsNullOrWhiteSpace($StripDir)) {
        $StripDir = $OutputDir
    } elseif (-not [System.IO.Path]::IsPathRooted($StripDir)) {
        $StripDir = [System.IO.Path]::GetFullPath((Join-Path $PocRoot $StripDir))
    }
    New-Item -ItemType Directory -Force -Path $OutputDir | Out-Null
    New-Item -ItemType Directory -Force -Path $StripDir | Out-Null

    if ([string]::IsNullOrWhiteSpace($env:CARGO_TARGET_DIR)) {
        $env:CARGO_TARGET_DIR = Resolve-TargetDir ""
    }
    $targetDir = Resolve-TargetDir ""
    $bundlesRoot = Resolve-ComponentBundlesRoot ""

    $results = @()
    foreach ($ex in $Examples) {
        Write-Host ""
        Write-Host "=== [$ex] Preparing bundle ==="
        $stagedExe = $null
        $extraAppArgs = @()

        switch ($ex) {
            "rune-cef-demo" {
                if (-not $SkipBuild) {
                    & (Join-Path $PSScriptRoot "run-rune.ps1") -BuildOnly
                    if ($LASTEXITCODE -ne 0) { throw "run-rune.ps1 -BuildOnly failed ($LASTEXITCODE)" }
                }
                $stagedExe = Join-Path $targetDir "rune-staging\debug\rune-cef-demo.exe"
            }
            "rune-cef-example" {
                if (-not $SkipBuild) {
                    & (Join-Path $PSScriptRoot "run-rune-example.ps1") -BuildOnly | Out-Null
                    if ($LASTEXITCODE -ne 0) { throw "run-rune-example.ps1 -BuildOnly failed ($LASTEXITCODE)" }
                }
                $bundleDir = Join-Path $bundlesRoot "rune-cef-example-debug"
                $stagedExe = Join-Path $bundleDir "rune-cef-example.exe"
                $cacheDir = Resolve-PocTempDir "rec-example-cache-$PID"
                $extraAppArgs = @(
                    "--bundle", $bundleDir,
                    "--helper", (Join-Path $bundleDir "cef-rs-helper.exe"),
                    "--cache-root", $cacheDir,
                    "--mode", "Threaded",
                    "--backend", "D3d11",
                    "--context-menu", "cef"
                )
            }
            "rune-cef-playground" {
                if (-not $SkipBuild) {
                    & (Join-Path $PSScriptRoot "run-playground.ps1") -BuildOnly
                    if ($LASTEXITCODE -ne 0) { throw "run-playground.ps1 -BuildOnly failed ($LASTEXITCODE)" }
                }
                $stagedExe = Join-Path $targetDir "playground-staging\debug\rune-cef-playground.exe"
            }
            default {
                if (-not $SkipBuild) {
                    & (Join-Path $PSScriptRoot "run-simple.ps1") -Example $ex -BuildOnly
                    if ($LASTEXITCODE -ne 0) { throw "run-simple.ps1 -Example $ex -BuildOnly failed ($LASTEXITCODE)" }
                }
                $stagedExe = Join-Path $targetDir "simple-staging\$ex-debug\$ex.exe"
            }
        }

        if (-not (Test-Path $stagedExe)) {
            throw "Staged executable missing for ${ex}: $stagedExe"
        }

        $dur = if ($explicitDuration) { $DurationSeconds } else { Get-DefaultDuration -ExampleName $ex -Fallback $DurationSeconds }
        $every = [Math]::Max(1, [int][Math]::Round(($dur * $Fps) / 8.0))
        $videoPath = Join-Path $OutputDir "$ex.mp4"
        $stripPath = Join-Path $StripDir "$ex-strip.png"
        if (Test-Path $videoPath) { Remove-Item -Force $videoPath }
        if (Test-Path $stripPath) { Remove-Item -Force $stripPath }

        $cliArgs = @(
            "--video", $videoPath,
            "--strip", $stripPath,
            "--every", "$every",
            "--cols", "4",
            "--realtime",
            "--start", "$StartSeconds",
            "--duration", "$dur",
            "--fps", "$Fps",
            "--scale", "$Scale",
            "--codec", "h264",
            "--crf", "$Crf"
        )

        $scriptJson = New-InteractiveScriptJson -ExampleName $ex -Start $StartSeconds
        if ($null -ne $scriptJson) {
            $scriptPath = Join-Path $tempScriptDir "$ex.json"
            Write-Utf8NoBom -Path $scriptPath -Text $scriptJson
            $cliArgs += @("--script", $scriptPath, "--pointer")
        }
        $cliArgs += $extraAppArgs

        Write-Host "Recording $ex (${dur}s) -> $videoPath"
        & $stagedExe @cliArgs
        $ec = $LASTEXITCODE
        if ($ec -ne 0) {
            throw "Headless recording failed for $ex with exit code $ec"
        }
        if (-not (Test-Path $videoPath) -or (Get-Item $videoPath).Length -le 0) {
            throw "Missing or empty output video: $videoPath"
        }
        if (-not (Test-Path $stripPath) -or (Get-Item $stripPath).Length -le 0) {
            throw "Missing or empty contact sheet: $stripPath"
        }

        $webpKb = $null
        if ($GenerateWebp) {
            $webpPath = Join-Path $OutputDir "$ex.webp"
            if (Test-Path $webpPath) { Remove-Item -Force $webpPath }
            & $ffmpegExe -y -v error -i $videoPath `
                -vf "fps=$WebpFps,scale='min(${WebpWidth},iw)':-2:flags=lanczos" `
                -c:v libwebp_anim -lossless 0 -quality 82 -compression_level 4 -loop 0 -an $webpPath
            if ($LASTEXITCODE -ne 0 -or -not (Test-Path $webpPath)) {
                throw "Failed to generate animated WebP for $ex"
            }
            $webpKb = [Math]::Round(((Get-Item $webpPath).Length / 1KB), 1)
        }

        $probeInfo = "ffprobe unavailable"
        if ($hasFfprobe) {
            $probeRaw = & $ffprobeExe -v error -select_streams v:0 `
                -show_entries stream=codec_name,width,height,nb_frames,avg_frame_rate,duration `
                -of default=noprint_wrappers=1:nokey=0 $videoPath
            if ($LASTEXITCODE -ne 0) { throw "ffprobe failed for $videoPath" }
            $probeInfo = ($probeRaw -join "; ")
        }
        $sizeKb = [Math]::Round(((Get-Item $videoPath).Length / 1KB), 1)
        $webpMsg = if ($null -ne $webpKb) { "webp_kb=$webpKb " } else { "" }
        Write-Host "RECORD_OK name=$ex size_kb=$sizeKb ${webpMsg}$probeInfo"
        $results += [PSCustomObject]@{
            Name = $ex
            Video = $videoPath
            Strip = $stripPath
            SizeKb = $sizeKb
            WebpKb = $webpKb
            Probe = $probeInfo
        }
    }

    Write-Host ""
    Write-Host "ALL_RECORDINGS_OK count=$($results.Count) dir=$OutputDir"
} finally {
    $env:PATH = $oldPath
    if (Test-Path $tempScriptDir) {
        Remove-Item -Recurse -Force $tempScriptDir -ErrorAction SilentlyContinue
    }
    Pop-Location
}
