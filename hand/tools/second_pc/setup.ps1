# Sets a second PC up for the desktop tests; run it again to bring the program up to date.
# Python goes into the user's own folder. Only Firefox may ask for an administrator.
$ErrorActionPreference = "Continue"
$ProgressPreference = "SilentlyContinue"
$base = "@BASE@"
$dir = "$env:USERPROFILE\sight"
$log = "$env:TEMP\sight_setup.log"

function Say($text) {
    $line = "$(Get-Date -Format HH:mm:ss) $text"
    Write-Host $line
    Add-Content $log $line
    try { Invoke-WebRequest "$base/in/setup.log" -Method Post -InFile $log -UseBasicParsing | Out-Null } catch { }
}

Set-Content $log "setup"
$py = "$env:LOCALAPPDATA\Programs\Python\Python314\python.exe"
if (-not (Test-Path $py)) {
    Say "installing Python"
    winget install -e --id Python.Python.3.14 --scope user --silent --accept-package-agreements --accept-source-agreements
}
Say "python: $(Test-Path $py)"

# Without an administrator the installer reports success and installs nothing.
$firefox = "$env:ProgramFiles\Mozilla Firefox\firefox.exe"
if (-not (Test-Path $firefox)) {
    Say "installing Firefox (Windows asks for permission)"
    Start-Process winget -Verb RunAs -Wait -ArgumentList "install -e --id Mozilla.Firefox --force --silent --accept-package-agreements --accept-source-agreements"
}
Say "firefox: $(Test-Path $firefox)"

Say "copying the program"
New-Item -ItemType Directory -Force $dir | Out-Null
Invoke-WebRequest "$base/sight.zip" -OutFile "$env:TEMP\sight.zip" -UseBasicParsing
Expand-Archive "$env:TEMP\sight.zip" $dir -Force
Set-Content "$dir\address.txt" $base

$env:SIGHT_TOKEN = "check"
$env:SIGHT_MODELS_DIR = "$dir\eye\models"
$eye = Start-Process "$dir\eye\target\release\sight-server.exe" -WorkingDirectory "$dir\eye" -PassThru -WindowStyle Hidden
$health = $null
foreach ($i in 1..60) {
    Start-Sleep 1
    try { $health = Invoke-RestMethod http://127.0.0.1:48721/health; break } catch { }
    if ($eye.HasExited) { break }
}
if ($health) { Say "eye: $($health.tier1.backend_name)" } else { Say "eye: did not start ($($eye.ExitCode))" }
if (-not $eye.HasExited) { Stop-Process -Id $eye.Id }
Say "ready"
