# A real Chinese input method (Microsoft Pinyin) in the launcher: installs it, proves in a plain text box of
# its own that it is up, then types into the launcher with real keys and prints what happened.
# Needs a job of about 45 minutes (the language can take long). Pictures go to shots/.
#  - "CONTROL ..." lines are the plain text box: what the input method itself does on this machine.
#  - Lines after "events:" are what the page heard: kd=keydown(key,code), cs/cu/ce=composition start/update/end,
#    in=input, *=the event says isComposing, ipc:x=the page asked the program for x.
#  - If the input method cannot be brought up, it says INPUT METHOD NOT UP and types nothing real.
param([int]$InstallMinutes=25)
. "$PSScriptRoot/probe-lib.ps1"
[Console]::OutputEncoding=[Text.Encoding]::UTF8
Add-Type -AssemblyName System.Drawing
New-Item -ItemType Directory -Force shots | Out-Null
Add-Type -IgnoreWarnings -TypeDefinition @'
using System; using System.Collections.Generic; using System.Runtime.InteropServices; using System.Text; using System.Threading;
public static class Ime {
 [StructLayout(LayoutKind.Explicit, Size=40)] public struct INPUT { [FieldOffset(0)] public uint type; [FieldOffset(8)] public ushort vk; [FieldOffset(10)] public ushort scan; [FieldOffset(12)] public uint flags; [FieldOffset(16)] public uint time; [FieldOffset(24)] public IntPtr extra; }
 [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
 [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
 [StructLayout(LayoutKind.Sequential)] public struct GUI { public int size; public uint flags; public IntPtr active, focus, capture, menu, move, caret; public RECT rc; }
 [DllImport("user32.dll", SetLastError=true)] static extern uint SendInput(uint n, INPUT[] p, int size);
 [DllImport("user32.dll")] static extern uint MapVirtualKeyW(uint code, uint type);
 [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern short VkKeyScanW(char c);
 [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindowExW(IntPtr parent, IntPtr after, string cls, string name);
 [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetClassNameW(IntPtr w, StringBuilder s, int n);
 [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr w);
 [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr w, out RECT r);
 [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr w, out uint pid);
 [DllImport("user32.dll")] static extern IntPtr GetKeyboardLayout(uint thread);
 [DllImport("user32.dll")] static extern bool GetGUIThreadInfo(uint thread, ref GUI g);
 [DllImport("user32.dll")] static extern IntPtr WindowFromPoint(POINT p);
 [DllImport("user32.dll")] static extern IntPtr GetAncestor(IntPtr w, uint f);
 [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr w);
 [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern IntPtr SendMessageTimeoutW(IntPtr w, uint m, IntPtr a, StringBuilder b, uint f, uint ms, out IntPtr r);
 [DllImport("user32.dll", CharSet=CharSet.Unicode, EntryPoint="SendMessageTimeoutW")] static extern IntPtr SendNumber(IntPtr w, uint m, IntPtr a, IntPtr b, uint f, uint ms, out IntPtr r);
 [DllImport("imm32.dll")] static extern IntPtr ImmGetDefaultIMEWnd(IntPtr w);
 [DllImport("dwmapi.dll")] static extern int DwmGetWindowAttribute(IntPtr w, int a, out int v, int size);
 public static string Error = "";
 static INPUT Key(int vk, bool up) { INPUT i = new INPUT(); i.type = 1; i.vk = (ushort)vk; i.scan = (ushort)MapVirtualKeyW((uint)vk, 0); i.flags = (up ? 2u : 0u) | (((vk >= 0x21 && vk <= 0x2E) || vk == 0x5B) ? 1u : 0u); return i; }
 static void Send(List<INPUT> l) { if (l.Count == 0) return; uint n = SendInput((uint)l.Count, l.ToArray(), Marshal.SizeOf(typeof(INPUT))); if (n != l.Count) Error = "SendInput sent " + n + " of " + l.Count + ", error " + Marshal.GetLastWin32Error(); }
 static void Put(List<INPUT> l, char c) {
  int s = c == ' ' ? 0x20 : c == '\n' ? 0x0D : c == '\b' ? 0x08 : VkKeyScanW(c); int vk = s & 0xFF; bool shift = (s & 0x100) != 0;
  if (shift) l.Add(Key(0x10, false)); l.Add(Key(vk, false)); l.Add(Key(vk, true)); if (shift) l.Add(Key(0x10, true)); }
 // gap 0: all in one go, as fast as Windows takes them.
 public static void Type(string s, int gap) { List<INPUT> l = new List<INPUT>(); foreach (char c in s) { Put(l, c); if (gap > 0) { Send(l); l.Clear(); Thread.Sleep(gap); } } Send(l); }
 public static void Press(int vk, bool ctrl, bool alt, bool shift, bool win) { List<INPUT> l = new List<INPUT>();
  int[] mods = { ctrl ? 0x11 : 0, alt ? 0x12 : 0, shift ? 0x10 : 0, win ? 0x5B : 0 };
  foreach (int m in mods) if (m != 0) l.Add(Key(m, false)); if (l.Count > 0) { Send(l); l.Clear(); Thread.Sleep(30); }
  l.Add(Key(vk, false)); Send(l); l.Clear(); Thread.Sleep(30); l.Add(Key(vk, true)); Array.Reverse(mods); foreach (int m in mods) if (m != 0) l.Add(Key(m, true)); Send(l); }
 public static void Summon(int gap, string s, int each) { List<INPUT> l = new List<INPUT>();
  l.Add(Key(0x11, false)); l.Add(Key(0x12, false)); l.Add(Key(0x20, false)); l.Add(Key(0x20, true)); l.Add(Key(0x12, true)); l.Add(Key(0x11, true)); Send(l);
  if (gap > 0) Thread.Sleep(gap); Type(s, each); }
 static string Class(IntPtr w) { StringBuilder b = new StringBuilder(200); GetClassNameW(w, b, 200); return b.ToString(); }
 static string Proc(IntPtr w) { uint pid; GetWindowThreadProcessId(w, out pid); try { return System.Diagnostics.Process.GetProcessById((int)pid).ProcessName; } catch { return "?"; } }
 public static string At(int x, int y) { POINT p; p.X = x; p.Y = y; IntPtr w = GetAncestor(WindowFromPoint(p), 2); return Proc(w) + "/" + Class(w); }
 public static List<string> Tops() { List<string> all = new List<string>(); IntPtr w = IntPtr.Zero;
  for (int i = 0; i < 2000; i++) { w = FindWindowExW(IntPtr.Zero, w, null, null); if (w == IntPtr.Zero) break; if (!IsWindowVisible(w)) continue; int cloaked = 0; DwmGetWindowAttribute(w, 14, out cloaked, 4); if (cloaked != 0) continue; RECT r; GetWindowRect(w, out r); if (r.R - r.L < 5 || r.B - r.T < 5) continue; all.Add(Proc(w) + "/" + Class(w) + " " + r.L + "," + r.T + " to " + r.R + "," + r.B); } return all; }
 // What the window with the keyboard says of its input method: open, and conversion mode (bit 1 = Chinese).
 public static string Mode() { GUI g = new GUI(); g.size = Marshal.SizeOf(typeof(GUI)); if (!GetGUIThreadInfo(0, ref g)) return "no thread in front"; IntPtr f = g.focus != IntPtr.Zero ? g.focus : g.active; uint pid; uint t = GetWindowThreadProcessId(f, out pid); IntPtr ime = ImmGetDefaultIMEWnd(f), open, conv; SendNumber(ime, 0x283, (IntPtr)5, IntPtr.Zero, 2, 1000, out open); SendNumber(ime, 0x283, (IntPtr)1, IntPtr.Zero, 2, 1000, out conv); return "keyboard in " + Proc(f) + "/" + Class(f) + ", layout " + GetKeyboardLayout(t).ToString("x") + ", open " + open + ", conversion 0x" + ((long)conv).ToString("x"); }
 public static bool Chinese() { GUI g = new GUI(); g.size = Marshal.SizeOf(typeof(GUI)); if (!GetGUIThreadInfo(0, ref g)) return false; IntPtr f = g.focus != IntPtr.Zero ? g.focus : g.active; IntPtr ime = ImmGetDefaultIMEWnd(f), open, conv; SendNumber(ime, 0x283, (IntPtr)5, IntPtr.Zero, 2, 1000, out open); SendNumber(ime, 0x283, (IntPtr)1, IntPtr.Zero, 2, 1000, out conv); return open != IntPtr.Zero && ((long)conv & 1) != 0; }
 public static string Text(IntPtr edit) { StringBuilder b = new StringBuilder(2000); IntPtr r; SendMessageTimeoutW(edit, 0x0D, (IntPtr)2000, b, 2, 2000, out r); return b.ToString(); }
 public static void Clear(IntPtr edit) { IntPtr r; SendMessageTimeoutW(edit, 0x0C, IntPtr.Zero, new StringBuilder(""), 2, 2000, out r); }
}
// The text services framework: which input methods Windows knows, and switching to one.
[StructLayout(LayoutKind.Sequential)] public struct PROFILE { public uint type; public ushort lang; public Guid clsid, profile, cat; public IntPtr sub; public uint caps; public IntPtr hkl; public uint flags; }
[ComImport, Guid("71C6E74D-0F28-11D8-A82A-00065B84435C"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)] public interface IEnumProfiles { void Clone(); [PreserveSig] int Next(uint n, out PROFILE p, out uint got); void Reset(); void Skip(); }
[ComImport, Guid("71C6E74C-0F28-11D8-A82A-00065B84435C"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)] public interface IProfiles {
 [PreserveSig] int ActivateProfile(uint type, ushort lang, ref Guid clsid, ref Guid profile, IntPtr hkl, uint flags); void Deactivate(); void GetProfile();
 [PreserveSig] int EnumProfiles(ushort lang, out IEnumProfiles e); void Release(); void Register(); void Unregister(); [PreserveSig] int GetActiveProfile(ref Guid cat, out PROFILE p); }
public static class Tsf {
 static Guid Pinyin = new Guid("81D4E9C9-1D3B-41BC-9E6C-4B40BF79E35E"), Profile = new Guid("FA550B04-5AD7-411F-A5AC-CA038EC515D7");
 static IProfiles Get() { return (IProfiles)Activator.CreateInstance(System.Type.GetTypeFromCLSID(new Guid("33C53A50-F456-4884-B049-85FD643ECFED"))); }
 public static string Activate() { return "0x" + Get().ActivateProfile(1, 0x804, ref Pinyin, ref Profile, IntPtr.Zero, 0x20000000 | 1).ToString("x"); }
 public static List<string> Known() { List<string> l = new List<string>(); IEnumProfiles e; int hr = Get().EnumProfiles(0x804, out e); if (hr != 0 || e == null) { l.Add("EnumProfiles 0x" + hr.ToString("x")); return l; } PROFILE p; uint got; while (e.Next(1, out p, out got) == 0 && got == 1) l.Add("lang " + p.lang.ToString("x4") + " " + p.clsid + " " + p.profile + " flags " + p.flags + (p.clsid == Pinyin ? " = Microsoft Pinyin" : "")); return l; }
 public static string Active() { Guid cat = new Guid("34745C63-B2F0-4784-8B67-5E12C8701A31"); PROFILE p; int hr = Get().GetActiveProfile(ref cat, out p); return hr != 0 ? "GetActiveProfile 0x" + hr.ToString("x") : "lang " + p.lang.ToString("x4") + (p.clsid == Pinyin ? " Microsoft Pinyin" : " " + p.clsid); }
}
'@
if(-not ('Ime' -as [type]) -or -not ('Tsf' -as [type])){ 'PROBE BROKEN: its C# part did not compile; nothing was tested'; return }

# ---------- the page, over WebView2's own debugging port ----------
$script:ws=$null; $script:n=0
function Cdp($method,$params=@{}){
 if(!$script:ws){ return $null }
 try {
  $script:n++; $id=$script:n
  $bytes=[Text.Encoding]::UTF8.GetBytes((ConvertTo-Json @{id=$id;method=$method;params=$params} -Compress -Depth 8))
  $late=[Threading.CancellationTokenSource]::new(15000)
  [void]$script:ws.SendAsync([ArraySegment[byte]]::new($bytes),[Net.WebSockets.WebSocketMessageType]::Text,$true,$late.Token).GetAwaiter().GetResult()
  $buffer=[byte[]]::new(262144)
  while($true){
   $all=[IO.MemoryStream]::new()
   do { $r=$script:ws.ReceiveAsync([ArraySegment[byte]]::new($buffer),$late.Token).GetAwaiter().GetResult(); $all.Write($buffer,0,$r.Count) } until($r.EndOfMessage)
   $m=[Text.Encoding]::UTF8.GetString($all.ToArray()) | ConvertFrom-Json
   if($m.id -eq $id){ return $m }
  }
 } catch { Write-Host "   (lost the debugging port: $($_.Exception.Message))"; $script:ws=$null }
}
function Js($code){ $m=Cdp 'Runtime.evaluate' @{expression=$code;returnByValue=$true;awaitPromise=$true}; if($m.result.exceptionDetails){ "js error: $($m.result.exceptionDetails.exception.description)" } else { $m.result.result.value } }
$listen=@'
(async()=>{
 window.__st=(await import('/js/state.js')).state; window.__log=[];
 const put=(s)=>{ if(__log.length<400) __log.push(s); };
 const where=(t)=>t===window?'window':t===document?'document':(t.id||t.tagName||'?');
 for(const t of ['keydown','compositionstart','compositionupdate','compositionend','input','focus','blur']) window.addEventListener(t,(e)=>{
  const c=e.isComposing?'*':'';
  if(t==='keydown') put('kd('+e.key+','+e.code+')'+c);
  else if(t==='input') put('in'+c+'<'+(e.data??e.inputType)+'>');
  else if(t==='focus'||t==='blur') put(t+':'+where(e.target));
  else put({compositionstart:'cs',compositionupdate:'cu',compositionend:'ce'}[t]+'<'+e.data+'>');
 },{capture:true,passive:true});
 performance.setResourceTimingBufferSize(100000);
 new PerformanceObserver((l)=>{ for(const x of l.getEntries()){ const m=/ipc\.localhost\/([^?]+)/.exec(x.name); if(m&&/search|list_dir|cancel|open|launch|hide|preview/.test(decodeURIComponent(m[1]))) put('ipc:'+decodeURIComponent(m[1])); } }).observe({type:'resource'});
 return 'listening';
})()
'@
$look=@'
(()=>{ const i=document.getElementById('search-input'), rows=[...document.querySelectorAll('.result-item')], k=rows.findIndex(r=>r.classList.contains('selected'));
 const set=document.getElementById('settings-overlay').classList.contains('active');
 return "box '"+i.value+"' caret "+i.selectionStart+'-'+i.selectionEnd+' composing='+window.__st?.isComposing+' pageFocus='+document.hasFocus()+' keyboardIn='+(document.activeElement.id||document.activeElement.className||document.activeElement.tagName)+(set?' SETTINGS OPEN':'')+' preview='+document.getElementById('preview-panel').classList.contains('active')+' | rows '+rows.length+' selected '+k+': '+rows.slice(0,4).map(r=>r.querySelector('.result-title').textContent).join(' / '); })()
'@
function Open($debug){
 $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=$(if($debug){'--remote-debugging-port=9333'}else{$null})
 $script:ws=$null; Launch
 "launcher started: $(Vis)"
 if(!$debug){ return }
 foreach($i in 1..10){
  try {
   $page=Invoke-RestMethod 'http://127.0.0.1:9333/json' -TimeoutSec 3 | ? { $_.type -eq 'page' } | select -First 1
   if($page){ $script:ws=[Net.WebSockets.ClientWebSocket]::new(); [void]$script:ws.ConnectAsync([Uri]$page.webSocketDebuggerUrl,[Threading.CancellationToken]::None).GetAwaiter().GetResult(); break }
  } catch { $script:ws=$null; $why=$_.Exception.Message }
  Start-Sleep 1
 }
 if($script:ws){ "debugging port: $(Js $listen)" } else { "NO DEBUGGING PORT ($why): only the box is read, over UI Automation, and there are no events" }
}
function Shut { if($script:ws){ try{ $script:ws.Dispose() }catch{}; $script:ws=$null }; Stop-Process -Id $p.Id -Force -ea 0; Start-Sleep 4; $script:p=$null }
function BoxText {
 if($script:ws){ return Js "document.getElementById('search-input').value" }
 foreach($w in $E::RootElement.FindAll('Children',$FzAll)){ if($w.Current.ProcessId -eq $p.Id){ $isEdit=[Windows.Automation.PropertyCondition]::new($E::AutomationIdProperty,'search-input'); $box=$w.FindFirst('Descendants',$isEdit); $v=$null; if($box -and $box.TryGetCurrentPattern([Windows.Automation.ValuePattern]::Pattern,[ref]$v)){ return $v.Current.Value } } }
 '(box not found)' }
function Say($what,$wait=600){ Start-Sleep -m $wait; if([Ime]::Error){ "   !! $([Ime]::Error)"; [Ime]::Error='' }
 if($script:ws){ "[$what] $(Vis) $(Js $look)"; $e=Js "__log.splice(0).join(' ')"; if($e){ "   events: $($e.Substring(0,[Math]::Min(900,$e.Length)))" } } else { "[$what] $(Vis) box '$(BoxText)'" } }
function P($vk,[switch]$ctrl,[switch]$alt,[switch]$shift,[switch]$win){ [Ime]::Press($vk,[bool]$ctrl,[bool]$alt,[bool]$shift,[bool]$win); Start-Sleep -m 250 }
function T($s,$gap=40){ [Ime]::Type($s,$gap); Start-Sleep -m 250 }
$Esc=0x1B; $Enter=0x0D; $Down=0x28; $Back=8; $ShiftKey=0x10
function Front { $front=[N.U]::GetForegroundWindow() -eq $h -and [N.U]::IsWindowVisible($h); if(!$front){ [Ime]::Summon(0,'',0); Start-Sleep -m 900 } }
# An empty box, no composition, the launcher in front, Chinese mode.
function Fresh([switch]$english){ Front
 if($script:ws){ foreach($i in 1..3){ if((Js 'window.__st?.isComposing') -eq $true){ P $Esc } }; if((Js "document.getElementById('settings-overlay').classList.contains('active')") -eq $true){ P $Esc } }
 Front; P 0x41 -ctrl; P 0x2E; Start-Sleep -m 300
 if($script:up -and $script:told -and !$english -and ![Ime]::Chinese()){ P $ShiftKey; if(![Ime]::Chinese()){ "   (not in Chinese mode: $([Ime]::Mode()))" } }
 $left=BoxText; if($left){ "   (could not empty the box: '$left')" }
 if($script:ws){ [void](Js '__log.length=0') } }
function Paste($text){ Set-Clipboard -Value $text; P 0x56 -ctrl; Start-Sleep -m 900 }
function Part($name,[scriptblock]$do){ ''; "## $name"; try{ & $do }catch{ "   PART STOPPED: $($_.Exception.Message) at line $($_.InvocationInfo.ScriptLineNumber)" }; if($p -and $p.HasExited){ "   LAUNCHER ENDED, code $($p.ExitCode)" } }
function Shot($name){ try{ $s=[Windows.Forms.SystemInformation]::PrimaryMonitorSize; $b=[Drawing.Bitmap]::new($s.Width,$s.Height); $g=[Drawing.Graphics]::FromImage($b); $g.CopyFromScreen(0,0,0,0,$s); $b.Save("$PWD/shots/$name.png"); $g.Dispose(); $b.Dispose() }catch{ "   no picture: $($_.Exception.Message)" } }
# The list of candidates: which window, where, what it says, and whether it is in front there.
$script:before=@()
function Candidates($what){
 $now=[Ime]::Tops(); $new=@($now | ? { $script:before -notcontains $_ }); "   $what, new windows: $(if($new){$new -join '; '}else{'none'})"
 $found=$null
 foreach($w in $E::RootElement.FindAll('Children',$FzAll)){ try{
  $c=$w.Current; $name=(Get-Process -Id $c.ProcessId -ea 0).ProcessName
  if($name -match 'TextInputHost|ctfmon|InputApp|ChsIME' -or $c.ClassName -match 'IME|Candidate'){
   $items=@($w.FindAll('Descendants',$FzAll) | ? { $_.Current.Name -and $_.Current.BoundingRectangle.Width -gt 0 -and !$_.Current.IsOffscreen })
   $r=$c.BoundingRectangle; "   $what, $name/$($c.ClassName) at $r says: $(($items | select -First 9 | % { $_.Current.Name }) -join ' | ')"
   if($items.Count){ $found=@($items | ? { $_.Current.ControlType.ProgrammaticName -match 'ListItem' }); if(!$found.Count){ $found=$items } } } }catch{} }
 if($found){ $a=$found[0].Current.BoundingRectangle; "   $what, first item at $a; the window there is $([Ime]::At([int]($a.X+$a.Width/2),[int]($a.Y+$a.Height/2)))" }
 $script:items=$found }

# ---------- a plain text box to compare with ----------
@'
Add-Type -AssemblyName System.Windows.Forms
$f=[Windows.Forms.Form]::new(); $f.Text='fz-control'; $f.StartPosition='Manual'; $f.Location='0,0'; $f.Size='300,110'; $f.TopMost=$true
$t=[Windows.Forms.TextBox]::new(); $t.Location='10,10'; $t.Width=260; $f.Controls.Add($t); $f.Add_Shown({ $f.Activate(); $t.Focus() }); [Windows.Forms.Application]::Run($f)
'@ | Set-Content -Encoding utf8 "$PWD/fz-control.ps1"
function ControlOpen { $script:cp=Start-Process pwsh -PassThru -NoNewWindow -ArgumentList '-NoProfile','-STA','-File',"`"$PWD/fz-control.ps1`""
 foreach($i in 1..30){ Start-Sleep -m 500; $script:cf=[Ime]::FindWindowExW([IntPtr]::Zero,[IntPtr]::Zero,[NullString]::Value,'fz-control'); if($script:cf -ne [IntPtr]::Zero){ break } }
 $script:ce=[Ime]::FindWindowExW($script:cf,[IntPtr]::Zero,[NullString]::Value,[NullString]::Value); Start-Sleep 1 }
function ControlFront { Click 100 55; Start-Sleep -m 400; if([N.U]::GetForegroundWindow() -ne $script:cf){ [void][Ime]::SetForegroundWindow($script:cf); Start-Sleep -m 400 } }
function ControlSay($what,$keys,$after){ ControlFront; [Ime]::Clear($script:ce); if($script:up -and $script:told -and ![Ime]::Chinese()){ P $ShiftKey }; T $keys; if($after){ & $after }; Start-Sleep -m 500; "CONTROL ${what}: '$([Ime]::Text($script:ce))'" }

# ================= facts, and what can be known without the input method =================
$os=Get-CimInstance Win32_OperatingSystem; "$($os.Caption) $($os.Version), $env:PROCESSOR_ARCHITECTURE, user $env:USERNAME, session $((Get-Process -Id $PID).SessionId)"
$script:up=$false; $script:told=$false
New-Item -ItemType Directory -Force 'C:\fzime\文档','C:\fzime\我的' | Out-Null; Set-Content 'C:\fzime\文档\你好.txt' '第一行' -Encoding utf8; Set-Content 'C:\fzime\文档\再见.txt' '第二行' -Encoding utf8
$menu="$env:APPDATA\Microsoft\Windows\Start Menu\Programs"; $shell=New-Object -ComObject WScript.Shell
$l=$shell.CreateShortcut("$menu\fzime.lnk"); $l.TargetPath="$env:WINDIR\System32\cmd.exe"; $l.Arguments='/c echo x> C:\fzime\opened.txt'; $l.WindowStyle=7; $l.Save(); Move-Item -Force "$menu\fzime.lnk" "$menu\你好测试.lnk"
function Opened { Start-Sleep 3; $was=Test-Path 'C:\fzime\opened.txt'; Remove-Item 'C:\fzime\opened.txt' -ea 0; "   你好测试 was opened: $was" }

Part 'WITHOUT an input method: compositions made by the browser engine itself (its real code from there on)' {
 Open $true
 if(!$script:ws){ return }
 function Compose($text){ [void](Cdp 'Input.imeSetComposition' @{text=$text;selectionStart=$text.Length;selectionEnd=$text.Length}) }
 Fresh; Compose 'ni'; Compose "ni'hao"; Say 'composing'
 [void](Cdp 'Input.insertText' @{text='你好'}); Say 'committed'
 Fresh; Compose "ni'hao"; Start-Sleep -m 200; [void](Js '__log.length=0'); [Ime]::Summon(0,'',0); Say 'HIDDEN by the hotkey while composing (blur or ce first? is there a search while hidden? composing must be false)' 1500
 Start-Sleep 2; Say 'still hidden, 2 s later'
 [Ime]::Summon(0,'',0); Say 'summoned again'; T 'abc'; Say 'typed abc (must stand alone)'
 Fresh; Compose "ni'hao"; Start-Sleep -m 200; Click 5 5; Say 'left by a click elsewhere while composing' 1200; Front; Say 'summoned again'
 Fresh; Compose "ni'hao"; Say 'before the click'; $r=[N.U+R]::new(); [void][N.U]::GetWindowRect($h,[ref]$r); Click ([int](($r.L+$r.Rt)/2)) ($r.B-60); Say 'clicked in the launcher while composing'
}
Shut

# ================= bring up Microsoft Pinyin =================
$tip='0804:{81D4E9C9-1D3B-41BC-9E6C-4B40BF79E35E}{FA550B04-5AD7-411F-A5AC-CA038EC515D7}'
function Old($code,$minutes=2){ # In Windows PowerShell, with a limit: the language commands do not all work in PowerShell 7.
 $e=[Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes("`$ProgressPreference='SilentlyContinue'; [Console]::OutputEncoding=[Text.Encoding]::UTF8; "+$code)); $out="$PWD/old.txt"; $watch=[Diagnostics.Stopwatch]::StartNew()
 $q=Start-Process powershell.exe -PassThru -WindowStyle Hidden -RedirectStandardOutput $out -RedirectStandardError "$PWD/old-err.txt" -ArgumentList '-NoProfile','-ExecutionPolicy','Bypass','-EncodedCommand',$e
 $ended=$q.WaitForExit([int]($minutes*60000)); if(!$ended){ Stop-Process -Id $q.Id -Force -ea 0; Start-Sleep 1 }
 Get-Content $out -Encoding utf8 -ea 0 | ? { $_.Trim() } | select -First 25 | % { "   $_" }
 $wrong=(Get-Content "$PWD/old-err.txt" -Raw -ea 0) -replace '#< CLIXML','' -replace '<[^>]+>',' ' -replace '_x000D__x000A_',' '; if($wrong -and $wrong.Trim()){ "   error: $($wrong.Trim().Substring(0,[Math]::Min(500,$wrong.Trim().Length)))" }
 "   took $([Math]::Round($watch.Elapsed.TotalSeconds)) s$(if(!$ended){', STOPPED at the limit'})" }
function State($when){ "-- $when"
 Old "Get-WindowsCapability -Online -Name 'Language.*zh-CN*' | % { `$_.Name+' '+`$_.State }; 'languages: '+((Get-WinUserLanguageList | % { `$_.LanguageTag+' ['+(`$_.InputMethodTips -join ', ')+']' }) -join '; ')"
 "   CHS files: $((Get-ChildItem "$env:WINDIR\System32\InputMethod\CHS" -ea 0).Name -join ', ')"
 "   services: $((Get-Service wuauserv,TabletInputService,TextInputManagementService -ea 0 | % { "$($_.Name) $($_.Status)/$($_.StartType)" }) -join ', '); running: $((Get-Process ctfmon,TextInputHost,ChsIME -ea 0).ProcessName -join ', ')"
 try{ [Tsf]::Known() | % { "   known: $_" }; "   active for this program: $([Tsf]::Active())" }catch{ "   TSF: $($_.Exception.Message)" } }
function TurnOn {
 Old "`$l=New-WinUserLanguageList zh-Hans-CN; if(`$l[0].InputMethodTips -notcontains '$tip'){ `$l[0].InputMethodTips.Clear(); `$l[0].InputMethodTips.Add('$tip') }; `$l.Add('en-US'); Set-WinUserLanguageList `$l -Force; Set-WinDefaultInputMethodOverride -InputTip '$tip'"
 foreach($s in 'TabletInputService','TextInputManagementService'){ if(Get-Service $s -ea 0){ Set-Service $s -StartupType Manual -ea 0; Start-Service $s -ea 0 } }
 if(!(Get-Process ctfmon -ea 0)){ Start-Process "$env:WINDIR\System32\ctfmon.exe" -ea 0 }; Start-Sleep 3
 try{ "   switch to Microsoft Pinyin: $([Tsf]::Activate()) (0x0 = done)" }catch{ "   switch: $($_.Exception.Message)" }; Start-Sleep 1 }
# The proof: nihao and Space in a plain text box give Chinese.
function IsUp($when){ if($script:cp){ Stop-Process -Id $script:cp.Id -Force -ea 0 }; ControlOpen; if($script:cf -eq [IntPtr]::Zero){ "   CONTROL WINDOW MISSING"; return }
 foreach($try in 1..3){ ControlFront; [Ime]::Clear($script:ce); "   $when, try ${try}: $([Ime]::Mode())"; T 'nihao' 60; Start-Sleep -m 700; T ' '; Start-Sleep -m 900; $got=[Ime]::Text($script:ce); "   CONTROL nihao+Space gives '$got'"
  if($got -match '\p{IsCJKUnifiedIdeographs}'){ $script:up=$true; $script:told=[Ime]::Chinese(); if(!$script:told){ '   (its mode cannot be read here, so the probe never corrects it)' }; return }
  ControlFront; try{ [void][Tsf]::Activate() }catch{}; if($try -eq 2){ P $ShiftKey }; Start-Sleep 1 } }

Part 'the input method' {
 State 'at the start'
 '-- without installing anything (the files may be there)'; TurnOn; IsUp 'nothing installed'
 if($script:up){ 'It works from the files Windows brings along, but its dictionary is a separate part, which is installed all the same.' }
 Set-Service wuauserv -StartupType Manual -ea 0; Start-Service wuauserv -ea 0
 '-- Add-WindowsCapability Language.Basic (typing, with the dictionary)'
 Old "Add-WindowsCapability -Online -Name 'Language.Basic~~~zh-CN~0.0.1.0' | Out-String" $InstallMinutes
 $have=(Get-WindowsCapability -Online -Name 'Language.Basic~~~zh-CN~0.0.1.0' -ea 0).State; "   Language.Basic: $have"
 if("$have" -ne 'Installed'){ '-- Install-Language zh-CN'; Old 'Install-Language zh-CN | Out-String' $InstallMinutes }
 $script:up=$false; TurnOn; State 'after the installation'; IsUp 'installed'
 if(!$script:up){ '-- once more with Explorer and the input service started anew'; Stop-Process -Name ctfmon,TextInputHost,explorer -Force -ea 0; Start-Sleep 4; if(!(Get-Process explorer -ea 0)){ Start-Process explorer; Start-Sleep 4 }; TurnOn; IsUp 'restarted' }
}
''
if(!$script:up){ '=========================================================='; 'INPUT METHOD NOT UP: Microsoft Pinyin gave no Chinese in a plain text box. Nothing real was typed into the launcher; only the part WITHOUT an input method counts.'; '=========================================================='; if($script:cp){ Stop-Process -Id $script:cp.Id -Force -ea 0 }; return }
'=== MICROSOFT PINYIN IS UP: everything below is real ==='
Part 'what the input method does in a plain text box' {
 ControlSay 'nihao+Enter' "nihao`n"; ControlSay 'nihao+Esc' 'nihao' { P $Esc }; ControlSay 'nihao+Shift' 'nihao' { P $ShiftKey }; ControlSay 'nihao+Down+Down+Space' 'nihao' { P $Down; P $Down; T ' ' }
 ControlSay 'fast, two words' '' { [Ime]::Type('womenqudaxue shijieheping ',0); Start-Sleep 1 }; ControlSay 'punctuation ,./\;:<>?!()[]$^_~"' '' { T ',./\;:<>?!()[]$^_~"' } }

# ================= the launcher =================
Part 'pinyin and Space' {
 Open $true; Fresh; "   $([Ime]::Mode())"
 $script:before=[Ime]::Tops(); T 'nihao' 80; Say 'nihao typed: composing'; "   $([Ime]::Mode())"
 if($script:ws){ "   $(Rect); box on the page: $(Js "(()=>{const r=document.getElementById('search-input').getBoundingClientRect();return [r.left,r.top,r.right,r.bottom].map(Math.round)+' at scale '+devicePixelRatio})()")" }
 Candidates 'candidates'; Shot 'candidates'
 T ' '; Say 'Space (你好 expected)' 1000
 if((BoxText) -notmatch '\p{IsCJKUnifiedIdeographs}'){ 'THE LAUNCHER GOT NO CHINESE although the plain text box did: read the rest with that in mind' } }
Part 'Enter at once after Space opens the app' { Fresh; Remove-Item 'C:\fzime\opened.txt' -ea 0; T 'nihao' 60; Start-Sleep -m 300; [Ime]::Type(" `n",0); Opened; Say 'after it (hidden, box empty)' }
Part 'digit' { Fresh; $script:before=[Ime]::Tops(); T 'ceshi' 80; Start-Sleep -m 400; Candidates 'before 2'; T '2'; Say 'digit 2 (second candidate expected)' }
Part 'Enter commits the letters and opens nothing' { Fresh; T 'nihao' 60; Say 'composing'; P $Enter; Say 'first Enter (nihao expected, still open)' 1000; Opened }
Part 'Esc' { Fresh; T 'nihao' 60; P $Esc; Say 'first Esc (empty, still open)'; Paste 'zz'; T 'shijie' 60; P $Esc; Say 'Esc with text before (zz expected, still open)'; P $Esc; Say 'next Esc (hidden)'; Front }
Part 'arrows, paging and Backspace among candidates' {
 Fresh; Paste 'C:\fzime\文档\'; P $Down; Say 'list, second row chosen'; T 'shi' 80; P $Down; P $Down; Say 'composition, Down twice'; $script:before=@(); Candidates 'after Down'
 T '.'; Say 'period'; T ','; Say 'comma'; P 0x22; Say 'PageDown'; P 0x21; Say 'PageUp'; P 0x27; Say 'Right'; T "`b"; Say 'Backspace'; P $Esc; Say 'Esc (the list again)' 1200 }
Part 'Backspace in a folder' {
 Fresh; Paste 'C:\fzime\'; Say 'folder'; T 'wo' 60; Say 'wo'; T "`b"; Say 'one Backspace'; T "`b"; Say 'two (C:\fzime\ expected)' 1000; T "`b"; Say 'three (goes up to C:\)' 1000
 Fresh; Paste 'C:\fzime\'; T 'wo' 60; [Ime]::Type("`b`b`b",0); Say 'the three at once (C:\ or C:\fzime)' 1200
 Fresh; Paste 'C:\fzime\'; T 'wendang ' 60; Say '文档 chosen (one row)' 1200; P $Enter; Say 'Enter goes into it' 1200 }
Part 'a preview is open' {
 Fresh; Paste 'C:\fzime\文档\'; P $Down; Say 'preview' 1200; T 'zai' 80; Say 'composing beside it' 1200; T 'jian ' 80; Say 'committed' 1500
 if($script:ws){ $at=Js "(()=>{const r=document.getElementById('preview-content').getBoundingClientRect();return Math.round((r.left+r.width/2)*devicePixelRatio)+','+Math.round((r.top+Math.min(r.height-10,60))*devicePixelRatio)})()"; $x,$y=$at -split ',' | % { [int]$_ }; $r=[N.U+R]::new(); [void][N.U]::GetWindowRect($h,[ref]$r)
  Fresh; Paste 'C:\fzime\文档\'; P $Down; Start-Sleep 1; Click ($r.L+$x) ($r.T+$y); Say 'clicked into the preview'; "   $([Ime]::Mode())"; T 'nihao' 80; Say 'typed nihao (is the first letter part of the composition?)'; T ' '; Say 'Space' 1000
  P 9; Say 'Tab from the box'; Fresh; P 9; Say 'Tab, a button has the keyboard'; T 'nihao' 80; Say 'nihao typed on a button'; T ' '; Say 'Space' } }
Part 'summon and type at once: first letters' {
 foreach($gap in 0,20,50,100,200,400){ foreach($each in 0,40){ Fresh; Paste '旧'; if($script:ws){ [void](Js '__log.length=0') }; ControlFront; [Ime]::Clear($script:ce); Start-Sleep -m 700
  [Ime]::Summon($gap,'nihao',$each); Start-Sleep -m 900; $mid=BoxText; T ' '; Say "after $gap ms, $each ms between letters; before Space '$mid', 你好 expected; left behind in the other window '$([Ime]::Text($script:ce))'"; ControlFront; T ' '; [Ime]::Clear($script:ce) } }
 Fresh; ControlFront; Start-Sleep 40; [Ime]::Summon(0,'nihao',40); Start-Sleep -m 900; T ' '; Say "after 40 s away, 0 ms; left behind '$([Ime]::Text($script:ce))'" }
Part 'hidden in the middle of a composition' {
 Fresh; $script:before=[Ime]::Tops(); T 'nihao' 60; [Ime]::Summon(0,'',0); Say 'hotkey while composing' 1500; Candidates 'left on the screen'; Shot 'after-hide'; Start-Sleep 1
 [Ime]::Summon(0,'',0); Say 'summoned again (composing must be false)' 1000; "   $([Ime]::Mode())"; T 'shijie ' 60; Say 'shijie+Space (世界 alone expected)'
 Fresh; T 'nihao' 60; ControlFront; Say 'click elsewhere while composing' 1200; "   left in the other window: '$([Ime]::Text($script:ce))'"; Front; Say 'summoned again'; T 'shijie ' 60; Say 'shijie+Space'
 Fresh; T 'nihao' 60; P 0x73 -alt; Say 'Alt+F4 while composing' 1200; Front; Say 'summoned again' }
Part 'hotkey, five times, input method on' { Fresh; foreach($i in 1..5){ [Ime]::Summon(0,'',0); Start-Sleep -m 700; "   $(Vis)" }; Front; "   $([Ime]::Mode())"; T 'nihao ' 60; Say 'still Chinese?' }
Part 'Shift and Ctrl+Space' {
 Fresh; P $ShiftKey; "   $([Ime]::Mode())"; T 'hello ' 40; Say 'English after Shift (hello expected)'; P $ShiftKey; "   $([Ime]::Mode())"
 Fresh; T 'nihao' 60; P $ShiftKey; Say 'Shift while composing (nihao expected)' 1000; P $ShiftKey
 Fresh; P 0x20 -ctrl; "   after Ctrl+Space: $([Ime]::Mode())"; T 'hello' 40; Say 'hello'; P 0x20 -ctrl; "   and back: $([Ime]::Mode())"
 Fresh; T 'QQ' 60; Say 'capitals QQ'; P $Enter; Say 'and Enter' }
Part 'Chinese punctuation' {
 foreach($c in ',./\;:<>?!()[]$^_~"'.ToCharArray()){ Fresh; Paste 'ab'; T "$c"; Start-Sleep -m 200; "   after ab, key ${c} gives '$(BoxText)'" }
 Fresh; T '>' ; Say '> alone (commands expected)'; Fresh; T 'C'; T ':'; Say 'C and :'; T '\'; Say 'and \ (C:\ expected)' 1200
 Fresh; T "baidu`n" 60; T '.'; T "com`n" 60; Say 'baidu.com by Enter (address expected)' 1200
 Fresh; T "b`n"; T ' '; T 'tianqi ' 60; Say 'b 天气 (search expected)' 1200 }
Part 'fast typing' {
 foreach($gap in 0,5,15){ Fresh; [Ime]::Type('womenqudaxue shijieheping ',$gap); Say "two words, $gap ms between keys" 1800 }
 Fresh; [Ime]::Type('nihao shijie ',0); [Ime]::Type("`b`b",0); Say 'nihao shijie and two Backspaces (你好 expected)' 1500 }
Part 'mouse on a candidate' { Fresh; $script:before=[Ime]::Tops(); T 'ceshi' 80; Start-Sleep -m 500; Candidates 'list'; if($script:items -and $script:items.Count -gt 1){ $a=$script:items[1].Current.BoundingRectangle; Click ([int]($a.X+$a.Width/2)) ([int]($a.Y+$a.Height/2)); Say 'clicked the second one (still open, taken over)' 1200 }else{ '   nothing to click found' } }
Part 'settings' {
 Fresh; P 0xBC -ctrl; Start-Sleep -m 800; Say 'Ctrl+, opens the settings'
 if($script:ws){ [void](Js "document.getElementById('custom-dirs-input').focus()"); T 'nihao' 60; "   field: '$(Js "document.getElementById('custom-dirs-input').value")'"; P $Esc; Say 'Esc while composing (settings still open)'; "   field: '$(Js "document.getElementById('custom-dirs-input').value")'"
  T 'nihao ' 60; "   field after Space: '$(Js "document.getElementById('custom-dirs-input').value")'"; T ';'; "   and ; '$(Js "document.getElementById('custom-dirs-input').value")'"
  [void](Js "document.getElementById('record-btn').focus()"); [void](Js "document.getElementById('record-btn').click()"); Start-Sleep -m 300; P 0x4B -ctrl -shift; Say 'recorded Ctrl+Shift+K'; "   shown: '$(Js "document.getElementById('shortcut-display').textContent")'" }
 P $Esc; Say 'Esc (settings closed, nothing saved)'; T 'nihao ' 60; Say 'typing goes on in the box' }
Part 'panels of the input method' { Fresh; T 'nihao ' 60; P 0xBE -win; Say 'Win+. (emoji panel)' 2000; P $Esc; Say 'Esc' 1000; Front; P 0x20 -win; Say 'Win+Space (next language)' 1500; "   $([Ime]::Mode())"; P 0x20 -win; Start-Sleep 1; "   $([Ime]::Mode())" }
Part 'a second start, without the debugging port, to see that the port changed nothing' {
 Shut; try{ [void][Tsf]::Activate() }catch{}; Open $false; Fresh; T 'nihao ' 60; Look 'nihao+Space (你好 expected)'; Fresh; T 'nihao' 60; P $Enter; Look 'nihao+Enter (nihao expected, still open)'; Fresh; T 'nihao' 60; P $Esc; Look 'nihao+Esc (empty, still open)'; Opened }
Stop-Process -Id $p.Id,$script:cp.Id -Force -ea 0; Remove-Item -Force "$menu\你好测试.lnk" -ea 0
"pictures: $((Get-ChildItem shots).Name -join ', ')"
