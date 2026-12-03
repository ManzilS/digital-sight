<#
Reads Notepad's real state through Windows UI Automation, for the agent benchmark's checks:
its tabs, the selected tab's text, and the items of any open menu. Prints one JSON object.
    pwsh -NoProfile -File uia.ps1 -Hwnd <notepad window handle> [-Select <tab index>]
With -Select, that tab is selected first (used by the benchmark's cleanup).
#>
param([Parameter(Mandatory)][long]$Hwnd, [int]$Select = -1)
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$AE = [System.Windows.Automation.AutomationElement]
$CT = [System.Windows.Automation.ControlType]
$Scope = [System.Windows.Automation.TreeScope]

function ByType($type) { New-Object System.Windows.Automation.PropertyCondition($AE::ControlTypeProperty, $type) }

$root = $AE::FromHandle([IntPtr]$Hwnd)
if ($Select -ge 0) {
    $all = @($root.FindAll($Scope::Descendants, (ByType $CT::TabItem)))
    if ($Select -lt $all.Count) {
        $all[$Select].GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern).Select()
        Start-Sleep -Milliseconds 300
        # Selecting a tab leaves the keyboard on the tab strip; put it in the tab's text.
        $shown = @($root.FindAll($Scope::Descendants, (ByType $CT::Document)) |
                Where-Object { -not $_.Current.IsOffscreen -and $_.Current.BoundingRectangle.Width -gt 0 }) | Select-Object -First 1
        if ($shown) { $shown.SetFocus(); Start-Sleep -Milliseconds 150 }
    }
}
$tabs = @($root.FindAll($Scope::Descendants, (ByType $CT::TabItem)) | ForEach-Object {
        $sel = $false
        try { $sel = $_.GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern).Current.IsSelected } catch {}
        [pscustomobject]@{ name = $_.Current.Name; selected = $sel }
    })
# Every tab keeps its own text box; the selected tab's is the one on screen.
$text = $null
$doc = @($root.FindAll($Scope::Descendants, (ByType $CT::Document)) |
        Where-Object { -not $_.Current.IsOffscreen -and $_.Current.BoundingRectangle.Width -gt 0 }) | Select-Object -First 1
if ($doc) { $text = $doc.GetCurrentPattern([System.Windows.Automation.TextPattern]::Pattern).DocumentRange.GetText(-1) }

# Menus open as their own popup windows, owned by Notepad's process.
$procId = $root.Current.ProcessId
$popups = $AE::RootElement.FindAll($Scope::Children, (New-Object System.Windows.Automation.PropertyCondition($AE::ProcessIdProperty, $procId)))
$items = [System.Collections.Generic.List[string]]::new()
foreach ($w in @($popups) + @($root)) {
    foreach ($m in $w.FindAll($Scope::Descendants, (ByType $CT::MenuItem))) {
        if (-not $m.Current.IsOffscreen -and $m.Current.Name) { $items.Add($m.Current.Name) }
    }
}
[pscustomobject]@{ tabs = $tabs; text = $text; menu_items = @($items | Select-Object -Unique) } | ConvertTo-Json -Depth 4 -Compress
