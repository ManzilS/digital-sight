<#
.SYNOPSIS
    One-command launcher for AgentDigitalSight (Eye + Hand + LM Studio + Cue Web UI).
.DESCRIPTION
    Starts sight-server (:48721), sight-hand (:48722), LM Studio (:1234 if installed),
    and Cue (:48720). Press Ctrl+C to shut down all services cleanly.

    Security defaults:
      * Cue listens on 127.0.0.1 only. Use -Listen tailscale to reach it from your phone over
        Tailscale (binds only the Tailscale address), or -Listen lan for every network.
      * Whenever Cue listens beyond this computer it needs a PIN. If you don't pass -Pin, a
        random 8-digit PIN is generated and shown here.
      * The eye and hand get fresh random bearer tokens on every start, so other programs on
        this computer can't drive them directly.
      * The hand starts in guarded mode. -GateMode risky (no human approval for any action)
        must be asked for explicitly.
      * In guarded and strict mode some steps (buying, paying, deleting) wait for a person's yes:
        press Allow in Cue, on the phone too, or type ``y <id>`` in this window. The hand takes
        that yes only with a token of its own, which the agent does not have.
      * -Picture also gives the model a picture of the screen, which makes it better. The model must
        be able to see pictures. With a cloud model the picture leaves this computer.
.EXAMPLE
    .\start-cue.ps1                         # this computer only
    .\start-cue.ps1 -Listen tailscale       # phone over Tailscale, PIN generated
    .\start-cue.ps1 -Listen tailscale -Pin 73915264
    .\start-cue.ps1 -Backend dry_run
    .\start-cue.ps1 -Mock
#>
[CmdletBinding()]
param(
    [ValidateSet("strict", "guarded", "risky")]
    [string]$GateMode = "guarded",

    [ValidateSet("win32", "dry_run")]
    [string]$Backend = "win32",

    [ValidateSet("local", "tailscale", "lan")]
    [string]$Listen = "local",

    [string]$Pin = "",
    [int]$Port = 48720,
    [switch]$Picture,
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

# Works in Windows PowerShell 5.1 and PowerShell 7.
$script:Rng = [System.Security.Cryptography.RandomNumberGenerator]::Create()

function New-RandomDigits([int]$Count) {
    $digits = ""
    $buf = New-Object byte[] 1
    while ($digits.Length -lt $Count) {
        $script:Rng.GetBytes($buf)
        if ($buf[0] -lt 250) { $digits += [string]($buf[0] % 10) }  # rejection sampling: no bias
    }
    $digits
}

function New-RandomToken {
    $bytes = New-Object byte[] 32
    $script:Rng.GetBytes($bytes)
    -join ($bytes | ForEach-Object { $_.ToString("x2") })
}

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
$tailscaleName = $null
try {
    $tsOut = (& tailscale ip -4 2>$null | Select-Object -First 1)
    if ($tsOut -and $tsOut.Trim() -match '^\d+\.\d+\.\d+\.\d+$') {
        $tailscaleIp = $tsOut.Trim()
    }
    $tsJson = (& tailscale status --json 2>$null | Out-String)
    if ($tsJson) {
        $dns = ($tsJson | ConvertFrom-Json).Self.DNSName
        if ($dns) { $tailscaleName = $dns.TrimEnd('.') }
    }
} catch {}

switch ($Listen) {
    "local"     { $bindHost = "127.0.0.1" }
    "tailscale" {
        if (-not $tailscaleIp) { throw "-Listen tailscale: no Tailscale address found. Is Tailscale running?" }
        $bindHost = $tailscaleIp
    }
    "lan"       { $bindHost = "0.0.0.0" }
}
if ($Listen -ne "local" -and -not $Pin) { $Pin = New-RandomDigits 8 }
if ($Pin -and $Pin.Length -lt 6) { throw "-Pin must be at least 6 characters." }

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

        if (-not (Test-Path (Join-Path $Root "eye\models\ui_yolov8n.onnx")) -and -not $env:SIGHT_MODELS_DIR) {
            Write-Host "[eye] No model files: the eye will find much less. Run .\setup-models.ps1 once." -ForegroundColor Yellow
        }

        # Start LM Studio local server if installed and not already listening.
        $lms = Join-Path $env:USERPROFILE ".lmstudio\bin\lms.exe"
        if ((Test-Path $lms) -and -not (Wait-HttpOk "http://127.0.0.1:1234/v1/models" 1)) {
            Write-Host "[lms] Starting LM Studio server on :1234..." -ForegroundColor Cyan
            & $lms server start | Out-Null
        }

        # Fresh random tokens each start; Cue reads them from these variables.
        $env:SIGHT_TOKEN = New-RandomToken
        $env:HAND_TOKEN = New-RandomToken
        $env:HAND_APPROVAL_TOKEN = New-RandomToken
        $env:HAND_BACKEND = $Backend
        $env:HAND_GATE_MODE = $GateMode
        $env:HAND_ALLOW_CHECKOUT_PAGE = "1"  # "Proceed to checkout", only when the goal asks for it; buying and paying still ask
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

    if ($Picture) { $env:SIGHT_PICTURE = "on" }
    $env:CUE_HOST = $bindHost
    $env:CUE_PORT = "$Port"
    $env:CUE_ALLOW_ALL_INTERFACES = $(if ($Listen -eq "lan") { "1" } else { "" })
    $env:CUE_ALLOWED_HOSTS = $(if ($tailscaleName) { $tailscaleName } else { "" })
    if ($Pin) { $env:CUE_PIN = $Pin } else { $env:CUE_PIN = "" }

    Write-Host ""
    Write-Host "============================================================" -ForegroundColor Green
    Write-Host "  AgentDigitalSight Cue is LIVE" -ForegroundColor Green
    if ($Listen -eq "local") {
        Write-Host "  Local:     http://127.0.0.1:$Port  (this computer only; -Listen tailscale for your phone)" -ForegroundColor White
    } elseif ($Listen -eq "tailscale") {
        Write-Host "  Tailscale: http://${tailscaleIp}:$Port" -ForegroundColor Yellow
        if ($tailscaleName) { Write-Host "             http://${tailscaleName}:$Port" -ForegroundColor Yellow }
    } else {
        Write-Host "  ALL NETWORKS (Wi-Fi/LAN included) on port $Port" -ForegroundColor Red
    }
    if ($Pin) { Write-Host "  PIN:       $Pin" -ForegroundColor Magenta }
    if ($GateMode -eq "risky") {
        Write-Host "  WARNING:   risky mode - the agent can submit, send, delete and pay without asking." -ForegroundColor Red
    }
    if (-not $Mock) {
        Write-Host "  Hand:      backend=$Backend | gate_mode=$GateMode" -ForegroundColor Cyan
        if ($GateMode -ne "risky") {
            Write-Host "  Approvals: steps like buying or deleting wait for Allow in Cue, or ``y <id>`` typed here" -ForegroundColor Cyan
        }
        if ($env:SIGHT_PICTURE -in @("on", "only")) {
            Write-Host "  Picture:   the model also gets a picture of the screen; a cloud model gets it too" -ForegroundColor Yellow
        }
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
