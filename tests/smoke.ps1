# Runs the real launcher on a Windows desktop and uses it as a person would:
# types, reads the results the way a screen reader does, hides and summons it.
# The other tests replace either the page's backend or the page itself.
#
#   pwsh tests/smoke.ps1 src-tauri/target/release/fromzero-launcher.exe
#
# It presses real keys: run it on a machine nobody is typing on.
param([Parameter(Mandatory)][string]$Exe, [switch]$TrayBoot)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
Add-Type -Namespace Native -Name User32 -MemberDefinition @'
[DllImport("user32.dll")] public static extern void keybd_event(byte key, byte scan, uint flags, UIntPtr extra);
[DllImport("user32.dll")] public static extern uint MapVirtualKeyW(uint code, uint type);
[DllImport("user32.dll")] public static extern short VkKeyScanW(char c);
[DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr window);
[DllImport("user32.dll", CharSet = CharSet.Unicode)]
public static extern IntPtr FindWindowEx(IntPtr parent, IntPtr after, string className, string title);
[DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint processId);
public static IntPtr LauncherWindow(uint processId) {
  IntPtr hwnd = IntPtr.Zero;
  while ((hwnd = FindWindowEx(IntPtr.Zero, hwnd, null, "FromZero Launcher")) != IntPtr.Zero) {
    uint owner;
    GetWindowThreadProcessId(hwnd, out owner);
    if (owner == processId) return hwnd;
  }
  return IntPtr.Zero;
}
'@

$Shift, $Ctrl, $Alt, $Escape, $Space = 0x10, 0x11, 0x12, 0x1B, 0x20

function Send-Key([int]$key, [bool]$up) {
  $scan = [Native.User32]::MapVirtualKeyW($key, 0)
  [Native.User32]::keybd_event($key, $scan, $(if ($up) { 2 } else { 0 }), [UIntPtr]::Zero)
  Start-Sleep -Milliseconds 15
}

function Press([int]$key, [int[]]$with = @()) {
  foreach ($k in $with) { Send-Key $k $false }
  Send-Key $key $false
  Send-Key $key $true
  foreach ($k in $with) { Send-Key $k $true }
}

function Enter-Text([string]$text) {
  foreach ($c in $text.ToCharArray()) {
    $key = [Native.User32]::VkKeyScanW($c)
    Press ($key -band 0xFF) $(if ($key -band 0x100) { $Shift } else { @() })
  }
}

function Wait-Until([string]$what, [scriptblock]$check, [int]$seconds = 20) {
  $clock = [Diagnostics.Stopwatch]::StartNew()
  while ($true) {
    $ready = & $check
    # A dead window is also invisible. Check the process even when the
    # assertion succeeded, including when the launcher returned zero.
    if ($launcher.HasExited) {
      throw "Launcher exited with code $($launcher.ExitCode) while waiting for: $what"
    }
    if ($ready) { break }
    if ($clock.Elapsed.TotalSeconds -gt $seconds) { throw "Not within $seconds s: $what" }
    Start-Sleep -Milliseconds 100
  }
  Write-Host ('ok {0} ({1:n1} s)' -f $what, $clock.Elapsed.TotalSeconds)
}

$Element = [Windows.Automation.AutomationElement]

# The names of everything in the launcher's window.
function Get-Shown {
  if (-not $handle -or -not (Test-Visible)) { return @() }
  try {
    $window = $Element::FromHandle($handle)
    $window.FindAll('Descendants', [Windows.Automation.Condition]::TrueCondition).Current.Name
  } catch { @() } # The page changed meanwhile.
}

function Test-Shown([string]$pattern) { @(Get-Shown) -match $pattern }
function Test-Visible { [Native.User32]::IsWindowVisible($handle) }

$file = Join-Path ([Environment]::GetFolderPath('MyDocuments')) 'fromzero smoke test.txt'
Set-Content $file 'Hello from the smoke test'
$log = New-TemporaryFile
$launch = @{ FilePath = $Exe; PassThru = $true; RedirectStandardError = $log }
if ($TrayBoot) { $launch.ArgumentList = '--autostart' }
$launcher = Start-Process @launch
try {
  # MainWindowHandle can pick a visible helper while the real window is hidden.
  Wait-Until 'the launcher window exists' {
    [Native.User32]::LauncherWindow($launcher.Id) -ne [IntPtr]::Zero
  } 60
  $handle = [Native.User32]::LauncherWindow($launcher.Id)
  if ($TrayBoot) {
    # Setup registers the global shortcut and leaves the main window hidden.
    Wait-Until 'tray setup is complete' { (Get-Content $log -Raw) -match 'Setup complete' } 60
    if (Test-Visible) { throw 'Tray boot showed a window' }
    Press $Space $Ctrl, $Alt
  }
  Wait-Until 'the search box is there' { Test-Shown '^搜索应用和文件$' } 60
  if ($TrayBoot) {
    Wait-Until 'the first summon focused the search box' {
      $focused = $Element::FocusedElement
      $focused -and $focused.Current.Name -eq '搜索应用和文件'
    }
  }
  Wait-Until 'the apps are read' { Test-Shown '共 [1-9]\d* 个应用' } 60

  Enter-Text 'notepad'
  Wait-Until 'typing finds an app' { Test-Shown '^Notepad .*应用' }
  Press $Escape
  Wait-Until 'Esc hides it' { -not (Test-Visible) }

  Press $Space $Ctrl, $Alt
  Wait-Until 'the hotkey shows it' { Test-Visible }
  Start-Sleep -Milliseconds 300
  Enter-Text 'f fromzero smoke'
  Wait-Until 'a file is found' { Test-Shown '^fromzero smoke test\.txt .*TXT' }
  Wait-Until 'and previewed' { Test-Shown '^Hello from the smoke test' }
  Press $Space $Ctrl, $Alt
  Wait-Until 'the hotkey hides it' { -not (Test-Visible) }
  if ($launcher.HasExited) { throw 'The launcher ended' }
} catch {
  Write-Host 'Shown at that moment:'
  Get-Shown | Where-Object { $_ } | Select-Object -Unique | ForEach-Object { Write-Host "  $_" }
  throw
} finally {
  Write-Host 'Its log:'
  Get-Content $log | ForEach-Object { Write-Host "  $_" }
  Stop-Process $launcher -Force -ErrorAction SilentlyContinue
  Remove-Item $file
}
