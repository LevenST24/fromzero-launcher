# Upgrades the published v0.4.0 (old/) to the new version (new/), one way per run, and
# says after each step what is on the computer. Lines with OK or WRONG are checks.
param([Parameter(Mandatory)][ValidateSet('nsis', 'wizard', 'msi', 'portable', 'mixed')][string]$Way)
. "$PSScriptRoot/probe-lib.ps1"
Add-Type -AssemblyName Microsoft.VisualBasic

$Name = 'fromzero-launcher'
$Data = "$env:APPDATA\com.levenst.fromzero-launcher"
$Cache = "$env:LOCALAPPDATA\com.levenst.fromzero-launcher"
$Run = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$Approved = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run'
$OldSetup, $NewSetup = 'old', 'new' | % { (Get-Item "$_\*-setup.exe").FullName }
$OldMsi, $NewMsi = 'old', 'new' | % { (Get-Item "$_\*.msi").FullName }
$OldExe, $NewExe = 'old', 'new' | % { (Get-Item "$_\*portable.exe").FullName }

function Step($t) { "`n### $t" }
function Check($what, $ok) { "  $(if ($ok) { 'OK   ' } else { 'WRONG' }) $what" }
function Ver($file) { if (Test-Path $file) { (Get-Item $file).VersionInfo.FileVersion } else { 'no file' } }
function Running { @(Get-Process "$Name*" -ea 0) }
function Quit-All { Running | Stop-Process -Force; Start-Sleep 2 }
function Entries {
  foreach ($root in 'HKCU:\Software', 'HKLM:\Software', 'HKLM:\Software\WOW6432Node') {
    Get-ItemProperty "$root\Microsoft\Windows\CurrentVersion\Uninstall\*" -ea 0 | ? { $_.DisplayName -eq $Name }
  }
}
function Links {
  $shell = New-Object -ComObject WScript.Shell
  $dirs = "$env:APPDATA\Microsoft\Windows\Start Menu", "$env:ProgramData\Microsoft\Windows\Start Menu", [Environment]::GetFolderPath('Desktop'), "$env:PUBLIC\Desktop"
  Get-ChildItem $dirs -Recurse -Filter "*$Name*.lnk" -ea 0 | % { [pscustomobject]@{ File = $_.FullName; Target = $shell.CreateShortcut($_.FullName).TargetPath } }
}
function RunEntry { (Get-ItemProperty $Run -ea 0).$Name }
function Settings { [IO.File]::ReadAllText("$Data\settings.json") | ConvertFrom-Json }

# What is on the computer now.
function State {
  foreach ($p2 in Running) { "  running: $($p2.Path) $(Ver $p2.Path)" }
  foreach ($entry in Entries) { "  listed under Apps: $($entry.DisplayVersion) in $($entry.InstallLocation) [$($entry.PSPath -replace '.*Registry::', '')]" }
  foreach ($d in "$env:LOCALAPPDATA\$Name", "$env:ProgramFiles\$Name") { if (Test-Path $d) { "  ${d}: $((Get-ChildItem $d).Name -join ', '), program $(Ver "$d\$Name.exe")" } }
  foreach ($l in Links) { "  shortcut: $($l.File) -> $($l.Target) $(if ($l.Target -and !(Test-Path $l.Target)) { 'DEAD' })" }
  $bytes = (Get-ItemProperty $Approved -ea 0).$Name
  "  login entry: $(RunEntry) [$(if ($bytes) { $bytes[0] })]"
  if (Test-Path $Data) { "  settings folder: $((Get-ChildItem $Data).Name -join ', ')" }
  if (Test-Path "$Cache\apps_cache.json") {
    $raw = [IO.File]::ReadAllText("$Cache\apps_cache.json"); $n = @($raw | ConvertFrom-Json).Count
    "  app list: $n apps, saved by the $(if ($raw -match 'pinyin_full') { 'old' } else { 'new' }) version; $(@(Get-ChildItem "$Cache\icons\*.png" -ea 0).Count) icons; WebView2 folder: $(Test-Path "$Cache\EBWebView")"
  }
}

# The settings of a person who has used v0.4.0 and changed everything.
$Glass = [ordered]@{ glass_blur = 14; glass_fps = 45; strength = 33; chroma = 0.2; squircle_n = 4.0; search_height = 50; search_offset = 12; results_height = 300; edge_hl = 0.55; specular = 0.5; fresnel = 0.9; corner_radius = 24.0; z_radius = 40.0; opacity = 0.95; shadow_opacity = 0.0; shadow_spread = 0.0; distortion = 0.0; saturation = 0.25; brightness = -0.05; tint_strength = 0.3; bevel_mode = $true; style_version = 2 }
function Write-OldSettings {
  [void](New-Item $Data, 'C:\fz tools\Portable Zebra' -ItemType Directory -Force)
  # Only Windows' own PowerShell can write a program.
  powershell -NoProfile -Command 'Add-Type -OutputType WindowsApplication -OutputAssembly "C:\fz tools\Portable Zebra\Portable Zebra.exe" -TypeDefinition "class P { static void Main() { System.Threading.Thread.Sleep(60000); } }"'
  $s = [ordered]@{ shortcut = 'Ctrl+Alt+J'; theme = 'light'; autostart = $true; recent_apps = @(); custom_app_dirs = @('C:\fz tools')
    web_engines = @{ g = 'https://google.com/search?q={}'; zh = 'https://www.zhihu.com/search?q={}' }; glass_settings = $Glass }
  [IO.File]::WriteAllText("$Data\settings.json", ($s | ConvertTo-Json -Depth 5), [Text.UTF8Encoding]::new($false))
}
function Check-Settings {
  $s = Settings
  Check 'hotkey, theme, autostart' ($s.shortcut -eq 'Ctrl+Alt+J' -and $s.theme -eq 'light' -and $s.autostart)
  Check 'own search engine and own folder' ($s.web_engines.zh -like '*zhihu*' -and $s.custom_app_dirs -contains 'C:\fz tools')
  $off = $Glass.Keys | ? { $s.glass_settings.$_ -ne $Glass[$_] }
  Check "all $($Glass.Count) glass values $(if ($off) { 'but ' + ($off -join ', ') })" (!$off)
  $r = $s.recent_apps | % { Split-Path $_ -Leaf }
  Check "last opened: $($r -join ', ')" ((-join $r) -match 'Portable Zebra' -and (-join $r) -match 'Notepad')
}
# The window, by the names a screen reader gets.
function Names {
  $w = $E::RootElement.FindFirst('Children', [Windows.Automation.PropertyCondition]::new($E::ProcessIdProperty, $p.Id))
  if (!$w) { return @() }; try { $w.FindAll('Descendants', $FzAll).Current.Name } catch { @() }
}
function Await($what, $pattern, $max = 60) {
  $c = [Diagnostics.Stopwatch]::StartNew()
  while ($c.Elapsed.TotalSeconds -lt $max) { $hit = @(Names) -match $pattern | select -First 1; if ($hit) { return Check ("{0} ({1:n1} s): {2}" -f $what, $c.Elapsed.TotalSeconds, $hit) $true }; Start-Sleep -m 200 }
  Check "$what, not within $max s" $false; "  shown: $((@(Names) | ? { $_ } | select -Unique) -join ' | ')"
}
# Follows the one launcher that is running now.
function Follow { Start-Sleep 6; $script:p = Running | select -First 1; if (!$p) { return '  no launcher is running' }; $script:h = $p.MainWindowHandle }
function Start-It($exe, $version) { Start-Process $exe; Follow; Await "window of $version" "v$version" 60; Await 'apps' '更新|成功加载|个应用' 60; Start-Sleep 5 }
function Press-HotKey { K 0x11 $false; K 0x12 $false; K 0x4A $false; K 0x4A $true; K 0x12 $true; K 0x11 $true; Start-Sleep 1; $p.Refresh() }
function Shown { if ($p.MainWindowHandle -ne 0) { $script:h = $p.MainWindowHandle }; [N.U]::IsWindowVisible($h) }
function Open-It { if (!(Shown)) { Press-HotKey }; Key 0x1B; if (!(Shown)) { Press-HotKey }; Check 'the hotkey Ctrl+Alt+J opens it' (Shown) }
function Use-Apps {
  foreach ($app in 'notepad', 'portable zebra') {
    Open-It; Txt $app; Await "search finds $app" "(?i)^$app\b" 30; Key 0x0D; Start-Sleep 4
    $mine = Get-Process 'notepad', 'Portable Zebra' -ea 0; Check "Enter opened it" ([bool]$mine); $mine | Stop-Process -Force -ea 0
  }
}
function Use-New {
  Open-It; Start-Sleep 1
  "  home page: $((@(Names) -match '^打开 ') -join ', ')"
  Txt 'zebra'; Await 'search finds the portable program' '(?i)^Portable Zebra\b' 30
  $u = "$Data\app_usage.json"; Key 0x0D; Start-Sleep 4; Get-Process 'Portable Zebra' -ea 0 | Stop-Process -Force
  if (Test-Path $u) { "  usage: $([IO.File]::ReadAllText($u))" }
}
# As Windows does at login: the whole line at once, quotes or not.
function Log-In($version) {
  Quit-All; "  runs: $(RunEntry)"
  try { [void][Microsoft.VisualBasic.Interaction]::Shell((RunEntry), 'NormalFocus') } catch { "  failed: $_" }
  Follow; Start-Sleep 8; if (!$p) { return }
  Check "the login entry starts $version, hidden" ((Ver $p.Path) -eq $version -and !(Shown))
}
function Msi($what, $file) {
  $log = "$env:TEMP\msi-$([guid]::NewGuid()).log"
  $c = [Diagnostics.Stopwatch]::StartNew()
  $m = Start-Process msiexec -ArgumentList $what, "`"$file`"", '/qn', '/norestart', '/l*v', "`"$log`"" -Wait -PassThru
  "  msiexec $what $(Split-Path $file -Leaf): code $($m.ExitCode) after $([int]$c.Elapsed.TotalSeconds) s (3010 = needs a restart)"
  Get-Content $log | Select-String 'Restart Manager|RESTART MANAGER|being held in use|Error 1\d\d\d|scheduled for deletion|reboot is required|WIX_UPGRADE_DETECTED property|Removal completed|ShutdownInitiated' | select -First 12 | % { "    $($_.Line.Trim())" }
}
function Nsis($file) { $n = Start-Process $file '/S' -Wait -PassThru; Start-Sleep 2; "  $(Split-Path $file -Leaf) /S: code $($n.ExitCode)" }
function Uninstall-Nsis { $n = Start-Process "$env:LOCALAPPDATA\$Name\uninstall.exe" '/S' -Wait -PassThru; Start-Sleep 5; "  uninstall.exe /S: code $($n.ExitCode)" }
# Clicks through the installer's windows as they come, always the button chosen for you.
function Wizard($file) {
  Start-Process $file; $last = ''; $quiet = 0
  $dialogs = [Windows.Automation.PropertyCondition]::new($E::ClassNameProperty, '#32770')
  foreach ($i in 1..120) {
    Start-Sleep 1; $did = $false
    foreach ($w in $E::RootElement.FindAll('Children', $dialogs)) {
      $all = @($w.FindAll('Descendants', $FzAll))
      foreach ($inner in $w.FindAll('Children', $dialogs)) { $all += @($inner.FindAll('Descendants', $FzAll)) }
      $text = ($all | % { $n = $_.Current.Name; $t = $null; if ($_.TryGetCurrentPattern([Windows.Automation.TogglePattern]::Pattern, [ref]$t)) { $n += "[$($t.Current.ToggleState)]" }; if ($_.TryGetCurrentPattern([Windows.Automation.SelectionItemPattern]::Pattern, [ref]$t) -and $t.Current.IsSelected) { $n += '[chosen]' }; $n } | ? { $_ } | select -Unique) -join ' | '
      $button = $all | ? { $_.Current.ControlType -eq [Windows.Automation.ControlType]::Button -and $_.Current.IsEnabled -and !$_.Current.IsOffscreen -and $_.Current.Name -match '^(&?Next|&?Install|&?Uninstall|OK|&?Close|&?Finish|下一步|安装|卸载|移除|确定|关闭|完成)' } | select -First 1
      if (!$button) { continue }
      if ($text -ne $last) { "  [$($w.Current.Name)] $text"; $last = $text }
      "    presses '$($button.Current.Name)'"
      try { $button.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern).Invoke(); $did = $true } catch { "    $_" }
      break
    }
    if ($did) { $quiet = 0 } else { $quiet++ }
    if ($quiet -gt 12) { break }
  }
}
function Pin-Copy($target) {
  # What pinning to the taskbar leaves: a shortcut of its own, to the same program.
  $dir = "$env:APPDATA\Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar"; [void](New-Item $dir -ItemType Directory -Force)
  $s = (New-Object -ComObject WScript.Shell).CreateShortcut("$dir\$Name.lnk"); $s.TargetPath = $target; $s.Save()
}
function Pin-State {
  $f = "$env:APPDATA\Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar\$Name.lnk"
  if (Test-Path $f) { $t = (New-Object -ComObject WScript.Shell).CreateShortcut($f).TargetPath; "  taskbar shortcut -> $t $(Ver $t)" } else { '  taskbar shortcut: gone' }
}

Write-OldSettings
Step "v0.4.0, used ($Way)"
switch ($Way) {
  { $_ -in 'nsis', 'wizard' } { Nsis $OldSetup; $exe = "$env:LOCALAPPDATA\$Name\$Name.exe" }
  'msi' { Msi '/i' $OldMsi; $exe = "$env:ProgramFiles\$Name\$Name.exe" }
  'portable' { [void](New-Item 'C:\My Tools' -ItemType Directory -Force); Copy-Item $OldExe 'C:\My Tools'; $exe = "C:\My Tools\$(Split-Path $OldExe -Leaf)" }
  'mixed' { Nsis $OldSetup; $exe = "$env:LOCALAPPDATA\$Name\$Name.exe" }
}
Start-It $exe '0.4.0'; Use-Apps; Pin-Copy $exe; State; Check-Settings; Pin-State

if ($Way -in 'nsis', 'wizard', 'msi') {
  Step 'to the new version while the old one runs'
  switch ($Way) { 'nsis' { Nsis $NewSetup } 'wizard' { Wizard $NewSetup; Start-Sleep 10 } 'msi' { Msi '/i' $NewMsi } }
  State; Pin-State
  Check 'the new program is there' ((Ver $exe) -eq '0.5.0')
  Check 'one entry under Apps' (@(Entries).Count -eq 1)
  Check 'one shortcut in the Start Menu' (@(Links | ? { $_.File -match 'Start Menu' -and $_.File -notmatch 'Uninstall' }).Count -eq 1)
  Step 'login, with what the old version registered'
  Log-In '0.5.0'; Use-New; Start-Sleep 5; State; Check-Settings

  Step 'back to v0.4.0 while the new one runs'
  if ($Way -eq 'msi') { Msi '/i' $OldMsi } else { Nsis $OldSetup }
  State; Quit-All; Start-It $exe '0.4.0'; Open-It; "  home page: $((@(Names) -match '^打开 ') -join ', ')"; Txt 'zebra'; Await 'search finds the portable program' '(?i)^Portable Zebra\b' 30
  State; Check-Settings

  Step 'to the new version again, nothing running'
  Quit-All; if ($Way -eq 'msi') { Msi '/i' $NewMsi } else { Nsis $NewSetup }
  Start-It $exe '0.5.0'; State; Check-Settings

  Step 'uninstalled while it runs'
  if ($Way -eq 'msi') { Msi '/x' $NewMsi } else { Uninstall-Nsis }
  State; Pin-State
  "  left in the registry: $((Get-ItemProperty 'HKCU:\Software\levenst\*' -ea 0 | Out-String).Trim() -replace '\s+', ' ')"
}
if ($Way -eq 'portable') {
  $new = "C:\My Tools\$(Split-Path $NewExe -Leaf)"; Copy-Item $NewExe $new
  Step 'the new file is started while the old one runs'
  Start-Process $new; Start-Sleep 8; State
  Check 'the new version runs' ((Running | % { Ver $_.Path }) -contains '0.5.0')
  Step 'login before the new file was ever used'
  Log-In '0.4.0'
  Step 'old one ended, new file started once'
  Quit-All; Start-It $new '0.5.0'; Use-New; State; Check-Settings; Log-In '0.5.0'; Pin-State
  Step 'the old file again'
  Quit-All; Start-It $exe '0.4.0'; State; Check-Settings
  Step 'the new program under the old name'
  Quit-All; Copy-Item $NewExe $exe -Force; Log-In '0.5.0'; State; Check-Settings; Pin-State
  Step 'the setup, while the portable one runs'
  Nsis $NewSetup; Start-Process "$env:LOCALAPPDATA\$Name\$Name.exe"; Start-Sleep 8; State
}
if ($Way -eq 'mixed') {
  Step 'MSI of the new version over the v0.4.0 setup'
  Msi '/i' $NewMsi; State
  Check 'one entry under Apps' (@(Entries).Count -eq 1)
  Step 'then the old entry uninstalled'
  Quit-All; Uninstall-Nsis; State
  $left = (Links | ? { $_.File -match 'Start Menu' -and $_.File -notmatch 'Uninstall' }).Target; Check "the program is still there: $left" ($left -and (Test-Path @($left)[0]))
  Msi '/x' $NewMsi; State
  Step 'v0.4.0 MSI, then the setup of the new version'
  Msi '/i' $OldMsi; Nsis $NewSetup; State
  Check 'one entry under Apps' (@(Entries).Count -eq 1)
  Step 'then the MSI uninstalled'
  Msi '/x' $OldMsi; State
  Check-Settings
}
Quit-All
