. "$PSScriptRoot/probe-lib.ps1"; $T=$FzAll
[Console]::OutputEncoding=[Text.Encoding]::UTF8
# ---- The same in all five scenario scripts. Names begin with z, so that a step's own variables are not hidden.
Add-Type -Namespace N -Name V -UsingNamespace System.Text,System.Collections.Generic -IgnoreWarnings -MemberDefinition @'
[DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern short VkKeyScanW(char c);
[DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetWindowTextW(IntPtr w, StringBuilder s, int n);
[DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetClassNameW(IntPtr w, StringBuilder s, int n);
[DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr w, out uint id);
[DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr w, uint m, IntPtr a, IntPtr b);
[DllImport("user32.dll")] public static extern bool IsIconic(IntPtr w);
[DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr w, int how);
[DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr w);
[StructLayout(LayoutKind.Sequential)] public struct Pt { public int X, Y; }
[DllImport("user32.dll")] static extern IntPtr WindowFromPoint(Pt p);
[DllImport("user32.dll")] static extern IntPtr GetAncestor(IntPtr w, uint kind);
delegate bool Each(IntPtr w, IntPtr x);
[DllImport("user32.dll")] static extern bool EnumWindows(Each f, IntPtr x);
public static string Title(IntPtr w){ var s=new StringBuilder(400); GetWindowTextW(w,s,400); return s.ToString(); }
public static string Class(IntPtr w){ var s=new StringBuilder(260); GetClassNameW(w,s,260); return s.ToString(); }
public static int Owner(IntPtr w){ uint id; GetWindowThreadProcessId(w,out id); return (int)id; }
public static IntPtr At(int x, int y){ var p=new Pt(); p.X=x; p.Y=y; return GetAncestor(WindowFromPoint(p),2); }
public static IntPtr[] Tops(){ var l=new List<IntPtr>(); EnumWindows((w,x)=>{ l.Add(w); return true; },IntPtr.Zero); return l.ToArray(); }
'@
$zClock=[Diagnostics.Stopwatch]::StartNew()
# Nothing may wait for ever: after 265 s the launcher is ended, which frees a stuck question to it, and then this script.
$zInfo=[Diagnostics.ProcessStartInfo]::new((Get-Process -Id $PID).Path, "-NoProfile -Command `"Start-Sleep 265; Stop-Process -Name fromzero-launcher -Force; Start-Sleep 20; Stop-Process -Id $PID -Force`"")
$zInfo.CreateNoWindow=$true; $zInfo.UseShellExecute=$false; $zInfo.RedirectStandardOutput=$true; $zInfo.RedirectStandardError=$true
$zDog=[Diagnostics.Process]::Start($zInfo)
$conf="$env:APPDATA\com.levenst.fromzero-launcher"; $file="$conf\settings.json"
$script:hot=0x11,0x12,0x20; $script:zGood=0; $script:zBad=0
$docs=[Environment]::GetFolderPath('MyDocuments'); $down="$env:USERPROFILE\Downloads"; [void][IO.Directory]::CreateDirectory($down)

# Results
function Say($zOk,$zWhat,$zWant,$zGot){ if($zOk){ $script:zGood++; Write-Host "ok $zWhat" } else { $script:zBad++; Write-Host "WRONG ${zWhat}: expected $zWant, got $zGot" } }
function Note($zText){ Write-Host "note $zText" }
function Until([scriptblock]$zTest,$zSec=8){ $zTimer=[Diagnostics.Stopwatch]::StartNew(); while($true){ try{ if(& $zTest){ return $true } }catch{}; if($zTimer.Elapsed.TotalSeconds -gt $zSec){ return $false }; Start-Sleep -m 120 } }
function Check($zWhat,$zWant,[scriptblock]$zTest,[scriptblock]$zGot,$zSec=8){ $zOk=Until $zTest $zSec; $zText=''; if(!$zOk){ $zText=try{ "'" + (@(& $zGot | select -First 6) -join "' | '") + "'" }catch{ "$_" } }; Say $zOk $zWhat $zWant $zText }
function Part($zName,[scriptblock]$zBody){ if($zClock.Elapsed.TotalSeconds -gt 205){ Note "left out for lack of time: $zName"; return }
 Write-Host "-- $zName ($([int]$zClock.Elapsed.TotalSeconds) s)"; try{ & $zBody }catch{ $script:zBad++; Write-Host "WRONG ${zName}: the step broke off, $_ (line $($_.InvocationInfo.ScriptLineNumber))" } }

# What the launcher shows
$zCache=[Windows.Automation.CacheRequest]::new()
$zCache.Add($E::NameProperty); $zCache.Add($E::ControlTypeProperty); $zCache.Add($E::BoundingRectangleProperty); $zCache.Add([Windows.Automation.SelectionItemPattern]::IsSelectedProperty)
function All($zType,$zRoot){ if(!$zRoot){ $zRoot=$E::FromHandle($h) }
 $zCond=if($zType){ [Windows.Automation.PropertyCondition]::new($E::ControlTypeProperty,[Windows.Automation.ControlType]::$zType) }else{ $T }
 $zUse=$zCache.Activate(); try{ $zRoot.FindAll('Descendants',$zCond) }finally{ $zUse.Dispose() } }
function Names($zType,$zRoot){ All $zType $zRoot | % { $_.Cached.Name } | ? { $_ } }
function One($zType,$zName,$zRoot){ All $zType $zRoot | ? { $_.Cached.Name -eq $zName } | select -First 1 }
function Rows { $zList=One 'List' '搜索结果'; if($zList){ All 'ListItem' $zList } }                 # elements; not those of a folder's preview
function RowNames { Rows | % { $_.Cached.Name } }                                                 # "title path badge"
function Picked { Rows | ? { $_.GetCachedPropertyValue([Windows.Automation.SelectionItemPattern]::IsSelectedProperty) } | select -First 1 | % { $_.Cached.Name } }
function Preview { $zGroup=One 'Group' '预览'; if($zGroup){ (@(Names $null $zGroup) -join "`n") } }
function Cards { All 'Button' | % { $_.Cached.Name } | ? { $_ -like '打开 *' } | % { $_.Substring(3) } }    # the apps of the home page
function Footer { Names 'Text' | ? { $_ -like 'v*·*' -or $_ -match '被占用|没能打开' } | select -First 1 }
function Value($zEl){ $zPat=$null; if($zEl -and $zEl.TryGetCurrentPattern([Windows.Automation.ValuePattern]::Pattern,[ref]$zPat)){ $zPat.Current.Value } }
function Box { # what stands in the search box; copied out where UI Automation does not tell
 $zBox=All $null | ? { $_.Cached.Name -eq '搜索应用和文件' -and $_.Cached.ControlType.ProgrammaticName -match 'ComboBox|Edit' } | select -First 1
 $zText=Value $zBox; if($null -ne $zText){ return $zText }
 if(!(IsOpen)){ return $null }; Set-Clipboard '<nothing>'; Combo 0x11,0x41; Combo 0x11,0x43; Start-Sleep -m 200; $zText=Get-Clipboard -Raw; Key 0x23; if($zText -match '^<nothing>'){ '' }else{ $zText } }
function Rest($zSec=7){ $zTimer=[Diagnostics.Stopwatch]::StartNew(); $zOld='?'; while($zTimer.Elapsed.TotalSeconds -lt $zSec){ $zNew=@(RowNames) -join "`n"; if($zNew -and $zNew -eq $zOld){ break }; $zOld=$zNew; Start-Sleep -m 600 }; RowNames }  # the rows once they stay the same

# Keys and mouse
function IsUp { [N.U]::IsWindowVisible($h) }
function IsOpen { [N.U]::IsWindowVisible($h) -and [N.U]::GetForegroundWindow() -eq $h }
function Combo([int[]]$zKeys){ foreach($zKey in $zKeys){ K $zKey $false }; for($zAt=$zKeys.Count-1;$zAt -ge 0;$zAt--){ K $zKeys[$zAt] $true } }
function Chars($zText,$zGap=25){ foreach($zChar in $zText.ToCharArray()){ $zCode=[N.V]::VkKeyScanW($zChar); $zShift=($zCode -band 0x100) -ne 0; $zKey=$zCode -band 0xFF; if($zShift){ K 0x10 $false }; K $zKey $false; K $zKey $true; if($zShift){ K 0x10 $true }; if($zGap){ Start-Sleep -m $zGap } } }
function Wipe { Combo 0x11,0x41; Key 0x2E }
function Paste($zText){ foreach($zTry in 1..5){ Set-Clipboard -Value $zText; if((Get-Clipboard -Raw) -eq $zText){ break }; Start-Sleep -m 200 }; Combo 0x11,0x56 }
function Summon { foreach($zTry in 1..3){ if(IsOpen){ return }; Combo $script:hot; if(Until { IsOpen } 5){ Start-Sleep -m 400; return } }; throw "the launcher does not open: $(Vis), in front: '$([N.V]::Title([N.U]::GetForegroundWindow()))'" }
function Away { if(IsOpen){ Key 0x1B; [void](Until { !(IsUp) } 4) }; if(IsUp){ Combo $script:hot; Start-Sleep 1; if(IsUp){ Combo $script:hot; Start-Sleep 1 } } }
function Q($zText){ Summon; Wipe; Start-Sleep -m 200; Paste $zText; Start-Sleep -m 300 }              # a new search from an empty box
function ClickOn($zEl,$zTimes=1){ if(!$zEl){ throw 'nothing there to click on' }; $zRect=$zEl.Cached.BoundingRectangle; Click ([int]($zRect.X+[math]::Min(80,$zRect.Width/2))) ([int]($zRect.Y+$zRect.Height/2)) $zTimes }
function Button($zName){ $script:zFound=$null; [void](Until { $script:zFound=One 'Button' $zName; $script:zFound } 5); ClickOn $script:zFound; Start-Sleep -m 500 }

# Start, stop, leave nothing behind
function Boot { Launch; $zWin=[N.V]::Tops() | ? { [N.V]::Owner($_) -eq $p.Id -and [N.V]::Title($_) -eq 'FromZero Launcher' } | select -First 1; if($zWin){ $script:h=$zWin }
 if(!(Until { Names 'Text' | ? { $_ -match '已更新|已成功加载' } } 40)){ Note "no app list after the start; shown: $(@(Names 'Text') -join ' | ')" }; Summon }
function Halt { if($p -and !$p.HasExited){ Stop-Process -Id $p.Id -Force -ea 0 }; Start-Sleep 3 }
function Clean { Get-Process fromzero-launcher -ea 0 | Stop-Process -Force; Start-Sleep 1; foreach($zDir in $conf,"$env:LOCALAPPDATA\com.levenst.fromzero-launcher"){ if(Test-Path $zDir){ Remove-Item $zDir -Recurse -Force -ea 0 } } }
function Finish { if(!$script:ended){ Say (!$p.HasExited) 'the launcher still runs at the end' 'running' "ended, code $(if($p.HasExited){ $p.ExitCode })" }; Halt; Get-Content err.txt -ea 0 | ? { $_ -match 'panic|rror' } | select -First 5 | % { Note "log: $_" }
 try{ $zDog.Kill() }catch{}; Write-Host "== $script:zGood ok, $script:zBad WRONG, $([int]$zClock.Elapsed.TotalSeconds) s" }
function Opened($zPart){ @(Get-CimInstance Win32_Process | ? { $_.CommandLine -and $_.CommandLine.Contains($zPart) -and $_.ProcessId -ne $PID }) }   # programs started with that file
# ---- The scenario
# Settings: every control changed with mouse and keyboard, saved, read back from the file and after a restart; cancel; reset; hotkey; own app folder.
Clean
$run='HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'; if(!(Test-Path $run)){ [void](New-Item $run -Force) }; Remove-ItemProperty $run 'fromzero-launcher' -ea 0
$own='C:\我的软件'; [void][IO.Directory]::CreateDirectory("$own\画图工具"); Copy-Item "$env:WINDIR\System32\whoami.exe" "$own\画图工具\画图工具.exe" -Force
$keys=[ordered]@{'折射强度'='strength';'弧边宽度'='z_radius';'边缘模糊'='glass_blur';'彩虹色散'='chroma';'表面起伏'='distortion';'折射帧率'='glass_fps';'边缘高光'='edge_hl';'镜面反射'='specular';'菲涅尔反射'='fresnel';'亮度'='brightness';'饱和度'='saturation';'冰蓝染色'='tint_strength';'玻璃不透明度'='opacity';'圆角半径'='corner_radius';'圆角曲线'='squircle_n';'搜索框高度'='search_height';'搜索框上边距'='search_offset';'内容区高度'='results_height'}
$defaults=@{glass_blur=10;glass_fps=60;strength=28;chroma=0.12;squircle_n=4.5;search_height=46;search_offset=10;results_height=280;edge_hl=0.6;specular=0.6;fresnel=1;corner_radius=30;z_radius=36;opacity=1;distortion=0;saturation=0.15;brightness=-0.12;tint_strength=0.15}
$old=0x11,0x12,0x20; $new=0x11,0x12,0x4B   # Ctrl+Alt+Space, Ctrl+Alt+K
Boot

function Conf { [IO.File]::ReadAllText($file) | ConvertFrom-Json }
function SetOpen { [bool](One 'Button' '保存') }
function OpenSet($zByKeys){ Summon; if(SetOpen){ return }; if($zByKeys){ Combo 0x11,0xBC }else{ Button '打开设置' }; if(!(Until { SetOpen } 5)){ throw 'the settings do not open' }; Start-Sleep -m 300 }
function Tab($zName){ ClickOn (One 'TabItem' $zName); Start-Sleep -m 400 }
function Number($zEl){ [math]::Round($zEl.GetCurrentPattern([Windows.Automation.RangeValuePattern]::Pattern).Current.Value,4) }
function IsOn($zName){ (One 'CheckBox' $zName).GetCurrentPattern([Windows.Automation.TogglePattern]::Pattern).Current.ToggleState -eq 'On' }
function IntoView($zType,$zName){ $zEl=One $zType $zName; if(!$zEl){ throw "no $zType '$zName'" }; $zPat=$null; if($zEl.TryGetCurrentPattern([Windows.Automation.ScrollItemPattern]::Pattern,[ref]$zPat)){ $zPat.ScrollIntoView(); Start-Sleep -m 200 }; One $zType $zName }
function Flip($zName){ [void](IntoView 'CheckBox' $zName); $zRow=(One 'Text' $zName).Cached.BoundingRectangle; $zBox=(One 'CheckBox' $zName).Cached.BoundingRectangle; Click ([int]($zBox.X+14)) ([int]($zRow.Y+$zRow.Height/2)); Start-Sleep -m 400 }
function ThemeBox { All $null | ? { $_.Cached.Name -eq '主题' -and $_.Cached.ControlType.ProgrammaticName -notmatch 'Text|Group' } | select -First 1 }
function Theme { Value (ThemeBox) }
function Pick($zDown,$zWant){ $zEl=ThemeBox; $zR=$zEl.Cached.BoundingRectangle; Click ([int]($zR.X+$zR.Width/2)) ([int]($zR.Y+$zR.Height/2)); Start-Sleep -m 500; Key $zDown; Key 0x0D; Check "theme chosen with mouse and arrow key" $zWant { (Theme) -eq $zWant } { Theme } 3 }
# All sliders of the open tab: a click into the track, then one step with the arrow key.
function Sliders($zPart){ foreach($zSlider in @(Names 'Slider')){ if($zSlider -notin @($keys.Keys)){ Note "unknown slider '$zSlider'"; continue }
 $zEl=IntoView 'Slider' $zSlider; $zWas=Number $zEl; $zR=$zEl.Cached.BoundingRectangle
 Click ([int]($zR.X+$zR.Width*$zPart)) ([int]($zR.Y+$zR.Height/2)); Start-Sleep -m 150; $zClicked=Number $zEl; Key 0x27; $zNow=Number $zEl
 $script:set[$zSlider]=$zNow; if($zClicked -eq $zWas -or $zNow -le $zClicked){ $script:lazy+="$zSlider $zWas > $zClicked > $zNow" } } }
function Shown { $zAll=@{}; foreach($zTab in '玻璃材质','布局'){ Tab $zTab; foreach($zEl in @(All 'Slider')){ $zAll[$zEl.Cached.Name]=Number $zEl } }; $zAll }
function Differ($zHave,$zWant){ foreach($zName in $zWant.Keys){ if($null -eq $zHave[$zName] -or [math]::Abs($zHave[$zName]-$zWant[$zName]) -gt 0.0011){ "$zName $($zHave[$zName]) instead of $($zWant[$zName])" } } }
function Hides($zWhat){ Check $zWhat 'hidden' { !(IsUp) } { Vis; Names 'Text' | ? { $_ -match '失败|被占用' } } 6; Start-Sleep -m 500 }
function Hotkey($zKeys,$zWorks,$zWhat){ Away; Combo $zKeys; Start-Sleep 2; Say ((IsOpen) -eq $zWorks) $zWhat $(if($zWorks){ 'it opens' }else{ 'nothing happens' }) (Vis); Away }
$script:set=@{}; $script:lazy=@()

Part 'general' {
 OpenSet; Say ((Theme) -eq '深色') 'the theme is dark at first' '深色' (Theme)
 Pick 0x28 '浅色'
 Flip '开机自启动'; Say (IsOn '开机自启动') 'start at login switched on with the mouse' 'On' 'Off'
 $f=IntoView 'Edit' '额外的应用目录'; ClickOn $f; Paste $own; Check 'own app folder typed in' $own { (Value (One 'Edit' '额外的应用目录')) -eq $own } { Value (One 'Edit' '额外的应用目录') } 3
 [void](IntoView 'Button' '录制'); Button '录制'; Combo $new; Check 'the new hotkey is recorded' 'Ctrl+Alt+K' { Names 'Text' | ? { $_ -eq 'Ctrl+Alt+K' } } { Names 'Text' | ? { $_ -match 'Ctrl|需含|不能用' }; Vis } 3
}
Part 'glass and layout' {
 Tab '玻璃材质'; Sliders 0.7; Flip '穹顶透镜模式'; Say (IsOn '穹顶透镜模式') 'dome mode switched on with the mouse' 'On' 'Off'; Start-Sleep 1
 Tab '玻璃材质'; Key 0x28; Check 'Down goes to the next tab' '布局' { @(Names 'Slider') -contains '圆角半径' } { Names 'Slider' } 3; Start-Sleep -m 300
 Sliders 0.35; Say (!$script:lazy) 'every slider follows the mouse and then the arrow key' 'was > clicked > one step more' ($script:lazy -join ' ; ')
 $left=@($keys.Keys | ? { $_ -notin @($script:set.Keys) }); Say ($left.Count -eq 0 -or "$left" -eq '折射帧率') "all $($keys.Count) sliders were there (the frame rate only without native glass)" 'none missing' ($left -join ', ')
}
function InFile($zWhat){ $script:now=Conf; Say ($script:now.theme -eq 'light') "${zWhat}: theme" 'light' $script:now.theme; Say ($script:now.autostart) "${zWhat}: start at login" 'true' $script:now.autostart
 Say ($script:now.shortcut -eq 'Ctrl+Alt+K') "${zWhat}: hotkey" 'Ctrl+Alt+K' $script:now.shortcut; Say ("$($script:now.custom_app_dirs)" -eq $own) "${zWhat}: own folder" $own "$($script:now.custom_app_dirs)"
 $zWrong=@(foreach($zName in $script:set.Keys){ $zIs=$script:now.glass_settings.($keys[$zName]); if([math]::Abs($zIs-$script:set[$zName]) -gt 0.0011){ "$zName $zIs instead of $($script:set[$zName])" } }); Say (!$zWrong) "${zWhat}: $($script:set.Count) sliders" 'as set' ($zWrong -join ' ; ')
 Say ($script:now.glass_settings.bevel_mode) "${zWhat}: dome mode" 'true' $script:now.glass_settings.bevel_mode }
Part 'saving' {
 Button '保存'; Hides 'saving puts the launcher away'; InFile 'in the file'
 $v=(Get-ItemProperty $run -ea 0).'fromzero-launcher'; Say ($v -match '^".+fromzero-launcher\.exe" --autostart$') 'Windows starts it at login' 'the path in quotes and --autostart' "'$v'"
 $script:hot=$new; Hotkey $new $true 'the new hotkey works at once'; Hotkey $old $false 'the old one is dead'
}
Part 'own app folder' { Q 'huatu'; Check 'its program is found without a restart, by pinyin' '画图工具' { RowNames | ? { $_ -like "画图工具 $own\画图工具\画图工具.exe *" } } { RowNames } 20 }
Part 'cancel' {
 $before=[IO.File]::ReadAllText($file)
 foreach($way in '取消','Esc','关闭设置'){ OpenSet; Say ((Theme) -eq '浅色' -and (IsOn '开机自启动')) "opened again before ${way}: what was saved is shown" '浅色, On' "$(Theme), $(IsOn '开机自启动')"
  Pick 0x26 '深色'; Flip '开机自启动'; Tab '玻璃材质'; $s=IntoView 'Slider' '折射强度'; $q=$s.Cached.BoundingRectangle; Click ([int]($q.X+20)) ([int]($q.Y+$q.Height/2)); Start-Sleep 1
  if($way -eq 'Esc'){ Key 0x1B }else{ $zB=One 'Button' $way; $zR=$zB.Cached.BoundingRectangle; $zX=[int]($zR.X+[math]::Min(80,$zR.Width/2)); $zY=[int]($zR.Y+$zR.Height/2); $zTop=[N.V]::At($zX,$zY); $zEl=$E::FromPoint([Windows.Point]::new($zX,$zY)).Current; $zWhat="button $($zR.X),$($zR.Y),$($zR.Width),$($zR.Height); at $zX,${zY}: '$([N.V]::Title($zTop))' $([N.V]::Class($zTop)), element '$($zEl.Name)' $($zEl.ControlType.ProgrammaticName)"
   Button $way; Start-Sleep 1
   if(SetOpen){ $zF=$E::FocusedElement.Current; $zR2=(One 'Button' $way).Cached.BoundingRectangle; Note "MISSED $way : before $zWhat; now button $($zR2.X),$($zR2.Y); focus '$($zF.Name)' $($zF.ControlType.ProgrammaticName); $(Vis); lists $(@(Names 'ListItem') -join '|')"; Start-Sleep 3; Note "after 3 s more: settings $(SetOpen)"; Button $way; Start-Sleep 1; Note "second click: settings $(SetOpen)" }else{ Note "fine $way : $zWhat" } }
  Check "$way closes the settings only" 'settings closed, launcher open' { !(SetOpen) -and (IsOpen) } { "settings $(SetOpen), $(Vis)" } 4
  Say ([IO.File]::ReadAllText($file) -eq $before) "$way leaves the file alone" 'unchanged' 'changed' }
 Chars 'abc'; Check 'typing goes to the search box after that' 'abc at the end' { (Box) -like '*abc' } { Box } 3; Wipe
 OpenSet; $wrong=@(Differ (Shown) $script:set); Say (!$wrong) 'the sliders are back at the saved values' 'as saved' ($wrong -join ' ; '); Key 0x1B
}
Part 'after a restart' {
 Halt; Boot; Say (Test-Path $file) 'the file is there' 'yes' 'no'; InFile 'after the restart'
 Hotkey $new $true 'the new hotkey works after the restart'; Hotkey $old $false 'the old one is still dead'
 OpenSet; Say ((Theme) -eq '浅色') 'the settings show the theme' '浅色' (Theme); $wrong=@(Differ (Shown) $script:set); Say (!$wrong) 'and the sliders' 'as saved' ($wrong -join ' ; '); Key 0x1B
}
Part 'reset, with the keyboard' {
 OpenSet $true; Button '恢复本页默认'; Say ((Theme) -eq '深色') 'reset shows the dark theme' '深色' (Theme); Say (!(IsOn '开机自启动')) 'and start at login off' 'Off' 'On'
 $wrong=@(Differ (Shown) $script:set); Say (!$wrong) 'and leaves the glass and layout pages alone' 'as saved' ($wrong -join ' ; ')
 foreach($zT in '玻璃材质','布局'){ Tab $zT; Button '恢复本页默认' }; Tab '常规'
 $dirs=Value (One 'Edit' '额外的应用目录'); if($dirs){ Note "reset leaves the own app folder in place: $dirs" }
 Combo 0x10,0x09; Start-Sleep -m 300; Check 'Shift+Tab from the reset button wraps or goes on inside the settings' 'a control of the settings' { $zF=$E::FocusedElement.Current.Name; $zF -and $zF -notmatch '搜索应用' } { $E::FocusedElement.Current.Name } 2
 Button '恢复本页默认'; foreach($i in 1..14){ if($E::FocusedElement.Current.Name -eq '保存'){ break }; Key 0x09 }; Say ($E::FocusedElement.Current.Name -eq '保存') 'Tab reaches the save button' '保存' $E::FocusedElement.Current.Name
 Key 0x0D; Hides 'Enter on it saves'; $script:hot=$old
 $c=Conf; $wrong=@(foreach($n in $defaults.Keys){ if([math]::Abs($c.glass_settings.$n-$defaults[$n]) -gt 0.0001){ "$n $($c.glass_settings.$n) instead of $($defaults[$n])" } }); if($c.glass_settings.bevel_mode){ $wrong+='dome mode still on' }
 Say (!$wrong) 'the file has the default glass' 'the defaults' ($wrong -join ' ; '); Say ($c.theme -eq 'dark' -and !$c.autostart -and $c.shortcut -eq 'Ctrl+Alt+Space') 'and the default theme, login and hotkey' 'dark, False, Ctrl+Alt+Space' "$($c.theme), $($c.autostart), $($c.shortcut)"
 $v=(Get-ItemProperty $run -ea 0).'fromzero-launcher'; Say (!$v) 'Windows starts it no more at login' 'no entry' "'$v'"
 Hotkey $old $true 'the default hotkey works again'; Hotkey $new $false 'the other one is dead'
}
Finish
Remove-Item $own -Recurse -Force -ea 0; Remove-ItemProperty $run 'fromzero-launcher' -ea 0
