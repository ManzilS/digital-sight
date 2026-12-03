<#
Live battery for the hand on Windows: the real eye watching the real screen, a dry-run hand
and a real-input hand, exercised against a Notepad window.

Real input only ever goes to Notepad: before each real step the script checks that Notepad is
the window in front, and skips every remaining real step if it isn't. Keys that could send or
submit are only tried through the gate (they come back NeedsUser and are never pressed).

Usage, after building both (`cargo build --release -p sight-server` in eye/, `cargo build --release` in hand/):
    pwsh -File hand/tools/hand_live_battery.ps1
    pwsh -File hand/tools/hand_live_battery.ps1 -DryRunOnly     # no real input at all

Leaves one Notepad tab with the battery's text in it (unsaved), so nothing of yours is closed.
#>
param(
    [string]$Hand = (Split-Path -Parent $PSScriptRoot),
    [string]$Eye = (Join-Path (Split-Path -Parent (Split-Path -Parent $PSScriptRoot)) 'eye'),
    [switch]$DryRunOnly,
    [switch]$KeepRunning
)

$ErrorActionPreference = 'Stop'
$bins = @{
    'sight-server.exe' = @{ dir = $Eye; exe = (Join-Path $Eye 'target\release\sight-server.exe'); build = 'cargo build --release -p sight-server (in eye/)' }
    'sight-hand.exe'   = @{ dir = $Hand; exe = (Join-Path $Hand 'target\release\sight-hand.exe'); build = 'cargo build --release (in hand/)' }
}
foreach ($b in $bins.GetEnumerator()) {
    if (-not (Test-Path $b.Value.exe)) { throw "missing $($b.Key); run: $($b.Value.build)" }
}
foreach ($port in 48721, 48722, 48723) {
    if (Get-NetTCPConnection -LocalPort $port -State Listen -ErrorAction SilentlyContinue) { throw "port $port is in use; stop the running eye/hand first" }
}

$eyeTok = [guid]::NewGuid().ToString('N'); $handTok = [guid]::NewGuid().ToString('N')
$eyeH = @{ Authorization = "Bearer $eyeTok" }; $handH = @{ Authorization = "Bearer $handTok" }
$results = [System.Collections.Generic.List[object]]::new()
$log = Join-Path $env:TEMP 'hand_battery'
New-Item -ItemType Directory -Force $log | Out-Null

Add-Type @"
using System; using System.Runtime.InteropServices;
public class HB { [StructLayout(LayoutKind.Sequential)] public struct R { public int L,T,Ri,B; }
[DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out R r);
[DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
[DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
[DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr a, int x,int y,int cx,int cy,uint f); }
"@

function Start-Bg($name, $envs, $bin) {
    $sets = ($envs.GetEnumerator() | ForEach-Object { "set $($_.Key)=$($_.Value)&&" }) -join ' '
    $b = $bins[$bin]
    Start-Process cmd -ArgumentList '/c', "cd /d `"$($b.dir)`" && $sets `"$($b.exe)`" > `"$log\$name.log`" 2>&1 < NUL" -WindowStyle Hidden
}

function Record($id, $name, $ok, $detail) {
    $results.Add([pscustomobject]@{ Id = $id; Result = $(if ($null -eq $ok) { 'INFO' } elseif ($ok) { 'PASS' } else { 'FAIL' }); Test = $name; Detail = $detail })
}

function Act($port, $req) {
    Invoke-RestMethod "http://127.0.0.1:$port/act" -Method Post -Headers $handH -ContentType 'application/json' -Body ($req | ConvertTo-Json -Depth 6) -TimeoutSec 90
}

function Show($r) {
    $s = "$($r.status)"
    if ($r.uncertain) { $s += ' uncertain' }
    if ($r.target_only) { $s += ' target_only' }
    "$s ($($r.elapsed_ms) ms) $($r.detail)"
}

function Status-Of($script) {
    try { & $script | Out-Null; 200 } catch { [int]$_.Exception.Response.StatusCode }
}

try {
    # ---- start the eye and two hands ----
    Start-Bg 'eye' @{ SIGHT_TOKEN = $eyeTok } 'sight-server.exe'
    $up = $false
    for ($i = 0; $i -lt 60; $i++) { try { Invoke-RestMethod http://127.0.0.1:48721/health -TimeoutSec 2 | Out-Null; $up = $true; break } catch { Start-Sleep 1 } }
    if (-not $up) { throw "the eye didn't start; see $log\eye.log" }
    $health = Invoke-RestMethod http://127.0.0.1:48721/health
    $sid = (Invoke-RestMethod http://127.0.0.1:48721/sessions -Method Post -Headers $eyeH -ContentType 'application/json' -Body '{"mode":"screen"}').id
    Start-Bg 'hand_dry' @{ SIGHT_TOKEN = $eyeTok; HAND_TOKEN = $handTok; HAND_PORT = 48722; HAND_BACKEND = 'dry_run'; HAND_EYE_SESSION = $sid } 'sight-hand.exe'
    if (-not $DryRunOnly) { Start-Bg 'hand_real' @{ SIGHT_TOKEN = $eyeTok; HAND_TOKEN = $handTok; HAND_PORT = 48723; HAND_BACKEND = 'win32'; HAND_EYE_SESSION = $sid } 'sight-hand.exe' }
    Start-Sleep 3
    Record 'S1' 'eye backend' $null "$($health.tier1.backend_name)"

    # ---- a Notepad window on the main screen ----
    Start-Process notepad
    $np = $null
    for ($i = 0; $i -lt 20 -and -not $np; $i++) {
        Start-Sleep -Milliseconds 300
        $np = Get-Process notepad -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowHandle -ne 0 } | Select-Object -First 1
    }
    if (-not $np) { throw 'Notepad did not open' }
    $hwnd = $np.MainWindowHandle
    [HB]::SetWindowPos($hwnd, [IntPtr]::Zero, 200, 150, 1100, 650, 0x0040) | Out-Null
    [HB]::SetForegroundWindow($hwnd) | Out-Null
    Start-Sleep 1
    $rect = New-Object HB+R; [HB]::GetWindowRect($hwnd, [ref]$rect) | Out-Null

    function NotepadInFront { [HB]::GetForegroundWindow() -eq $hwnd }
    # What's actually in Notepad's text box, through UI Automation (not the screen).
    Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
    function NotepadText {
        $root = [System.Windows.Automation.AutomationElement]::FromHandle($hwnd)
        $cond = New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::ControlTypeProperty, [System.Windows.Automation.ControlType]::Document)
        # Every tab keeps its own text box; the selected tab's is the one on screen.
        $doc = @($root.FindAll([System.Windows.Automation.TreeScope]::Descendants, $cond) |
                Where-Object { -not $_.Current.IsOffscreen -and $_.Current.BoundingRectangle.Width -gt 0 }) | Select-Object -First 1
        if (-not $doc) { return $null }
        $doc.GetCurrentPattern([System.Windows.Automation.TextPattern]::Pattern).DocumentRange.GetText(-1)
    }
    function Observe { Invoke-RestMethod "http://127.0.0.1:48721/sessions/$sid/observe" -Headers $eyeH -TimeoutSec 90 }
    # An element whose label matches, inside the Notepad window.
    function InNotepad($scr, $pattern) {
        $scr.elements | Where-Object {
            $_.label -and $_.label -match $pattern -and
            ($_.bounds.x + $_.bounds.width / 2) -ge $rect.L -and ($_.bounds.x + $_.bounds.width / 2) -le $rect.Ri -and
            ($_.bounds.y + $_.bounds.height / 2) -ge $rect.T -and ($_.bounds.y + $_.bounds.height / 2) -le $rect.B
        } | Sort-Object { $_.bounds.y } | Select-Object -First 1
    }
    # The same, but only in the text area (the typed text is also the tab's title, higher up).
    function InNotepadBody($scr, $pattern) {
        InNotepad $scr $pattern | Out-Null
        $scr.elements | Where-Object {
            $_.label -and $_.label -match $pattern -and
            ($_.bounds.x + $_.bounds.width / 2) -ge $rect.L -and ($_.bounds.x + $_.bounds.width / 2) -le $rect.Ri -and
            ($_.bounds.y + $_.bounds.height / 2) -ge ($rect.T + 90) -and ($_.bounds.y + $_.bounds.height / 2) -le ($rect.B - 40)
        } | Sort-Object { $_.bounds.y } | Select-Object -First 1
    }
    function Target($scr, $e) { @{ id = $e.id; label = $e.label; rev = @{ epoch = $scr.revision.epoch; sequence = $scr.revision.sequence }; region = $e.region; bounds = $e.bounds } }

    # ---- API guards ----
    Record 'A1' 'act without a token is 401' ((Status-Of { Invoke-RestMethod http://127.0.0.1:48722/act -Method Post -ContentType 'application/json' -Body '{"do":"key","keys":"esc"}' }) -eq 401) ''
    Record 'A2' 'act with a wrong token is 401' ((Status-Of { Invoke-RestMethod http://127.0.0.1:48722/act -Method Post -Headers @{ Authorization = 'Bearer nope' } -ContentType 'application/json' -Body '{"do":"key","keys":"esc"}' }) -eq 401) ''
    Record 'A3' 'a web page Origin is 403' ((Status-Of { Invoke-RestMethod http://127.0.0.1:48722/act -Method Post -Headers ($handH + @{ Origin = 'https://evil.example' }) -ContentType 'application/json' -Body '{"do":"key","keys":"esc"}' }) -eq 403) ''
    Record 'A4' 'malformed step is a client error' (((Status-Of { Invoke-RestMethod http://127.0.0.1:48722/act -Method Post -Headers $handH -ContentType 'application/json' -Body '{"do":"teleport"}' }) -ge 400)) ''

    # ---- dry run on the live screen ----
    $scr = Observe
    $file = InNotepad $scr '^File$'
    Record 'D0' 'eye sees the Notepad File menu' ($null -ne $file) "$(@($scr.elements).Count) elements; regions: $(($scr.regions | ForEach-Object { $_.label }) -join ', ')"
    if ($file) {
        $r = Act 48722 @{ do = 'click'; target = (Target $scr $file); timeout_ms = 2500 }
        Record 'D1' 'dry click on File changes nothing' ($r.status -eq 'NoEffect') (Show $r)
        $r = Act 48722 @{ do = 'click'; target = @{ label = 'File'; bounds = $file.bounds }; timeout_ms = 2500 }
        Record 'D2' 'dry click on File by label and position' ($r.status -eq 'NoEffect') (Show $r)
        $r = Act 48722 @{ do = 'click'; target = @{ label = 'File' }; timeout_ms = 2500 }
        Record 'D2b' 'dry click on File by label alone (Ambiguous if "File" is elsewhere too)' $null (Show $r)
    }
    $r = Act 48722 @{ do = 'click'; target = @{ label = 'zzqx no such control' }; timeout_ms = 1000 }
    Record 'D3' 'label not on screen is TargetLost' ($r.status -eq 'TargetLost') (Show $r)
    $r = Act 48722 @{ do = 'key'; keys = 'ctrl+enter' }
    Record 'D4' 'ctrl+enter needs a person' ($r.status -eq 'NeedsUser') (Show $r)
    $r = Act 48722 @{ do = 'type'; text = "line one`nline two" }
    Record 'D5' 'text with Enter needs a person' ($r.status -eq 'NeedsUser') (Show $r)
    $r = Act 48722 @{ do = 'click'; target = @{ id = 'no-such-id'; rev = @{ epoch = 999; sequence = 999 } } }
    Record 'D6' 'unknown id with no label is Stale' ($r.status -eq 'Stale') (Show $r)

    # ---- real input, Notepad only ----
    if ($DryRunOnly) { Record 'R*' 'real input' $null 'skipped (-DryRunOnly)' }
    else {
        $stamp = "sight hand battery $(Get-Date -Format 'HHmmss')"
        $steps = @(
            @{ id = 'R1'; name = 'ctrl+t opens a new tab'; run = { Act 48723 @{ do = 'key'; keys = 'ctrl+t'; expect = 'change'; timeout_ms = 4000 } }; ok = { param($r) $r.status -eq 'Done' } },
            @{ id = 'R2'; name = 'typed text is read back'; run = { Act 48723 @{ do = 'type'; text = $stamp; expect = @{ label_appears = 'sight hand battery' }; timeout_ms = 6000 } }; ok = { param($r) $r.status -eq 'Done' } },
            @{ id = 'R3'; name = 'click File opens the menu'; run = { $e = Observe; $f = InNotepad $e '^File$'; Act 48723 @{ do = 'click'; target = (Target $e $f); expect = @{ label_appears = 'Save as' }; timeout_ms = 5000 } }; ok = { param($r) $r.status -eq 'Done' } },
            @{ id = 'R4'; name = 'Esc closes the menu'; run = { Act 48723 @{ do = 'key'; keys = 'esc'; expect = 'change'; timeout_ms = 4000 } }; ok = { param($r) $r.status -eq 'Done' } },
            @{ id = 'R5'; name = 'right-click on the text opens the context menu'; run = { $e = Observe; $t = InNotepadBody $e 'sight hand battery'; Act 48723 @{ do = 'right_click'; target = (Target $e $t); expect = @{ label_appears = 'Paste' }; timeout_ms = 5000 } }; ok = { param($r) $r.status -eq 'Done' } },
            @{ id = 'R6'; name = 'Esc closes the context menu'; run = { Act 48723 @{ do = 'key'; keys = 'esc'; expect = 'change'; timeout_ms = 4000 } }; ok = { param($r) $r.status -eq 'Done' } },
            @{ id = 'R7'; name = 'click on the current tab (look only)'; run = { $e = Observe; $t = InNotepad $e '^sight'; if (-not $t) { $t = InNotepad $e 'Untitled' }; Act 48723 @{ do = 'click'; target = (Target $e $t); timeout_ms = 3000 } }; ok = { param($r) $null } },
            @{ id = 'R8'; name = 'scroll in the text'; run = { $e = Observe; $t = InNotepadBody $e 'sight hand battery'; Act 48723 @{ do = 'scroll'; scroll = -3; target = (Target $e $t) } }; ok = { param($r) $r.status -eq 'Done' } },
            @{ id = 'R9'; name = 'typing is exact (accents, emoji, CJK, symbols, tabs)'; run = {
                    $script:samples = @('Ça va? très bien', 'emoji 👍 ok', '日本語のテキスト', 'symbols !@#$%^&*()_+-=[]{};:,./<>?|~', "tab`there  two  spaces", 'The quick brown fox jumps over the lazy dog 0123456789')
                    Act 48723 @{ do = 'key'; keys = 'ctrl+t'; expect = 'none' } | Out-Null; Start-Sleep -Milliseconds 600
                    $last = $null
                    for ($k = 0; $k -lt $samples.Count; $k++) {
                        if ($k -gt 0) { Act 48723 @{ do = 'key'; keys = 'enter' } | Out-Null }
                        $last = Act 48723 @{ do = 'type'; text = $samples[$k] }
                    }
                    Start-Sleep -Milliseconds 400
                    $got = @((NotepadText) -split "`r`n|`r|`n" | Where-Object { $_ -ne '' })
                    $bad = @(for ($k = 0; $k -lt $samples.Count; $k++) { if ($got[$k] -cne $samples[$k]) { "line $($k + 1): sent '$($samples[$k])' got '$($got[$k])'" } })
                    [pscustomobject]@{ status = $(if ($bad.Count -eq 0) { 'Done' } else { 'Mismatch' }); elapsed_ms = $last.elapsed_ms; detail = $(if ($bad) { $bad -join '; ' } else { "$($samples.Count) lines typed exactly" }) }
                }; ok = { param($r) $r.status -eq 'Done' } },
            @{ id = 'R9b'; name = 'typing with Enter is held, not typed'; run = { Act 48723 @{ do = 'type'; text = "should not appear`n" } }; ok = { param($r) $r.status -eq 'NeedsUser' } }
        )
        $stopped = $false
        foreach ($s in $steps) {
            if ($stopped) { Record $s.id $s.name $null 'skipped: Notepad lost focus earlier'; continue }
            if (-not (NotepadInFront)) {
                [HB]::SetForegroundWindow($hwnd) | Out-Null; Start-Sleep -Milliseconds 400
                if (-not (NotepadInFront)) { $stopped = $true; Record $s.id $s.name $false 'Notepad is not in front; stopped all real input'; continue }
            }
            try { $r = & $s.run; Record $s.id $s.name (& $s.ok $r) (Show $r) }
            catch { Record $s.id $s.name $false "error: $($_.Exception.Message)" }
            Start-Sleep -Milliseconds 300
        }
        $e = Observe
        Record 'R10' 'the held text never reached Notepad' ($null -eq (InNotepad $e 'should not appear')) ''
    }
}
finally {
    if (-not $KeepRunning) { Stop-Process -Name sight-hand, sight-server -ErrorAction SilentlyContinue }
    $results | Format-Table -AutoSize -Wrap | Out-String -Width 220 | Write-Output
    $fail = @($results | Where-Object Result -eq 'FAIL').Count
    $pass = @($results | Where-Object Result -eq 'PASS').Count
    Write-Output "PASS $pass  FAIL $fail  (logs: $log)"
}
