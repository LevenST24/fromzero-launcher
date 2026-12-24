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
# The search box: web prefixes, addresses, commands, variables, quoted paths, and strange or hurried typing.
# Enter is pressed on one row only, the shutdown that asks first; no browser is opened.
Clean
$dir='C:\fz 搜索'; [void][IO.Directory]::CreateDirectory("$dir\子 目录"); $odd="$docs\心情😀日记.txt"
[IO.File]::WriteAllText("$dir\合同 终稿.txt",'x'); [IO.File]::WriteAllText($odd,'x'); $env:FZ_PROBE=$dir
Boot
# What has to be the selected row for a query, and how many rows there may be.
function First($zQuery,$zLike,$zWhat,$zCount=0){ Q $zQuery; $script:like=$zLike; $script:count=$zCount
 Check "$zWhat ('$zQuery')" "selected: $zLike$(if($zCount){ ", rows: $zCount" })" { (Picked) -like $script:like -and (!$script:count -or @(RowNames).Count -eq $script:count) } { "selected: $(Picked)"; "rows: $(@(RowNames).Count)"; RowNames } 6 }
Part 'web prefixes' {
 $w='%E5%A4%A9%E6%B0%94'
 First 'g 天气' "在 Google 搜索?天气?*google.com/search?q=$w *" 'Google' 1
 First 'b 天气' "在 百度 搜索?天气?*baidu.com/s?wd=$w *" 'Baidu' 1
 First 'bi 天气' "在 * 搜索?天气?*bing.com/search?q=$w *" 'Bing' 1
 First 'gh tauri' '在 GitHub 搜索“tauri”*github.com/search?q=tauri *' 'GitHub' 1
 First 'G 天气' "在 Google 搜索?天气?*" 'a capital prefix' 1
 First 'g c++ & c#' '在 Google 搜索“c++ & c#”*q=c%2B%2B%20%26%20c%23 *' 'signs with a meaning in addresses' 1
 Q '没有这种东西吧'; Check 'anything else can be searched for on the web' '在百度搜索' { (Picked) -like '在百度搜索“没有这种东西吧”*' } { RowNames }
}
Part 'addresses' {
 First 'https://example.com/a' '打开 https://example.com/a *网址' 'a whole address' 1
 First 'www.zhihu.com' '打开 www.zhihu.com *网址' 'www' 1
 First 'baidu.com' '打开 baidu.com *网址' 'an address without www'
 First 'baidu。com' '打开 baidu.com *网址' 'with the full stop of a Chinese input method'
 foreach($a in '192.168.1.1','localhost:3000'){ Q $a; $r=@(Rest 4); if(!($r | ? { $_ -like "打开 $a*" })){ Note "'$a' is not offered as an address: $($r -join ' | ')" } }
}
Part 'commands' {
 Q 'zz'; Wipe; Chars '>'; $all='锁定屏幕','睡眠','关闭计算机','重启计算机'
 Check "'>' lists the four commands" ($all -join ', ') { $r=@(RowNames); $r.Count -eq 4 -and !($all | ? { $n=$_; !($r | ? { $_ -like "$n *" }) }) } { RowNames }
 First '》lock' '锁定屏幕 *' 'the > of a Chinese input method' 1
 First '> sleep' '睡眠 *' 'sleep' 1
 First '> restart' '重启计算机 *' 'restart' 1
 foreach($two in @('锁屏','锁定屏幕'),@('睡眠','睡眠'),@('关机','关闭计算机'),@('重启','重启计算机')){ First $two[0] "$($two[1]) *" 'the plain word' }
 # One Enter must ask; nothing below presses it again.
 First '> shutdown' '关闭计算机 *' 'shutdown' 1
 if((IsOpen) -and (Box) -eq '> shutdown'){ Key 0x0D
  Check 'one Enter on shutdown asks first' '确认关闭计算机？' { (Picked) -like '确认关闭计算机？*' } { RowNames; Vis } 4
  Key 0x1B; Check 'Esc hides the question' 'hidden' { !(IsUp) } { Vis } 4; Start-Sleep 1
  Summon; Check 'summoned again, it is no longer asking' '关闭计算机, not 确认' { (Picked) -like '关闭计算机 *' } { RowNames } 4; Wipe }
}
Part 'variables and paths' {
 First '%FZ_PROBE%\' '返回上级目录 C:\ *' 'a variable with a backslash'; Check '   shows that folder' '子 目录, 合同 终稿.txt' { $r=@(RowNames); ($r -like '子 目录 *') -and ($r -like '合同 终稿.txt *') } { RowNames }
 First '%FZ_PROBE%' '返回上级目录 C:\ *' 'a variable alone'
 First '%userprofile%\Docu' 'Documents *' 'a variable and the start of a name'
 First '%windir%\explorer.exe' 'explorer.exe *' 'a file in a variable folder'
 First "`"$dir\合同 终稿.txt`"" '合同 终稿.txt *' 'a path in quotes, as Explorer copies it' 1
 First "`"$dir`"" 'fz 搜索 *' 'a folder in quotes' 1
 First 'c:/windows/system32/drivers/etc/ho' 'hosts *' 'forward slashes and small letters'
 First '%no_such_variable%' '在百度搜索“%no_such_variable%”*' 'an unknown variable is only a text'
}
Part 'strange input' {
 Q '   '; Start-Sleep 1; $r=@(RowNames); Say (!$r -and @(Cards).Count) 'only spaces: still the home page' 'the apps, no rows' "$($r.Count) rows, $(@(Cards).Count) apps"
 First 'f 😀' '心情😀日记.txt *' 'an emoji finds the file'
 First '😀😀' '在百度搜索“😀😀”*%F0%9F%98%80%F0%9F%98%80*' 'emoji alone'
 First '  notepad  ' 'Notepad *' 'spaces around a name'
 $long='很长的内容'*1000; Q $long; Check '5000 characters arrive' '5000' { "$(Box)".Length -eq 5000 } { "$(Box)".Length } 10; Start-Sleep 1; Say (IsOpen) 'and the launcher is still there' 'visible, in front' (Vis)
 First "第一行`r`n第二行" '在百度搜索“第一行*第二行”*' 'two pasted lines become one'
 First 'notepad' 'Notepad *' 'after that it searches as always'
}
Part 'fast typing' {
 Q 'notepad'; Start-Sleep 2; $script:want=(@(Rest) -join "`n"); Q 'power'; Start-Sleep 2; $script:power=(@(Rest) -join "`n")
 function Same($zWhat,$zText,$zRows){ $script:text=$zText; $script:rows=$zRows; Check $zWhat "'$zText' and its rows" { (Box) -eq $script:text -and (@(RowNames) -join "`n") -eq $script:rows } { "box: $(Box)"; RowNames } 6; Start-Sleep 1
  Say ((@(RowNames) -join "`n") -eq $zRows) '   and a second later still' "the rows of '$zText'" (@(RowNames) -join ' | ') }
 Wipe; Chars 'notepadxyz' 0; foreach($i in 1..3){ K 0x08 $false; K 0x08 $true }; Same 'typed too much and deleted it' 'notepad' $script:want
 Wipe; Chars 'power' 0; foreach($i in 1..5){ K 0x08 $false; K 0x08 $true }; Chars 'notepad' 0; Same 'typed, deleted, typed something else' 'notepad' $script:want
 Combo 0x11,0x41; Chars 'power' 0; Same 'select all and type over it' 'power' $script:power
 foreach($i in 1..6){ Combo 0x11,0x41; Chars $(if($i%2){ 'notepad' }else{ 'power' }) 0 }; Same 'to and fro six times' 'power' $script:power
 Combo 0x11,0x41; K 0x08 $false; K 0x08 $true; Check 'all deleted: the home page' 'the apps, no rows' { !(RowNames) -and (Cards) } { "box: $(Box)"; RowNames } 3; Start-Sleep 1; Say (!(RowNames)) '   and no late rows' 'none' (@(RowNames) -join ' | ')
}
Finish
Remove-Item $dir -Recurse -Force -ea 0; Remove-Item -LiteralPath $odd -ea 0
