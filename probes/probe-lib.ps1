$ErrorActionPreference='Continue'
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, System.Windows.Forms
Add-Type -Namespace N -Name U -MemberDefinition @'
[DllImport("user32.dll")] public static extern void keybd_event(byte k, byte s, uint f, UIntPtr e);
[DllImport("user32.dll")] public static extern uint MapVirtualKeyW(uint code, uint type);
[DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr w);
[DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
[DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
[DllImport("user32.dll")] public static extern void mouse_event(uint f, int x, int y, uint d, UIntPtr e);
[DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr c);
[StructLayout(LayoutKind.Sequential)] public struct R { public int L, T, Rt, B; }
[DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr w, out R r);
[StructLayout(LayoutKind.Sequential, CharSet=CharSet.Unicode)] public struct DM {
 [MarshalAs(UnmanagedType.ByValTStr, SizeConst=32)] public string dev; public short sv, dv, size, extra; public int fields; public int px, py, or, fo; public short color, dup, yres, tt, coll;
 [MarshalAs(UnmanagedType.ByValTStr, SizeConst=32)] public string form; public short lp; public int bpp, w, h, fl, fr, a, b, c, d, e, f, g, i; }
[DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern bool EnumDisplaySettingsW(string dev, int mode, ref DM dm);
[DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int ChangeDisplaySettingsW(ref DM dm, int flags);
'@
[void][N.U]::SetProcessDpiAwarenessContext([IntPtr]-4)
$E=[Windows.Automation.AutomationElement]; $FzAll=[Windows.Automation.Condition]::TrueCondition
function K($k,$up){ [N.U]::keybd_event($k,[N.U]::MapVirtualKeyW($k,0),$(if($up){2}else{0}),[UIntPtr]::Zero); Start-Sleep -m 20 }
function HotKey { K 0x11 $false; K 0x12 $false; K 0x20 $false; K 0x20 $true; K 0x12 $true; K 0x11 $true }
function Click($x,$y,$n=1){ [void][N.U]::SetCursorPos($x,$y); Start-Sleep -m 200; foreach($i in 1..$n){ [N.U]::mouse_event(2,0,0,0,[UIntPtr]::Zero); Start-Sleep -m 40; [N.U]::mouse_event(4,0,0,0,[UIntPtr]::Zero); Start-Sleep -m 60 } }
function Vis { "visible=$([N.U]::IsWindowVisible($h)) foreground=$([N.U]::GetForegroundWindow() -eq $h)" }
function SetRes($w,$h2){ $m=[N.U+DM]::new(); $m.size=[Runtime.InteropServices.Marshal]::SizeOf($m); $i=0; $best=$null
 while([N.U]::EnumDisplaySettingsW([NullString]::Value,$i,[ref]$m)){ if($m.w -eq $w -and $m.h -eq $h2){$best=$m}; $i++ }
 if(!$best){ "no mode $w x $h2"; return }; "set $w x $h2 -> $([N.U]::ChangeDisplaySettingsW([ref]$best,0))"; Start-Sleep 2 }
function Rect { $r=[N.U+R]::new(); [void][N.U]::GetWindowRect($h,[ref]$r); $s=[Windows.Forms.SystemInformation]::PrimaryMonitorSize; "window $($r.L),$($r.T) to $($r.Rt),$($r.B); its middle $(($r.L+$r.Rt)/2),$(($r.T+$r.B)/2); screen $($s.Width)x$($s.Height)" }
function Txt($t){ foreach($c in $t.ToCharArray()){ if($c -eq ' '){$k=0x20}elseif($c -eq '>'){ K 0x10 $false; K 0xBE $false; K 0xBE $true; K 0x10 $true; continue }else{$k=[int][char]::ToUpper($c)}; K $k $false; K $k $true; Start-Sleep -m 40 } }
function Key($k){ K $k $false; K $k $true; Start-Sleep -m 300 }
function Launch($exe='out/fromzero-launcher.exe'){ $script:p=Start-Process $exe -PassThru -RedirectStandardError err.txt; Start-Sleep 14; $p.Refresh(); $script:h=$p.MainWindowHandle }
# Prints what the launcher shows: its text box, rows, buttons and other texts.
function Look($what){ Start-Sleep -m 900; "[$what] $(Vis)"
 foreach($w in $E::RootElement.FindAll('Children',$FzAll)){ if($w.Current.ProcessId -eq $p.Id){ foreach($d in $w.FindAll('Descendants',$FzAll)){ $v=$null; $kind=$d.Current.ControlType.ProgrammaticName -replace 'ControlType.',''; if($kind -eq 'Edit' -and $d.TryGetCurrentPattern([Windows.Automation.ValuePattern]::Pattern,[ref]$v)){ "   box: '$($v.Current.Value)' focus=$($d.Current.HasKeyboardFocus)" } elseif($d.Current.Name){ "   ${kind}: $($d.Current.Name)" } } } } }
function Usage($s=10){ $ids=@($p.Id)+(Get-CimInstance Win32_Process | ? { $_.CommandLine -match 'fromzero' -and $_.Name -match 'webview' } | % ProcessId); $a=(Get-Process -Id $ids -ea 0 | Measure-Object CPU -Sum).Sum; Start-Sleep $s; $x=Get-Process -Id $ids -ea 0; "cpu $([math]::Round(($x|Measure-Object CPU -Sum).Sum-$a,2)) s in $s s; private memory $([math]::Round(($x|Measure-Object PrivateMemorySize64 -Sum).Sum/1MB)) MB" }
