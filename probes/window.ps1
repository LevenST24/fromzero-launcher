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
# The window: the hotkey pressed fast, over other windows; who has the keyboard afterwards; clicks outside; Alt+F4, Alt+Tab, Win+D; a second start; the tray menu.
Clean
$dir='C:\fzwin'; [void][IO.Directory]::CreateDirectory($dir)
# A window behind the launcher with a text box; what is typed there goes into <title>.txt.
[IO.File]::WriteAllText("$dir\behind.cs",@'
using System; using System.Drawing; using System.IO; using System.Windows.Forms;
class P { [STAThread] static void Main(string[] a){ var f=new Form(); f.Text=a[0]; f.StartPosition=FormStartPosition.Manual; f.Location=new Point(0,0); f.Size=new Size(320,260);
 var b=new TextBox(); b.Multiline=true; b.Dock=DockStyle.Fill; f.Controls.Add(b);
 b.TextChanged+=delegate { try{ File.WriteAllText(@"C:\fzwin\"+a[0]+".txt",b.Text); }catch(IOException){} };
 if(a.Length>1){ f.FormBorderStyle=FormBorderStyle.None; f.Bounds=Screen.PrimaryScreen.Bounds; f.TopMost=true; f.BackColor=Color.Black; }
 f.Shown+=delegate { f.Activate(); b.Focus(); }; Application.Run(f); } }
'@)
& "$env:WINDIR\Microsoft.NET\Framework64\v4.0.30319\csc.exe" /nologo /target:winexe /r:System.Windows.Forms.dll /r:System.Drawing.dll "/out:$dir\behind.exe" "$dir\behind.cs"
Boot
function Behind($zTitle,$zFull){ $zArgs=@($zTitle)+@(if($zFull){ 'full' }); $script:back=Start-Process "$dir\behind.exe" -ArgumentList $zArgs -PassThru
 [void](Until { $script:back.Refresh(); $script:back.MainWindowHandle -ne 0 } 8); $script:bw=$script:back.MainWindowHandle; Front }
function Front { if(IsUp){ Away }; if([N.V]::IsIconic($script:bw)){ [void][N.V]::ShowWindow($script:bw,9); Start-Sleep -m 500 }; if([N.U]::GetForegroundWindow() -ne $script:bw){ $zR=[N.U+R]::new(); [void][N.U]::GetWindowRect($script:bw,[ref]$zR); Click ($zR.L+60) ($zR.T+100); [void](Until { [N.U]::GetForegroundWindow() -eq $script:bw } 3) } }   # hidden launcher, the other window in use
function BackText { $zFile="$dir\$([N.V]::Title($script:bw)).txt"; if(Test-Path $zFile){ [IO.File]::ReadAllText($zFile) }else{ '' } }
function InFront { "'$([N.V]::Title([N.U]::GetForegroundWindow()))' $([N.V]::Class([N.U]::GetForegroundWindow()))" }
function Raw($zKey,$zUp){ [N.U]::keybd_event([byte]$zKey,[byte][N.U]::MapVirtualKeyW($zKey,0),$(if($zUp){2}else{0}),[UIntPtr]::Zero) }
function Tap($zTimes,$zGap){ Raw 0x11; Raw 0x12; foreach($zAt in 1..$zTimes){ Raw 0x20; Start-Sleep -m 15; Raw 0x20 $true; if($zAt -lt $zTimes){ Start-Sleep -m $zGap } }; Raw 0x12 $true; Raw 0x11 $true }   # the hotkey with no pauses of its own
function Returns($zHow){ Check "$zHow hides it and gives the keyboard back" "front: 'fz_behind'" { !(IsUp) -and [N.U]::GetForegroundWindow() -eq $script:bw } { Vis; "front: $(InFront)" } 4
 $zLen=(BackText).Length; Chars 'k'; Start-Sleep -m 400; Say ((BackText).Length -eq $zLen+1) "   and typing goes on there after $zHow" 'one letter more in the other window' "$((BackText).Length-$zLen) more, front: $(InFront)" }

Part 'back to the window before' { Away; Behind 'fz_behind'
 Tap 1; Check 'the hotkey opens it over another window' 'visible, in front' { IsOpen } { Vis } 4; Start-Sleep -m 500; Key 0x1B; Returns 'Esc'
 Tap 1; [void](Until { IsOpen } 4); Start-Sleep -m 500; Tap 1; Returns 'the hotkey'
 Tap 1; [void](Until { IsOpen } 4); Start-Sleep -m 500; if(IsOpen){ Combo 0x12,0x73 }; Returns 'Alt+F4'; Say (!$p.HasExited) 'Alt+F4 does not end the launcher' 'running' 'ended'
 Tap 1; [void](Until { IsOpen } 4); Start-Sleep -m 500; Click 60 100; Returns 'a click on another window'
}
Part 'typing right after the hotkey' {
 foreach($wait in 0,30,80){ $bad=@(); foreach($round in 1..4){ Front; Start-Sleep -m 500; $was=(BackText).Length
   Tap 1; if($wait){ Start-Sleep -m $wait }; foreach($c in 'notepad'.ToCharArray()){ $k=[int][char]::ToUpper($c); Raw $k; Start-Sleep -m 10; Raw $k $true; Start-Sleep -m 30 }
   Start-Sleep -m 900; $got=Box; if($got -ne 'notepad'){ $bad+="'$got' ($((BackText).Length-$was) in the other window)" }; Away }
  Say (!$bad) "typing $wait ms after the hotkey, 7 letters, 4 times" "'notepad' each time" "$($bad.Count) times wrong: $($bad -join ', ')" }
 Front; Tap 1; [void](Until { IsOpen } 4); Start-Sleep -m 400; Chars 'zz'; Away; Front; Tap 1; [void](Until { IsOpen } 4); Start-Sleep -m 400; Chars 'cal'; Check 'typing replaces the search from last time' 'cal' { (Box) -eq 'cal' } { Box } 3
}
Part 'the hotkey pressed fast' {
 foreach($try in @(2,60),@(3,60),@(2,150),@(3,150),@(3,300),@(8,40),@(7,100)){ $n,$gap=$try; Away; Front; Start-Sleep -m 500; Tap $n $gap; Start-Sleep -m 1500
  Say ((IsUp) -eq (IsOpen)) "$n times, $gap ms apart: not left on the screen without the keyboard" 'hidden, or open and in front' "$(Vis), front: $(InFront)"
  Say ((IsUp) -eq ($n%2 -eq 1)) "$n times, $gap ms apart: ends $(if($n%2){ 'open' }else{ 'hidden' })" "$(if($n%2){ 'open' }else{ 'hidden' })" (Vis) }
 Away; Summon; Wipe; Chars 'abc'; Check 'after all that it takes text' 'abc' { (Box) -eq 'abc' } { Box } 3; Wipe
}
Part 'left again at once' {
 foreach($ms in 60,150,250){ Front; Start-Sleep -m 400; [void][N.U]::SetCursorPos(60,100); Start-Sleep -m 100; Tap 1; Start-Sleep -m $ms; [N.U]::mouse_event(2,0,0,0,[UIntPtr]::Zero); Start-Sleep -m 20; [N.U]::mouse_event(4,0,0,0,[UIntPtr]::Zero); Start-Sleep 2
  Say ((IsUp) -eq (IsOpen)) "a click elsewhere $ms ms after the hotkey" 'hidden, or open and in front' "$(Vis), front: $(InFront)"; Away }
}
Part 'Alt+Tab and Win+D' {
 Front; Summon; K 0x12 $false; K 0x09 $false; K 0x09 $true; Start-Sleep -m 400; K 0x12 $true; Start-Sleep 2
 Say (!(IsUp)) 'Alt+Tab away from the launcher hides it' 'hidden' "$(Vis), front: $(InFront)"; Note "in front after Alt+Tab: $(InFront)"
 Away; Front; Summon; $r=[N.U+R]::new(); [void][N.U]::GetWindowRect($h,[ref]$r); $bar=[N.V]::Tops() | ? { [N.V]::Class($_) -eq 'Shell_TrayWnd' } | select -First 1
 $names=@(Names 'Button' ($E::FromHandle($bar))); Say (!($names -match 'FromZero Launcher($| - )')) 'no button of its own on the taskbar while it is open' 'none' (($names -match 'FromZero') -join ', ')
 K 0x5B $false; K 0x44 $false; K 0x44 $true; K 0x5B $true; Start-Sleep 2; Say (!(IsUp) -or (IsOpen)) 'Win+D while it is open' 'hidden' "$(Vis), front: $(InFront)"; Note "after Win+D: $(Vis), minimized=$([N.V]::IsIconic($h))"
 if(IsUp){ Away }; Tap 1; Check 'the hotkey works on the bare desktop' 'visible, in front, not minimized' { (IsOpen) -and ![N.V]::IsIconic($h) } { Vis; "minimized=$([N.V]::IsIconic($h)), front: $(InFront)" } 5
 Click 960 660; Check 'a click on the desktop hides it' 'hidden' { !(IsUp) } { Vis; "front: $(InFront)" } 4
 K 0x5B $false; K 0x44 $false; K 0x44 $true; K 0x5B $true; Start-Sleep 1 }
Part 'a full-screen window on top' { $first=$script:back; $firstWin=$script:bw; Behind 'fz_full' $true; Tap 1; Check 'the hotkey opens it over a full-screen, topmost window' 'visible, in front' { IsOpen } { Vis; "front: $(InFront)" } 4
 $r=[N.U+R]::new(); [void][N.U]::GetWindowRect($h,[ref]$r); $at=[N.V]::At(($r.L+$r.Rt)/2,($r.T+$r.B)/2); Say ($at -eq $h) 'and it lies on top' 'the launcher in the middle' "'$([N.V]::Title($at))'"
 Chars 'abc'; Check 'and takes the text' 'abc' { (Box) -like '*abc' } { Box } 3; Key 0x1B; Check 'Esc gives the full screen back' "'fz_full'" { !(IsUp) -and [N.U]::GetForegroundWindow() -eq $script:bw } { Vis; InFront } 4
 Stop-Process -Id $script:back.Id -Force; $script:back=$first; $script:bw=$firstWin; Start-Sleep 1 }
Part 'started a second time' { Away; Front; $exe=(Get-Process -Id $p.Id).Path; $two=Start-Process $exe -PassThru
 Check 'the second start opens the one that runs' 'visible, in front' { IsOpen } { Vis; "front: $(InFront)" } 8; Check 'and ends itself' 'one process' { $two.HasExited -and @(Get-Process fromzero-launcher).Count -eq 1 } { "$(@(Get-Process fromzero-launcher).Count) processes" } 8
 $two=Start-Process $exe -PassThru; Start-Sleep 3; Say (IsOpen) 'started again while it is open, it stays open' 'visible, in front' (Vis); Away }
Part 'the tray icon' {
 # Its button is in the taskbar or in the flyout of hidden icons. If neither can be reached here, its window gets the messages that Windows would send.
 function Icon { foreach($zWin in [N.V]::Tops()){ if([N.V]::Class($zWin) -match '^(Shell_TrayWnd|TopLevelWindowForXamlOverflowXamlIsland|NotifyIconOverflowWindow)$' -and [N.U]::IsWindowVisible($zWin)){ $zGot=All 'Button' ($E::FromHandle($zWin)) | ? { $_.Cached.Name -like 'FromZero Launcher*' -and $_.Cached.BoundingRectangle.Width -gt 4 } | select -First 1; if($zGot){ return $zGot } } } }
 function Tray($zRight){ $zIcon=Icon
  if(!$zIcon){ $zMore=All 'Button' ($E::FromHandle($bar)) | ? { $_.Cached.Name -match 'hidden icons|隐藏的图标' } | select -First 1; if($zMore){ ClickOn $zMore; [void](Until { Icon } 3); $zIcon=Icon } }
  if($zIcon){ $script:way='mouse'; $zR=$zIcon.Cached.BoundingRectangle; [void][N.U]::SetCursorPos([int]($zR.X+$zR.Width/2),[int]($zR.Y+$zR.Height/2)); Start-Sleep -m 300; $zD,$zU=$(if($zRight){ 8,16 }else{ 2,4 }); [N.U]::mouse_event($zD,0,0,0,[UIntPtr]::Zero); Start-Sleep -m 60; [N.U]::mouse_event($zU,0,0,0,[UIntPtr]::Zero) }
  else{ $script:way='message'; [void][N.U]::SetCursorPos(500,500); $zWin=[N.V]::Tops() | ? { [N.V]::Class($_) -eq 'tray_icon_app' -and [N.V]::Owner($_) -eq $p.Id } | select -First 1; foreach($zMsg in $(if($zRight){ 0x204,0x205 }else{ 0x201,0x202 })){ [void][N.V]::PostMessageW($zWin,6002,[IntPtr]::Zero,[IntPtr]$zMsg); Start-Sleep -m 60 } } }
 function MenuWin { [N.V]::Tops() | ? { [N.V]::Class($_) -eq '#32768' -and [N.U]::IsWindowVisible($_) -and [N.V]::Owner($_) -eq $p.Id } | select -First 1 }
 Add-Type -Name M -Namespace N -MemberDefinition '[DllImport("user32.dll")] public static extern IntPtr SendMessageW(IntPtr h,uint m,IntPtr w,IntPtr l); [DllImport("user32.dll")] public static extern int GetMenuItemCount(IntPtr m); [DllImport("user32.dll",CharSet=CharSet.Unicode)] public static extern int GetMenuStringW(IntPtr m,uint i,System.Text.StringBuilder s,int n,uint f);'
 function Entries { $zWin=MenuWin; if(!$zWin){ return @() }; $zMenu=[N.M]::SendMessageW($zWin,0x1E1,[IntPtr]::Zero,[IntPtr]::Zero); for($zI=0;$zI -lt [N.M]::GetMenuItemCount($zMenu);$zI++){ $zText=[Text.StringBuilder]::new(200); [void][N.M]::GetMenuStringW($zMenu,$zI,$zText,200,0x400); if("$zText"){ "$zText" } } }
 function MenuClick($zName){ $zAt=[array]::IndexOf(@(Entries),$zName); if($zAt -lt 0){ throw "no entry $zName" }; 0..$zAt | % { Key 0x28; Start-Sleep -m 100 }; Key 0x0D }
 $bar=[N.V]::Tops() | ? { [N.V]::Class($_) -eq 'Shell_TrayWnd' } | select -First 1
 Away; Front; Start-Sleep -m 700; Tray $false; Check 'a click on the tray icon opens it' 'visible, in front' { IsOpen } { Vis; "front: $(InFront)" } 5; Note "tray icon reached by $script:way"; Away
 Tray $true; Check 'a right click shows the menu' 'two entries' { @(Entries).Count -eq 2 } { "menu window: $(MenuWin)" } 5
 $names=@(Entries) -join ', '; Say ($names -eq '呼出启动器, 退出 FromZero Launcher') 'its entries' '呼出启动器, 退出 FromZero Launcher' $names
 MenuClick '呼出启动器'; Check '呼出启动器 opens it' 'visible, in front' { IsOpen } { Vis; "front: $(InFront)" } 5; Away
 Tray $true; [void](Until { MenuWin } 5); Key 0x1B; Start-Sleep 1; Say (!(MenuWin) -and !(IsUp)) 'Esc closes the menu and nothing opens' 'no menu, hidden' "menu $(MenuWin), $(Vis)"
 Tray $true; [void](Until { MenuWin } 5); Start-Sleep 1; MenuClick '退出 FromZero Launcher'; Check '退出 ends the launcher' 'no process' { $p.Refresh(); $p.HasExited } { 'still running' } 10; $script:ended=$p.HasExited
}
if($p.HasExited){ Part 'after 退出' { Combo $script:hot; Start-Sleep 1; Say (!(Get-Process fromzero-launcher -ea 0)) 'nothing of it is left' 'no process' 'a process'; Boot; $script:ended=$false; Say (IsOpen) 'it starts again' 'visible, in front' (Vis) } }
Finish
Get-Process behind -ea 0 | ? { $_.Path -like "$dir\*" } | Stop-Process -Force; Start-Sleep 1; Remove-Item $dir -Recurse -Force -ea 0
