<#
.SYNOPSIS
    Gets the model files the eye reads the screen with, and checks each one.
.DESCRIPTION
    Downloads into eye\models:
      * the two text models (PP-OCRv4, Apache-2.0), from Hugging Face;
      * a detector, which finds buttons, icons and fields:
          own         our own (Apache-2.0 base, our own labels). The default. 80 MB.
          omniparser  Microsoft's OmniParser v2.0. Better, but its license is AGPL-3.0, so you are
                      asked first. Needs Python; the conversion tools go into a folder of their own.
    Every download is compared with a known SHA-256 before it is put in place. A file that is already
    there is kept; with -Replace the old one is renamed, never deleted.
.EXAMPLE
    .\setup-models.ps1
    .\setup-models.ps1 -Detector omniparser
    .\setup-models.ps1 -OwnDetectorFile D:\somewhere\ui_typed_rtdetrv2_r18_e39.onnx
#>
[CmdletBinding()]
param(
    [ValidateSet("own", "omniparser")]
    [string]$Detector = "own",
    [string]$ModelsDir = "",
    [string]$OwnDetectorFile = "",
    [switch]$AcceptAgpl,
    [switch]$Replace
)

$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"  # the progress bar of Windows PowerShell makes downloads many times slower
[Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
if (-not $ModelsDir) { $ModelsDir = Join-Path $PSScriptRoot "eye\models" }
New-Item -ItemType Directory -Force -Path $ModelsDir | Out-Null
$ModelsDir = (Resolve-Path $ModelsDir).Path
$Work = Join-Path $ModelsDir "download"

# Fixed versions, so that what is downloaded cannot change behind the checksum's back.
$Det = @{ Name = "ppocr_det.onnx"; Sha = "d2a7720d45a54257208b1e13e36a8479894cb74155a5efe29462512d42f49da9"
    Url = "https://huggingface.co/SWHL/RapidOCR/resolve/1cfba2e90fc938db55889873735088de210cc173/PP-OCRv4/ch_PP-OCRv4_det_infer.onnx" }
$Rec = @{ Name = "ppocr_rec.onnx"; Sha = "02672d591fee561a95a2491bd5504d66c812b145d1043026c5658ecc165c7e85"
    Url = "https://huggingface.co/cycloneboy/en_PP-OCRv4_rec_infer/resolve/fe2ad9563440e9001410fc65241cc500ef4265f6/model.onnx" }
$Own = @{ Name = "ui_typed_rtdetrv2_r18_e39.onnx"; Sha = "370e80b60def90441b39612064363786fdfa0b0b76aa0349643d86f9b5e45310"
    Url = "https://github.com/ManzilS/digital-sight/releases/download/models-v1/ui_typed_rtdetrv2_r18_e39.onnx" }
$Omni = @{ Name = "omniparser_icon_detect.pt"; Sha = "dab3d4351ad00b035db829909a4db98354d5a90f6990e4ac00222a9a95d4bf57"
    Url = "https://huggingface.co/microsoft/OmniParser-v2.0/resolve/f55d0750e5b94db2125ef0b45b0fa4a85ddc59b4/icon_detect/model.pt" }

function Get-Sha([string]$Path) { (Get-FileHash -Algorithm SHA256 -LiteralPath $Path).Hash.ToLowerInvariant() }

function Get-Checked($File) {
    New-Item -ItemType Directory -Force -Path $Work | Out-Null
    $to = Join-Path $Work $File.Name
    if ((Test-Path -LiteralPath $to) -and (Get-Sha $to) -eq $File.Sha) { return $to }
    Write-Host "[models] Downloading $($File.Name)..." -ForegroundColor Cyan
    try { Invoke-WebRequest -UseBasicParsing -Uri $File.Url -OutFile $to }
    catch { throw "$($File.Name) could not be downloaded from $($File.Url): $($_.Exception.Message)" }
    $got = Get-Sha $to
    if ($got -ne $File.Sha) { throw "$($File.Name) is not the expected file (SHA-256 $got). It was not put in place." }
    $to
}

function Set-Model([string]$From, [string]$Name) {
    $to = Join-Path $ModelsDir $Name
    if (Test-Path -LiteralPath $to) {
        if ((Get-Sha $to) -eq (Get-Sha $From)) { Write-Host "[models] $Name is there already." ; return }
        if (-not $Replace) { Write-Host "[models] Kept your $Name, which is another file. Use -Replace to change it." -ForegroundColor Yellow; return }
        $old = "$to.old-$(Get-Date -Format yyyyMMdd-HHmmss)"
        Move-Item -LiteralPath $to -Destination $old
        Write-Host "[models] The old $Name is now $(Split-Path -Leaf $old)"
    }
    Copy-Item -LiteralPath $From -Destination $to
    Write-Host "[models] $Name is in place." -ForegroundColor Green
}

Set-Model (Get-Checked $Det) $Det.Name
Set-Model (Get-Checked $Rec) $Rec.Name
Set-Model (Join-Path $PSScriptRoot "eye\tools\rec_train\charset.txt") "ppocr_keys.txt"

if ($Detector -eq "own") {
    if ($OwnDetectorFile) {
        if ((Get-Sha $OwnDetectorFile) -ne $Own.Sha) { throw "$OwnDetectorFile is not the expected file." }
        Set-Model $OwnDetectorFile "ui_yolov8n.onnx"
    } else {
        Set-Model (Get-Checked $Own) "ui_yolov8n.onnx"
    }
    Write-Host "[models] Using our own detector. OmniParser finds and names more: .\setup-models.ps1 -Detector omniparser -Replace"
} else {
    if (-not $AcceptAgpl) {
        Write-Host ""
        Write-Host "OmniParser's detector is under the AGPL-3.0, not this project's MIT license:" -ForegroundColor Yellow
        Write-Host "  https://huggingface.co/microsoft/OmniParser-v2.0/blob/main/icon_detect/LICENSE"
        Write-Host "The tool that converts it (Ultralytics) is AGPL-3.0 too. Do not pass the result on with this project."
        if ((Read-Host "Type yes if you accept that license for your copy") -ne "yes") { Write-Host "Nothing more was downloaded."; return }
    }
    $pt = Get-Checked $Omni
    $venv = Join-Path $Work "convert-env"
    $py = Join-Path $venv "Scripts\python.exe"
    if (-not (Test-Path -LiteralPath $py)) {
        Write-Host "[models] Setting up the conversion tools in $venv (about 1 GB, a few minutes)..." -ForegroundColor Cyan
        python -m venv $venv
        if ($LASTEXITCODE) { throw "Python could not make $venv" }
    }
    & $py -m pip install --quiet --disable-pip-version-check ultralytics onnx onnxslim onnxconverter-common
    if ($LASTEXITCODE) { throw "The conversion tools could not be installed." }
    & $py -c "import sys; from ultralytics import YOLO; YOLO(sys.argv[1]).export(format='onnx', imgsz=640)" $pt
    if ($LASTEXITCODE) { throw "The export to ONNX failed." }
    $original = [IO.Path]::ChangeExtension($pt, ".onnx")
    $converted = Join-Path $Work "omniparser_fp16.onnx"
    & $py (Join-Path $PSScriptRoot "eye\tools\convert_detector.py") $original $converted
    if ($LASTEXITCODE) { throw "The conversion for DirectML failed." }
    Set-Model $converted "ui_yolov8n.onnx"
}
Write-Host "[models] Done: $ModelsDir" -ForegroundColor Green
