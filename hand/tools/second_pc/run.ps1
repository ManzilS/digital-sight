# Runs desktop tests on the second PC and sends the log and the results to the main one.
#   .\run.ps1 mistralai/mistral-5-flash --set acts3 --trials 1
$dir = "$env:USERPROFILE\sight"
$base = (Get-Content "$dir\address.txt").Trim()
$env:SIGHT_MODELS_DIR = "$dir\eye\models"
$env:NANOGPT_BASE_URL = "$base/llm"
$env:NANOGPT_API_KEY = "kept-on-the-main-pc"
$env:PYTHONIOENCODING = "utf-8"
$py = "$env:LOCALAPPDATA\Programs\Python\Python314\python.exe"
$model, $rest = $args
$name = "$(Get-Date -Format yyyy-MM-dd_HHmmss)_$(($model -split '/')[-1])"
$log = "$dir\$name.log"
Set-Location $dir
Start-Process ($py -replace "python.exe", "pythonw.exe") "hand\tools\assistant_bench\pause_key.py"
$start = Get-Date
& $py -u hand\tools\assistant_bench\real_sites.py --models "nanogpt:$model" @rest 2>&1 | Tee-Object -FilePath $log
$out = Get-ChildItem hand\benchmarks\real_sites -Directory -ErrorAction SilentlyContinue |
    Where-Object CreationTime -ge $start | Sort-Object CreationTime | Select-Object -Last 1
Invoke-WebRequest "$base/in/$name.log" -Method Post -InFile $log -UseBasicParsing | Out-Null
if ($out) {
    $zip = "$dir\$name.zip"
    Compress-Archive $out.FullName $zip
    Invoke-WebRequest "$base/in/$name.zip" -Method Post -InFile $zip -UseBasicParsing | Out-Null
}
Write-Host "RUN-FINISHED $name"
