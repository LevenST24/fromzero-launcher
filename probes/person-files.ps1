. "$PSScriptRoot/probe-lib.ps1"
# Own folders by name, long paths, odd names, and files that are only in the cloud.
function Paste($t){ Set-Clipboard $t; Start-Sleep -m 300; K 0x11 $false; Key 0x41; Key 0x56; K 0x11 $true; Start-Sleep 2 }
function Show { if(![N.U]::IsWindowVisible($h)){ HotKey; Start-Sleep 1 } }
$notes={ @(Get-CimInstance Win32_Process -Filter "Name='notepad.exe'") }
function Opened($what){ Start-Sleep 4; $f=& $notes; "[$what] notepad: $(if($f){$f.CommandLine -join ' | '}else{'not started'})"; $f | % { Stop-Process -Id $_.ProcessId -Force -ea 0 } }
$docs=[Environment]::GetFolderPath('MyDocuments'); $down="$env:USERPROFILE\Downloads"; $tmp='C:\fzfiles'; [void](New-Item -ItemType Directory $tmp,$docs,$down -Force)

'=== facts about long paths, seen from a program that knows nothing of them'
# 300 characters and more, each folder name long.
$long="$docs\zq long\$('项目资料'*30)\$('文件夹'*40)"; [void][IO.Directory]::CreateDirectory("\\?\$long"); [IO.File]::WriteAllText("\\?\$long\zqlong 报告.txt",'text of the long one')
"length $("$long\zqlong 报告.txt".Length); short names on C: $((fsutil 8dot3name query C:) -join ' ')"
Set-Content "$tmp\v.cs" -Encoding utf8 @'
using System; using System.Runtime.InteropServices; using System.Text;
class V {
 [StructLayout(LayoutKind.Sequential,CharSet=CharSet.Unicode)] struct I { public int size; public uint mask; public IntPtr hwnd; public string verb,file,args,dir; public int show; public IntPtr inst,idl; public string cls; public IntPtr key; public uint hot; public IntPtr icon,proc; }
 [DllImport("shell32.dll",CharSet=CharSet.Unicode,SetLastError=true)] static extern bool ShellExecuteExW(ref I i);
 [DllImport("shell32.dll",CharSet=CharSet.Unicode)] static extern int SHParseDisplayName(string n,IntPtr c,out IntPtr id,uint a,out uint b);
 [DllImport("shell32.dll")] static extern int SHOpenFolderAndSelectItems(IntPtr f,uint n,IntPtr a,uint fl);
 [DllImport("kernel32.dll",CharSet=CharSet.Unicode)] static extern uint GetShortPathNameW(string l,StringBuilder s,uint n);
 static void Run(string what,string file,IntPtr id){ var i=new I(); i.size=Marshal.SizeOf(i); i.mask=0x100|0x400|(id!=IntPtr.Zero?0x4u:0); i.file=id==IntPtr.Zero?file:null; i.idl=id; i.show=1; bool ok=ShellExecuteExW(ref i); Console.WriteLine("   "+what+": "+(ok?"opened":"error "+Marshal.GetLastWin32Error())); }
 [STAThread] static void Main(string[] a){ Console.OutputEncoding=Encoding.UTF8; string f=a[0], d=f.Substring(0,f.LastIndexOf('\\')); var s=new StringBuilder(2000);
  uint n=GetShortPathNameW("\\\\?\\"+d,s,2000); string sh=s.ToString().Replace("\\\\?\\","")+f.Substring(d.Length); Console.WriteLine("   short folder: "+sh.Length+" characters, "+sh);
  Run("ShellExecuteEx with the long path",f,IntPtr.Zero); Run("with \\\\?\\","\\\\?\\"+f,IntPtr.Zero); Run("with the short folders",sh,IntPtr.Zero);
  IntPtr id; uint b; int r=SHParseDisplayName(f,IntPtr.Zero,out id,0,out b); Console.WriteLine("   SHParseDisplayName of the long path: 0x"+r.ToString("X8"));
  if(r==0){ Run("with its id list",null,id); Console.WriteLine("   select in Explorer: 0x"+SHOpenFolderAndSelectItems(id,0,IntPtr.Zero,0).ToString("X8")); }
  r=SHParseDisplayName(sh,IntPtr.Zero,out id,0,out b); Console.WriteLine("   SHParseDisplayName of the short one: 0x"+r.ToString("X8")); } }
'@
& C:\Windows\Microsoft.NET\Framework64\v4.0.30319\csc.exe /nologo /codepage:65001 "/out:$tmp\v.exe" "$tmp\v.cs"
[Console]::OutputEncoding=[Text.Encoding]::UTF8
& "$tmp\v.exe" "$long\zqlong 报告.txt"; Opened 'all variants together'

'=== own folders'
# As on a Chinese Windows: Explorer shows this name for the folder.
attrib -r -s -h "$down\desktop.ini" 2>$null
[IO.File]::WriteAllText("$down\desktop.ini","[.ShellClassInfo]`r`nLocalizedResourceName=下载`r`n",[Text.Encoding]::Unicode); attrib +h +s "$down\desktop.ini"; attrib +r $down
"Windows shows Downloads as: $((New-Object -ComObject Shell.Application).NameSpace($down).Self.Name)"
$odd="100% & #1 + it's %TEMP% [a] 😀"
[IO.File]::WriteAllText("$docs\zqodd $odd.txt",'text of the odd one')
Launch
foreach($q in 'downloads','下载','xiazai','documents','f pictures'){ Paste $q; Look "search $q" }
'=== odd names and long paths in the launcher'
Paste 'zqodd'; Look 'odd name'; Key 0x0D; Opened 'Enter on the odd name'; Show
Paste 'zqlong'; Look 'long path'; Key 0x0D; Opened 'Enter on the long path'; Look 'after Enter'; Show
Paste 'zqlong'; K 0x10 $false; Key 0x0D; K 0x10 $true; Start-Sleep 4; "Explorer shows: $((New-Object -ComObject Shell.Application).Windows() | % { $_.LocationName; $_.Document.SelectedItems() | % Name })"; Look 'after Shift+Enter'
(New-Object -ComObject Shell.Application).Windows() | % { $_.Quit() }
Show
# A folder whose name ends in a dot, as other systems make them.
[void][IO.Directory]::CreateDirectory("\\?\$docs\zqdot."); [IO.File]::WriteAllText("\\?\$docs\zqdot.\inside.txt",'x')
Paste 'zqdot'; Look 'a folder ending in a dot'
Stop-Process $p -Force

'=== only in the cloud'
Add-Type -TypeDefinition @'
using System; using System.Collections.Concurrent; using System.Runtime.InteropServices;
public static class Cf {
 [StructLayout(LayoutKind.Sequential,CharSet=CharSet.Unicode)] public struct Reg { public uint size; public string name,version; public IntPtr root; public uint rootLen; public IntPtr file; public uint fileLen; public Guid id; }
 [StructLayout(LayoutKind.Sequential)] public struct Pol { public uint size; public ushort hyd,hydMod,pop,popMod; public uint insync,hard,manage; }
 [StructLayout(LayoutKind.Sequential,CharSet=CharSet.Unicode)] public struct Ph { public string name; public long c,a,w,ch; public uint attr,pad; public long length; public IntPtr id; public uint idLen,flags; public int result; public long usn; }
 [StructLayout(LayoutKind.Sequential)] public struct Cb { public uint type; public IntPtr f; }
 public delegate void F(IntPtr info,IntPtr par);
 [DllImport("cldapi.dll",CharSet=CharSet.Unicode)] static extern int CfRegisterSyncRoot(string p,ref Reg r,ref Pol o,uint f);
 [DllImport("cldapi.dll",CharSet=CharSet.Unicode)] static extern int CfConnectSyncRoot(string p,Cb[] t,IntPtr c,uint f,out long key);
 [DllImport("cldapi.dll",CharSet=CharSet.Unicode)] static extern int CfCreatePlaceholders(string p,[In,Out] Ph[] a,uint n,uint f,out uint done);
 [DllImport("cldapi.dll")] static extern int CfDisconnectSyncRoot(long key);
 [DllImport("cldapi.dll",CharSet=CharSet.Unicode)] static extern int CfUnregisterSyncRoot(string p);
 public static ConcurrentQueue<string> Asked=new ConcurrentQueue<string>(); static long key; static F data=(i,p)=>Log("contents",i), list=(i,p)=>Log("listing",i);
 static void Log(string what,IntPtr i){ string who="?"; try { var q=Marshal.ReadIntPtr(i,136); if(q!=IntPtr.Zero) who=Marshal.PtrToStringUni(Marshal.ReadIntPtr(q,8)); } catch{} Asked.Enqueue(what+" of "+Marshal.PtrToStringUni(Marshal.ReadIntPtr(i,104))+" for "+who); }
 // Answers nothing: a request waits until Windows gives it up after a minute.
 public static string Start(string root){ var r=new Reg(); r.size=(uint)Marshal.SizeOf(r); r.name="FzCloud"; r.version="1"; r.id=Guid.NewGuid(); var o=new Pol(); o.size=(uint)Marshal.SizeOf(o); o.hyd=2; o.pop=2; int a=CfRegisterSyncRoot(root,ref r,ref o,2);
  var t=new[]{ new Cb{type=0,f=Marshal.GetFunctionPointerForDelegate(data)}, new Cb{type=3,f=Marshal.GetFunctionPointerForDelegate(list)}, new Cb{type=0xffffffff} }; int b=CfConnectSyncRoot(root,t,IntPtr.Zero,2|4,out key); return "register 0x"+a.ToString("X8")+" connect 0x"+b.ToString("X8"); }
 public static string Add(string dir,string name,bool folder){ var h=new Ph[1]; h[0].name=name; long now=DateTime.UtcNow.ToFileTimeUtc(); h[0].c=h[0].a=h[0].w=h[0].ch=now; h[0].attr=folder?0x10u:0x20u; h[0].length=folder?0:5000; h[0].id=Marshal.StringToHGlobalUni(name); h[0].idLen=(uint)name.Length*2; h[0].flags=2; uint n; int x=CfCreatePlaceholders(dir,h,1,0,out n); return name+": 0x"+x.ToString("X8"); }
 public static void End(string root){ CfDisconnectSyncRoot(key); CfUnregisterSyncRoot(root); }
}
'@
$root="$docs\我的云盘"; [void](New-Item -ItemType Directory $root -Force)
[Cf]::Start($root)
foreach($ending in 'txt','docx','png','pdf','mp3','zip'){ [Cf]::Add($root,"zqcloud $ending.$ending",$false) }
Get-ChildItem $root | % { "   $($_.Name): attributes 0x$([int]$_.Attributes | % { $_.ToString('X') })" }
Launch
Paste 'zqcloud'; Start-Sleep 2; Look 'files in the cloud'
foreach($i in 1..5){ Key 0x28; Start-Sleep 1; Look "file $($i+1)" }
"asked of the cloud: $([Cf]::Asked.Count)"; [Cf]::Asked | % { "   $_" }
'=== a cloud folder whose list does not come, as of a network drive that is slow'
Set-Content "$docs\zqnear.txt" 'near'; [Cf]::Add($root,'stuck',$true)
HotKey; Start-Sleep 1; HotKey; Start-Sleep 1
Set-Clipboard 'zqnear'; $t=[Diagnostics.Stopwatch]::StartNew(); K 0x11 $false; Key 0x41; Key 0x56; K 0x11 $true
$name=[Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::ProcessIdProperty,$p.Id)
$seen=$false; while(!$seen -and $t.Elapsed.TotalSeconds -lt 90){ Start-Sleep -m 500; foreach($w in $E::RootElement.FindAll('Children',$name)){ foreach($d in $w.FindAll('Descendants',$FzAll)){ if($d.Current.Name -match 'zqnear\.txt'){ $seen=$true } } } }
"zqnear.txt listed: $seen after $([math]::Round($t.Elapsed.TotalSeconds,1)) s"; Look 'then'
"asked of the cloud: $([Cf]::Asked.Count)"; [Cf]::Asked | select -Last 3 | % { "   $_" }
Stop-Process $p -Force; [Cf]::End($root)
