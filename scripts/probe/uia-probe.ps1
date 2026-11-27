# UIA coverage probe. Pure ASCII only (PowerShell 5.1 reads BOM-less UTF-8 as the legacy code page).
# Run on the interactive desktop:  vmrun runProgramInGuest -interactive  (via a .cmd wrapper)
# Writes C:\xware-probe\uia.txt . Reads only: no input is sent, no window is moved.
param([string]$Out = 'C:\xware-probe\uia.txt', [int]$MaxNodes = 4000, [int]$Passes = 2, [int]$PauseMs = 3000)
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
Add-Type -AssemblyName System.Windows.Forms
Add-Type @"
using System; using System.Runtime.InteropServices;
public static class XwProbe {
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] public static extern uint GetDpiForSystem();
  [DllImport("user32.dll")] public static extern int GetSystemMetrics(int i);
}
"@
[void][XwProbe]::SetProcessDPIAware()
$lines = New-Object System.Collections.Generic.List[string]
function W([string]$s) { $lines.Add($s) }
W ("time=" + (Get-Date).ToString('o'))
W ("session=" + [Diagnostics.Process]::GetCurrentProcess().SessionId + " interactive=" + [Environment]::UserInteractive)
W ("systemDpi=" + [XwProbe]::GetDpiForSystem() + " primary=" + [XwProbe]::GetSystemMetrics(0) + "x" + [XwProbe]::GetSystemMetrics(1) + " virtual=" + [XwProbe]::GetSystemMetrics(78) + "x" + [XwProbe]::GetSystemMetrics(79) + " monitors=" + [XwProbe]::GetSystemMetrics(80))
$AE = [System.Windows.Automation.AutomationElement]
$walker = [System.Windows.Automation.TreeWalker]::ControlViewWalker
$interactiveTypes = @('Button','Edit','MenuItem','ListItem','TabItem','CheckBox','RadioButton','ComboBox','Hyperlink','TreeItem','Slider','SplitButton','DataItem','Document')
for ($pass = 1; $pass -le $Passes; $pass++) {
  W ("--- pass " + $pass)
  $root = $AE::RootElement
  $win = $walker.GetFirstChild($root)
  $count = 0
  while ($win -ne $null) {
    $count++
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $nodes = 0; $inter = 0; $interNamed = 0; $interOnscreen = 0; $samples = New-Object System.Collections.Generic.List[string]
    $pname = '?'
    try { $pname = (Get-Process -Id $win.Current.ProcessId -ErrorAction Stop).ProcessName } catch {}
    $stack = New-Object System.Collections.Generic.Stack[object]
    $stack.Push($win)
    $err = ''
    try {
      while ($stack.Count -gt 0 -and $nodes -lt $MaxNodes) {
        $el = $stack.Pop(); $nodes++
        $c = $el.Current
        $type = $c.ControlType.ProgrammaticName -replace '^ControlType\.', ''
        if ($interactiveTypes -contains $type) {
          $inter++
          $r = $c.BoundingRectangle
          $hasRect = (-not $r.IsEmpty) -and $r.Width -gt 0 -and $r.Height -gt 0
          if ($c.Name) { $interNamed++ }
          if ($c.Name -and $hasRect -and (-not $c.IsOffscreen)) {
            $interOnscreen++
            if ($samples.Count -lt 6) { $samples.Add($type + ":" + ($c.Name -replace '[^\x20-\x7E]', '?').Substring(0, [Math]::Min(30, $c.Name.Length)) + "@" + [int]$r.X + "," + [int]$r.Y + "," + [int]$r.Width + "," + [int]$r.Height) }
          }
        }
        $ch = $walker.GetFirstChild($el)
        while ($ch -ne $null) { $stack.Push($ch); $ch = $walker.GetNextSibling($ch) }
      }
    } catch { $err = $_.Exception.GetType().Name }
    $sw.Stop()
    $wc = $win.Current
    $wr = $wc.BoundingRectangle
    W ("win proc=" + $pname + " class=" + $wc.ClassName + " fw=" + $wc.FrameworkId + " title=" + (($wc.Name -replace '[^\x20-\x7E]', '?')) + " rect=" + [int]$wr.X + "," + [int]$wr.Y + "," + [int]$wr.Width + "," + [int]$wr.Height + " nodes=" + $nodes + " capped=" + ($nodes -ge $MaxNodes) + " interactive=" + $inter + " named=" + $interNamed + " namedOnscreen=" + $interOnscreen + " ms=" + $sw.ElapsedMilliseconds + " err=" + $err)
    foreach ($s in $samples) { W ("  " + $s) }
    $win = $walker.GetNextSibling($win)
  }
  W ("topLevelWindows=" + $count)
  if ($pass -lt $Passes) { Start-Sleep -Milliseconds $PauseMs }
}
W "done"
[IO.File]::WriteAllLines($Out, $lines, [Text.Encoding]::ASCII)
