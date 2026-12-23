. "$PSScriptRoot/probe-lib.ps1"
# A computer with far more on it than the test machine: 1500 programs, 300000 files in Documents,
# 20000 in Downloads, a second drive with 400 tools and 30000 files. Then the same on a slow computer.
# Job: about 25 to 35 minutes, so timeout-minutes: 60. Needs administrator rights (diskpart). One build in each job.
$id='com.levenst.fromzero-launcher'
function Paste($t){ Set-Clipboard $t; Start-Sleep -m 60; K 0x11 $false; K 0x41 $false; K 0x41 $true; K 0x56 $false; K 0x56 $true; K 0x11 $true }
$isItem=[Windows.Automation.PropertyCondition]::new($E::ControlTypeProperty,[Windows.Automation.ControlType]::ListItem)
function Top { try { $E::FromHandle($h) } catch { $null } }
function Rows { try { @((Top).FindAll('Descendants',$isItem) | % { $_.Current.Name }) } catch { @() } }
function Shown { [N.U]::IsWindowVisible($h) }
function Summon { foreach($i in 1..5){ if(Shown){ return }; HotKey; foreach($j in 1..20){ if(Shown){ Start-Sleep -m 150; return }; Start-Sleep -m 50 } } }
function Away { foreach($i in 1..5){ if(!(Shown)){ return }; Key 0x1B; Start-Sleep -m 200 } }
function Views { @(Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" | ? CommandLine -match 'fromzero') }
$local="$env:LOCALAPPDATA\$id"; $docs=[Environment]::GetFolderPath('MyDocuments'); $down="$env:USERPROFILE\Downloads"
Add-Type -TypeDefinition @'
using System; using System.IO; using System.Threading.Tasks;
public static class Make {
  static readonly string[] Zh = "微信,文件,报告,合同,图片,视频,资料,项目,会议,计划,设计,课程,作业,数据,备份,修改,图表,客户,订单,发票".Split(',');
  static readonly string[] En = "report,budget,index,utils,photo,scan,data,invoice,notes,draft,helper,config,module,readme".Split(',');
  static readonly string[] Ext = ".txt,.docx,.jpg,.js,.pdf,.xlsx,.png,.md".Split(',');
  static string Name(int n) { uint a = (uint)n * 2654435761u; return (n % 3 == 0 ? En[a % 14] : Zh[a % 20] + Zh[a / 20 % 20]) + "_" + n + Ext[a / 400 % 8]; }
  static void Fill(string dir, int first, int count) { Directory.CreateDirectory(dir); for (int i = 0; i < count; i++) using (File.Create(Path.Combine(dir, Name(first + i)))) {} }
  // 20 x 25 x 10 folders with 20 files, each with 4 deeper ones of 4 files, and 100000 files in node_modules.
  public static void Documents(string root) {
    Parallel.For(0, 500, new ParallelOptions { MaxDegreeOfParallelism = 8 }, m => {
      string module = Path.Combine(root, "项目" + m / 25, "模块" + m % 25);
      for (int s = 0; s < 10; s++) { int first = (m * 10 + s) * 40; string dir = Path.Combine(module, "src" + s); Fill(dir, first, 20);
        for (int d = 0; d < 4; d++) Fill(Path.Combine(dir, "lib", "深" + d), first + 20 + d * 5, 5); }
      for (int k = 0; k < 20; k++) Fill(Path.Combine(module, "node_modules", "pkg" + k), 200000 + (m * 20 + k) * 10, 10);
    });
  }
  public static void Flat(string dir, int count) { Directory.CreateDirectory(dir); Parallel.For(0, count, new ParallelOptions { MaxDegreeOfParallelism = 8 }, i => { using (File.Create(Path.Combine(dir, "下载 " + Name(400000 + i)))) {} }); }
  public static void Drive(string root, byte[] exe) {
    Parallel.For(0, 400, new ParallelOptions { MaxDegreeOfParallelism = 8 }, i => { string dir = Path.Combine(root, "Tools" + i / 40, "Suite" + i / 8, "fztool" + i); Directory.CreateDirectory(dir);
      File.WriteAllBytes(Path.Combine(dir, "fztool" + i + ".exe"), exe); File.WriteAllBytes(Path.Combine(dir, "helper.exe"), exe); for (int k = 0; k < 15; k++) using (File.Create(Path.Combine(dir, "part" + k + ".dll"))) {} });
    Parallel.For(0, 600, new ParallelOptions { MaxDegreeOfParallelism = 8 }, i => Fill(Path.Combine(root, "照片", "相册" + i), 500000 + i * 40, 40));
  }
}
'@
$t0=[Diagnostics.Stopwatch]::StartNew()
Set-Content fzvhd.txt "create vdisk file=C:\fzbig.vhd maximum=3000 type=expandable`nselect vdisk file=C:\fzbig.vhd`nattach vdisk`ncreate partition primary`nformat fs=ntfs quick label=fzbig`nassign letter=F" -Encoding ascii
"diskpart: $((diskpart /s fzvhd.txt | Select-Object -Last 2) -join ' ')  F: is there: $(Test-Path F:\)"
$exe=[IO.File]::ReadAllBytes("$env:windir\System32\where.exe")
[Make]::Documents("$docs\fzdocs"); [Make]::Flat($down,20000); [Make]::Drive('F:\',$exe)
Set-Content "$docs\fzhere near.txt" 'x'; New-Item -ItemType Directory "$docs\fzdocs\项目3\模块7\src2\lib\深1\更深" -Force | Out-Null; Set-Content "$docs\fzdocs\项目3\模块7\src2\lib\深1\更深\fzdeep 合同.txt" 'x'
Set-Content 'F:\照片\相册300\fzdrive.txt' 'x'; Set-Content "$down\下载 fzlast.txt" 'x'
$menu="$env:ProgramData\Microsoft\Windows\Start Menu\Programs\fzbig"; $shell=New-Object -ComObject WScript.Shell
$zh='微信','文件','报告','图片','视频','音乐','资料','计划','设计','数据'; $en='Studio','Photo','Visual','Player','Game','Tool','Editor','Manager'
foreach($i in 0..1499){ $dir="C:\fzprogs\app$i"; [void][IO.Directory]::CreateDirectory($dir); [IO.File]::WriteAllBytes("$dir\prog$i.exe",$exe); $group="$menu\group$([math]::Floor($i/10))"; [void][IO.Directory]::CreateDirectory($group)
 $name=if($i -eq 777){'绝对唯一程序'}elseif($i -eq 1234){'Zyxquark Editor'}elseif($i%2){ "$($zh[$i%10])$($zh[($i*7+3)%10]) $i" }else{ "$($en[$i%8]) $($en[($i*3+1)%8]) $i" }
 $l=$shell.CreateShortcut("$group\$name.lnk"); $l.TargetPath="$dir\prog$i.exe"; $l.Save() }
"made in $([math]::Round($t0.Elapsed.TotalSeconds)) s: $(@(Get-ChildItem $menu -Recurse -Filter *.lnk).Count) shortcuts, $([IO.Directory]::GetFiles($docs,'*',[IO.EnumerationOptions]@{RecurseSubdirectories=$true}).Count) files in Documents, $([IO.Directory]::GetFiles($down).Count) in Downloads, $([IO.Directory]::GetFiles('F:\','*',[IO.EnumerationOptions]@{RecurseSubdirectories=$true}).Count) on F:; $env:NUMBER_OF_PROCESSORS processors"

$script:cores=0   # The processors the launcher may use, as a mask; 0 for all.
function Stop-It { if($p -and !$p.HasExited){ Stop-Process $p -Force; [void]$p.WaitForExit(5000) }; foreach($i in 1..40){ if(!(Views)){ break }; Start-Sleep -m 250 } }
function Ms($watch){ [math]::Round($watch.Elapsed.TotalMilliseconds) }
# Milliseconds from the start until the window shows, takes text and has the first row for it.
function Start-It($what){
 $w=[Diagnostics.Stopwatch]::StartNew(); $script:p=Start-Process out/fromzero-launcher.exe -PassThru -RedirectStandardError err.txt
 if($cores){ $p.ProcessorAffinity=[IntPtr]$cores }
 $script:h=[IntPtr]::Zero; while($h -eq [IntPtr]::Zero -and $w.Elapsed.TotalSeconds -lt 60){ Start-Sleep -m 10; $p.Refresh(); $script:h=$p.MainWindowHandle }
 $window=Ms $w; $box=-1; $row=-1; $count=-1
 $isBox=[Windows.Automation.PropertyCondition]::new($E::AutomationIdProperty,'search-input')
 while($box -lt 0 -and $w.Elapsed.TotalSeconds -lt 60){ try { if((Top).FindFirst('Descendants',$isBox).Current.HasKeyboardFocus){ $box=Ms $w } } catch {}; if($box -lt 0){ Start-Sleep -m 10 } }
 K 0x5A $false; K 0x5A $true; K 0x59 $false; K 0x59 $true
 while($row -lt 0 -and $w.Elapsed.TotalSeconds -lt 120){ if((Rows) -match 'Zyxquark'){ $row=Ms $w }else{ Start-Sleep -m 15 } }
 while($count -lt 0 -and $w.Elapsed.TotalSeconds -lt 180){ $log=(Get-Content "$local\apps_cache.json" -Raw -ea 0); if($log -match 'fztool399' -and $log -match 'Zyxquark'){ $count=Ms $w }else{ Start-Sleep -m 100 } }
 "  {0,-26} window {1,6}  text box {2,6}  'zy' finds its program {3,6}  tools of F: in the saved list {4,6} ms" -f $what,$window,$box,$row,$count }
# Milliseconds from the last key until a row with this in its name is there.
function Find-It($query,$want,$limit=60){ Paste $query; $w=[Diagnostics.Stopwatch]::StartNew(); $first=-1
 while($w.Elapsed.TotalSeconds -lt $limit){ $rows=@(Rows); if($first -lt 0 -and $rows){ $first=Ms $w }; if($rows -match $want){ return "  {0,-34} {1,6} ms   ({2} rows)" -f $query,(Ms $w),$rows.Count }; Start-Sleep -m 20 }
 "  {0,-34} not within $limit s; first row {1} ms; rows: {2}" -f $query,$first,((@(Rows) | Select-Object -First 3) -join ' || ') }
function Clear-It { K 0x11 $false; Key 0x41; K 0x11 $true; Key 0x08; Start-Sleep -m 400 }
# What `f` shows and when, until it stays the same for 12 s.
function Timeline($query){ Clear-It; Paste $query; $w=[Diagnostics.Stopwatch]::StartNew(); $was='?'; $since=0; "  $query"
 while($w.Elapsed.TotalSeconds -lt 60 -and $w.Elapsed.TotalSeconds-$since -lt 12){ $rows=@(Rows); $empty=''
  if(!$rows){ try { $empty=((Top).FindAll('Descendants',$FzAll) | % { $_.Current.Name } | ? { $_ -match '^正在搜索|^无搜索' } | Select-Object -First 1) } catch {} }
  $now="$($rows.Count) rows  $empty  $(($rows | Select-Object -First 2) -join ' || ')"; if($now -ne $was){ "      {0,6} ms  {1}" -f (Ms $w),$now; $was=$now; $since=$w.Elapsed.TotalSeconds }; Start-Sleep -m 30 } }
function Used { $ids=@($p.Id)+@(Views | % ProcessId); $a=@(Get-Process -Id $ids -ea 0); $io=(Get-CimInstance Win32_Process -Filter "ProcessId=$($p.Id)"); [pscustomobject]@{ own=$p.TotalProcessorTime.TotalMilliseconds; all=($a | % { $_.TotalProcessorTime.TotalMilliseconds } | Measure-Object -Sum).Sum; read=$io.ReadTransferCount/1MB; other=$io.OtherOperationCount; priv=($a | Measure-Object PrivateMemorySize64 -Sum).Sum/1MB; own_priv=($a | ? Id -eq $p.Id | % PrivateMemorySize64)/1MB } }
function Work($what,$seconds){ $p.Refresh(); $a=Used; Start-Sleep $seconds; $p.Refresh(); $b=Used; "  {0,-38} launcher {1,6:n0} ms, with its page {2,6:n0} ms of processor in {3} s; read {4:n1} MB, {5} other disk calls; private {6:n0} MB (launcher alone {7:n0})" -f $what,($b.own-$a.own),($b.all-$a.all),$seconds,($b.read-$a.read),($b.other-$a.other),$b.priv,$b.own_priv }

function Round($title,[switch]$short){
 "", "== $title"
 if(!$short){ Remove-Item "$local\apps_cache.json","$local\icons" -Recurse -Force -ea 0; Start-It 'first start, no list yet' }
 foreach($i in 1..$(if($short){2}else{3})){ Stop-It; Start-It "start $i with a list" }
 "programs, from the last key:"
 foreach($i in 1,2){ Clear-It; Find-It 'zyxq' 'Zyxquark'; Clear-It; Find-It '绝对唯一' '绝对唯一程序'; Clear-It; Find-It 'jdwy' '绝对唯一程序'; Clear-It; Find-It 'juedui' '绝对唯一程序'; Clear-It; Find-It 'fztool399' 'fztool399' }
 "files (typed text alone, then with f):"
 Clear-It; Find-It 'fzhere' 'fzhere near'
 Timeline 'f fzhere'; Timeline 'f fzdeep'; Timeline 'f fzdrive'; Timeline 'f fzabsent'
 Away; Start-Sleep 1; Summon
 "right after a new summon:"; Timeline 'f fzhere'; Timeline 'f 合同'
 "folders:"
 Clear-It; Find-It "$down\" '没有列出|还有'; Find-It "$down\下载 fzl" 'fzlast'; Clear-It; Find-It "$docs\fzdocs\项目3\模块7\src2\" '返回上级目录'
 if(!$short){
  "work:"
  Work 'open, nobody types' 10; Away; Work 'just hidden' 10; Start-Sleep 30; Work 'hidden for 40 s' 20
  foreach($i in 1..3){ Summon; Away; Work "summon $i after 30 s: list refreshed" 20; Start-Sleep 14 }
 } }
Round 'all processors'
"", "== second drive just plugged in (nothing of it in memory), launcher open"
Set-Content fzoff.txt "select vdisk file=C:\fzbig.vhd`ndetach vdisk" -Encoding ascii; Set-Content fzon.txt "select vdisk file=C:\fzbig.vhd`nattach vdisk`nselect partition 1`nassign letter=F" -Encoding ascii
Away; [void](diskpart /s fzoff.txt); Start-Sleep 3; [void](diskpart /s fzon.txt); Start-Sleep 3; "F: is there: $(Test-Path F:\)"; Summon; Timeline 'f fzdrive'
Stop-It
$script:cores=1; Round 'one processor' -short; Stop-It
$hogs=foreach($i in 1..([int]$env:NUMBER_OF_PROCESSORS)){ Start-Process pwsh -ArgumentList '-NoProfile','-WindowStyle','Hidden','-Command','while($true){}' -PassThru }
Start-Sleep 5; Round 'one processor, and another program uses all of them' -short
$hogs | Stop-Process -Force; Stop-It
"", "last lines of its log:"; Get-Content err.txt -Tail 8
"took $([math]::Round($t0.Elapsed.TotalMinutes)) minutes"
