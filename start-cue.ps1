<#
.SYNOPSIS
    One-command launcher for AgentDigitalSight (Eye + Hand + LM Studio + Cue Web UI).
.DESCRIPTION
    Starts sight-server (:48721), sight-hand (:48722), LM Studio (:1234 if installed),
    and Cue (0.0.0.0:48720) for local and Tailscale mobile/desktop control.
    Press Ctrl+C to shut down all services cleanly.
.EXAMPLE
    .\start-cue.ps1
    .\start-cue.ps1 -GateMode risky
    .\start-cue.ps1 -Backend dry_run -Pin 1234
    .\start-cue.ps1 -Mock
#>
[CmdletBinding()]
param(
    [ValidateSet("strict", "guarded", "risky")]
    [string]$GateMode = "guarded",

    [ValidateSet("win32", "dry_run")]
    [string]$Backend = "win32",

    [string]$Pin = "",
    [int]$Port = 48720,
    [switch]$Mock
)

$ErrorActionPreference = "Stop"
$Root = $PSScriptRoot
$EyeExe = Join-Path $Root "eye\target\release\sight-server.exe"
$HandExe = Join-Path $Root "hand\target\release\sight-hand.exe"
$CueDist = Join-Path $Root "cue\web\dist\index.html"
$DataDir = Join-Path $Root "cue\data"
New-Item -ItemType Directory -Force -Path $DataDir | Out-Null

# Ensure local proxy settings never intercept loopback Eye/Hand/LM Studio calls.
$env:HTTP_PROXY = ""
$env:HTTPS_PROXY = ""
$env:NO_PROXY = "127.0.0.1,localhost"

function Wait-HttpOk([string]$Url, [int]$TimeoutSec = 45) {
    $deadline = (Get-Date).AddSeconds($TimeoutSec)
    while ((Get-Date) -lt $deadline) {
        try {
            $req = [System.Net.WebRequest]::Create($Url)
            $req.Proxy = $null
            $req.Timeout = 2000
            $resp = $req.GetResponse()
            $code = [int]$resp.StatusCode
            $resp.Close()
            if ($code -eq 200) { return $true }
        } catch {}
        Start-Sleep -Milliseconds 400
    }
    return $false
}

# Build frontend bundle if missing.
if (-not (Test-Path $CueDist)) {
    Write-Host "[cue] Building cue/web frontend..." -ForegroundColor Cyan
    Push-Location (Join-Path $Root "cue\web")
    try {
        npm install
        npm run build
    } finally {
        Pop-Location
    }
}

$tailscaleIp = $null
try {
    $tsOut = (& tailscale ip -4 2>$null | Select-Object -First 1)
    if ($tsOut -and $tsOut.Trim() -match '^\d+\.\d+\.\d+\.\d+$') {
        $tailscaleIp = $tsOut.Trim()
    }
} catch {}

$eyeProc = $null
$handProc = $null

try {
    if ($Mock) {
        Write-Host "[cue] Starting in CUE_MOCK=1 demo mode on 0.0.0.0:$Port" -ForegroundColor Yellow
        $env:CUE_MOCK = "1"
    } else {
        $env:CUE_MOCK = "0"
        if (-not (Test-Path $EyeExe)) {
            throw "Missing $EyeExe — run 'cd eye; cargo build --release -p sight-server' first."
        }
        if (-not (Test-Path $HandExe)) {
            throw "Missing $HandExe — run 'cd hand; cargo build --release' first."
        }

        # Start LM Studio local server if installed and not already listening.
        $lms = Join-Path $env:USERPROFILE ".lmstudio\bin\lms.exe"
        if ((Test-Path $lms) -and -not (Wait-HttpOk "http://127.0.0.1:1234/v1/models" 1)) {
            Write-Host "[lms] Starting LM Studio server on :1234..." -ForegroundColor Cyan
            & $lms server start | Out-Null
        }

        $env:SIGHT_TOKEN = "none"
        $env:HAND_TOKEN = "none"
        $env:HAND_BACKEND = $Backend
        $env:HAND_GATE_MODE = $GateMode
        $env:HAND_AUDIT_LOG = Join-Path $DataDir "hand_audit.jsonl"

        Write-Host "[eye] Starting sight-server on 127.0.0.1:48721..." -ForegroundColor Cyan
        $eyeProc = Start-Process -FilePath $EyeExe -WorkingDirectory (Join-Path $Root "eye") `
            -RedirectStandardOutput (Join-Path $DataDir "eye.log") `
            -RedirectStandardError (Join-Path $DataDir "eye.err.log") `
            -NoNewWindow -PassThru
        if (-not (Wait-HttpOk "http://127.0.0.1:48721/health" 45) -or $eyeProc.HasExited) {
            throw "sight-server failed to start on :48721 (is another instance already running? Check cue\data\eye.err.log)."
        }

        Write-Host "[hand] Starting sight-hand on 127.0.0.1:48722 (backend=$Backend, gate_mode=$GateMode)..." -ForegroundColor Cyan
        $handProc = Start-Process -FilePath $HandExe -WorkingDirectory (Join-Path $Root "hand") `
            -RedirectStandardOutput (Join-Path $DataDir "hand.log") `
            -RedirectStandardError (Join-Path $DataDir "hand.err.log") `
            -NoNewWindow -PassThru
        if (-not (Wait-HttpOk "http://127.0.0.1:48722/health" 20) -or $handProc.HasExited) {
            throw "sight-hand failed to start on :48722 (is another instance already running? Check cue\data\hand.err.log)."
        }
    }

    $env:CUE_HOST = "0.0.0.0"
    $env:CUE_PORT = "$Port"
    if ($Pin) { $env:CUE_PIN = $Pin } else { $env:CUE_PIN = "" }

    Write-Host ""
    Write-Host "============================================================" -ForegroundColor Green
    Write-Host "  AgentDigitalSight Cue is LIVE" -ForegroundColor Green
    Write-Host "  Local:     http://127.0.0.1:$Port" -ForegroundColor White
    if ($tailscaleIp) {
        Write-Host "  Tailscale: http://${tailscaleIp}:$Port" -ForegroundColor Yellow
    }
    if (-not $Mock) {
        Write-Host "  Hand:      backend=$Backend | gate_mode=$GateMode" -ForegroundColor Cyan
    } else {
        Write-Host "  Mode:      MOCK DEMO (CUE_MOCK=1)" -ForegroundColor Yellow
    }
    Write-Host "  Press Ctrl+C to stop Eye, Hand, and Cue." -ForegroundColor DarkGray
    Write-Host "============================================================" -ForegroundColor Green
    Write-Host ""

    & python (Join-Path $Root "cue\server\app.py")
} finally {
    Write-Host "`n[cue] Shutting down background services..." -ForegroundColor DarkGray
    foreach ($p in @($handProc, $eyeProc)) {
        if ($p -and -not $p.HasExited) {
            try { Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue } catch {}
        }
    }
}
