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
# Apps: started by Enter, double click, the arrow keys and the mouse; the order on the home page; apps that come and go.
Clean
$dir='C:\fzapps'; $menu="$env:APPDATA\Microsoft\Windows\Start Menu\Programs\FZ Probe"; $log="$dir\started.txt"; $work="$dir\工作 目录"
Remove-Item $dir,$menu -Recurse -Force -ea 0; foreach($n in $work,$menu){ [void][IO.Directory]::CreateDirectory($n) }
# A program that writes down how it was started: its file | the folder it runs in | the whole command line.
[IO.File]::WriteAllText("$dir\p.cs",@'
using System; using System.Diagnostics; using System.IO; using System.Text; using System.Threading;
class P { static void Main(){ string line=Path.GetFileName(Process.GetCurrentProcess().MainModule.FileName)+"|"+Environment.CurrentDirectory+"|"+Environment.CommandLine+"\r\n";
 for(int i=0;i<20;i++){ try{ File.AppendAllText(@"C:\fzapps\started.txt",line,Encoding.UTF8); return; }catch(IOException){ Thread.Sleep(50); } } } }
'@)
& "$env:WINDIR\Microsoft.NET\Framework64\v4.0.30319\csc.exe" /nologo /target:winexe "/out:$dir\p.exe" "$dir\p.cs"
# WScript.Shell cannot write Chinese names on an English Windows, so the shortcuts are made with Windows' own interface.
Add-Type -IgnoreWarnings -TypeDefinition @'
using System; using System.Text; using System.Runtime.InteropServices; using System.Runtime.InteropServices.ComTypes;
namespace Fz {
[ComImport, Guid("00021401-0000-0000-C000-000000000046")] class ShellLink { }
[ComImport, InterfaceType(ComInterfaceType.InterfaceIsIUnknown), Guid("000214F9-0000-0000-C000-000000000046")] interface ILinkW {
 void GetPath([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder s, int n, IntPtr d, uint f);
 void GetIDList(out IntPtr i); void SetIDList(IntPtr i);
 void GetDescription([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder s, int n); void SetDescription([MarshalAs(UnmanagedType.LPWStr)] string s);
 void GetWorkingDirectory([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder s, int n); void SetWorkingDirectory([MarshalAs(UnmanagedType.LPWStr)] string s);
 void GetArguments([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder s, int n); void SetArguments([MarshalAs(UnmanagedType.LPWStr)] string s);
 void GetHotkey(out short k); void SetHotkey(short k); void GetShowCmd(out int c); void SetShowCmd(int c);
 void GetIconLocation([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder s, int n, out int i); void SetIconLocation([MarshalAs(UnmanagedType.LPWStr)] string s, int i);
 void SetRelativePath([MarshalAs(UnmanagedType.LPWStr)] string s, uint r); void Resolve(IntPtr w, uint f); void SetPath([MarshalAs(UnmanagedType.LPWStr)] string s); }
public static class Lnk { public static void Make(string file, string target, string args, string folder) {
 var link=(ILinkW)(object)new ShellLink(); link.SetPath(target); if(args!="") link.SetArguments(args); if(folder!="") link.SetWorkingDirectory(folder); ((IPersistFile)link).Save(file,true); } } }
'@
function App($zName,$zExe,$zArgs='',$zFolder=''){ Copy-Item "$dir\p.exe" "$dir\$zExe" -Force; [Fz.Lnk]::Make("$menu\$zName.lnk","$dir\$zExe",$zArgs,$zFolder) }
$given='--open "C:\我的 音乐\歌.mp3" /full'
App '飞鸟笔记' 'bird.exe' '' $work
App '星云播放器' 'nebula.exe' $given
App '青山日历' 'hill.exe'
App '坏掉的程序' 'gone.exe'; Remove-Item "$dir\gone.exe"
$d='D:\'; $green="${d}绿色软件\小工具"; $hasD=[IO.Directory]::Exists($d); if($hasD){ [void][IO.Directory]::CreateDirectory($green); Copy-Item "$dir\p.exe" "$green\小工具.exe" -Force }
Boot

function Lines { if(Test-Path $log){ [IO.File]::ReadAllLines($log) } }
# Whether that program was started since the last question, once, and the launcher put itself away.
function Started($zExe,$zHow){ $script:exe=$zExe; $zOk=Until { Lines | ? { $_ -like "$script:exe|*" } } 10; Start-Sleep -m 700; $zAll=@(Lines); $script:line="$($zAll | ? { $_ -like "$zExe|*" } | select -First 1)"
 Say ($zOk -and $zAll.Count -eq 1) "$zHow starts $zExe once" 'one start' "$($zAll.Count): $($zAll -join ' ; '); $(Vis); $(Footer)"
 Check '   and the launcher is gone' 'hidden' { !(IsUp) } { Vis } 4; Remove-Item $log -Force -ea 0 }
function Selected($zQuery,$zName){ Q $zQuery; Check "'$zQuery' has $zName first" "selected: $zName" { (Picked) -like "$zName *" } { "selected: $(Picked)"; RowNames } 15 }
function HomeIs($zWant,$zWhat){ Summon; Wipe; $script:want=$zWant; Check $zWhat $zWant { ((@(Cards) | select -First 8) -join ', ') -eq $script:want } { (@(Cards) -join ', ') } 6 }

Part 'before anything was started' { Wipe; $c=@(Cards); Say ($c.Count -in 1..8) 'the home page offers apps' '1 to 8 apps' "$($c.Count): $($c -join ', ')"
 Key 0x0D; Start-Sleep 1; Say (IsOpen) 'Enter on the untouched home page starts nothing' 'still open' (Vis); Remove-Item $log -Force -ea 0 }
Part 'Enter' { Selected 'fnbj' '飞鸟笔记'; Key 0x0D; Started 'bird.exe' 'Enter'
 Say ($script:line.Split('|')[1] -eq $work) 'the program runs in the folder its shortcut names' $work $script:line
 HomeIs '飞鸟笔记' 'the home page shows what was started'; Check 'the box is empty again' "''" { (Box) -eq '' } { Box } }
Part 'double click' { Q '星云'; [void](Until { Rows | ? { $_.Cached.Name -like '星云播放器 *' } } 10); ClickOn (Rows | ? { $_.Cached.Name -like '星云播放器 *' } | select -First 1) 2; Started 'nebula.exe' 'a double click'
 Say ($script:line.TrimEnd().EndsWith($given)) 'the arguments of the shortcut arrive unchanged' $given $script:line }
Part 'a program in a folder on D:' { if(!$hasD){ Note 'no D: here'; return }
 Selected 'xgj' '小工具'; Key 0x0D; Started '小工具.exe' 'Enter'; Say ($script:line.Split('|')[1] -eq $green) 'it runs in its own folder' $green $script:line }
Part 'third app, by full pinyin' { Selected 'qingshanrili' '青山日历'; Key 0x0D; Started 'hill.exe' 'Enter' }
$rest=if($hasD){ '小工具, ' }else{ '' }
Part 'home page' {
 HomeIs "青山日历, ${rest}星云播放器, 飞鸟笔记" 'the last started app is first'
 $n=if($hasD){ 3 }else{ 2 }; foreach($i in 1..$n){ Key 0x27 }; Key 0x0D; Started 'nebula.exe' "Right $n times and Enter on the home page"
 HomeIs "星云播放器, 青山日历, ${rest}飞鸟笔记" 'started again, it moves to the front'
 ClickOn (One 'Button' '打开 飞鸟笔记'); Started 'bird.exe' 'a click on the home page'
 HomeIs "飞鸟笔记, 星云播放器, 青山日历$(if($hasD){ ', 小工具' })" 'the clicked one is first now'
}
Part 'a shortcut whose program is gone' {
 $before=[N.V]::Tops() | ? { [N.U]::IsWindowVisible($_) }
 Selected '坏掉' '坏掉的程序'; Key 0x0D; Start-Sleep 4
 $script:asks=@([N.V]::Tops() | ? { [N.U]::IsWindowVisible($_) -and $_ -ne $h -and $_ -notin $before -and [N.V]::Title($_) }); $foot=Footer
 Say ($script:asks.Count -or $foot -match '没能打开') 'the user is told, by Windows or by the launcher' 'a window of Windows or 没能打开' "$(Vis); footer: $foot"
 Note "windows: $(@($script:asks | % { "'$([N.V]::Title($_))' $([N.V]::Class($_))" }) -join ', '); footer: $foot; $(Vis)"
 Selected 'fnbj' '飞鸟笔记'; Key 0x0D; Started 'bird.exe' 'meanwhile the launcher still works: Enter'
 foreach($w in $script:asks){ [void][N.V]::PostMessageW($w,0x10,[IntPtr]::Zero,[IntPtr]::Zero) }; Start-Sleep 1
 Summon; Wipe; $c=@(Cards) -join ', '; if($c -match '坏掉的程序'){ Note "it stands on the home page all the same: $c" }
}
Part 'an app that was removed' {
 Selected 'qingshan' '青山日历'; Remove-Item "$menu\青山日历.lnk"; Key 0x0D
 Check 'Enter right after its removal says so' '找不到这个程序' { Names 'Text' | ? { $_ -match '找不到这个程序' } } { Footer; Vis } 5
 App '柳叶相册' 'leaf.exe'; Away; Remove-Item $log -Force -ea 0
 Start-Sleep 31; Summon        # the Start Menu is read again when the launcher is opened, at most every 30 s
 Wipe; Check 'half a minute later it is gone from the home page' 'no 青山日历' { $c=@(Cards); $c.Count -and $c -notcontains '青山日历' } { Cards } 20
 Q '青山'; $r=@(Rest 4); Say (!($r | ? { $_ -like '青山日历 *' })) 'and from the search' 'no 青山日历' ($r -join ' | ')
 Selected 'lyxc' '柳叶相册'; Key 0x0D; Started 'leaf.exe' 'a newly installed app: Enter'
}
Part 'after a restart' { Summon; Wipe; Start-Sleep 1; $script:was=@(Cards) -join ', '; Halt; Boot
 HomeIs $script:was 'the home page has the same order'; Say ($script:was -like '柳叶相册, *') 'the last started app was first' '柳叶相册 first' $script:was
 Key 0x27; Key 0x0D; Started 'leaf.exe' 'Right and Enter' }
Finish
Remove-Item $menu,$dir -Recurse -Force -ea 0; if($hasD){ Remove-Item "${d}绿色软件" -Recurse -Force -ea 0 }
