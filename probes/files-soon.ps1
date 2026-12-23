. "$PSScriptRoot/probe-lib.ps1"
# File search while the folders are slow to read: 60000 folders on a second drive that was just plugged
# in and 15000 in Documents, on one processor that other programs use too. When do the first files show?
# Job: about 8 minutes, timeout-minutes: 20. Needs administrator rights (diskpart).
$id='com.levenst.fromzero-launcher'
function Paste($t){ Set-Clipboard $t; Start-Sleep -m 60; K 0x11 $false; K 0x41 $false; K 0x41 $true; K 0x56 $false; K 0x56 $true; K 0x11 $true }
$isItem=[Windows.Automation.PropertyCondition]::new($E::ControlTypeProperty,[Windows.Automation.ControlType]::ListItem)
function Top { try { $E::FromHandle($h) } catch { $null } }
function Rows { try { @((Top).FindAll('Descendants',$isItem) | % { $_.Current.Name }) } catch { @() } }
function Shown { [N.U]::IsWindowVisible($h) }
function Summon { foreach($i in 1..5){ if(Shown){ return }; HotKey; foreach($j in 1..20){ if(Shown){ Start-Sleep -m 150; return }; Start-Sleep -m 50 } } }
function Away { foreach($i in 1..5){ if(!(Shown)){ return }; Key 0x1B; Start-Sleep -m 200 } }
function Views { @(Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" | ? CommandLine -match 'fromzero') }

$docs=[Environment]::GetFolderPath('MyDocuments')
Add-Type -TypeDefinition @'
using System.IO; using System.Threading.Tasks;
public static class Make { public static void Folders(string root, int first, int second, int third) {
  Parallel.For(0, first * second, new ParallelOptions { MaxDegreeOfParallelism = 8 }, m => { for (int k = 0; k < third; k++) { string dir = Path.Combine(root, "group" + m / second, "set" + m % second, "item" + k); Directory.CreateDirectory(dir);
    for (int f = 0; f < 3; f++) using (File.Create(Path.Combine(dir, "part " + m + "-" + k + "-" + f + ".txt"))) {} } }); } }
'@
Set-Content fzvhd.txt "create vdisk file=C:\fzsoon.vhd maximum=3000 type=expandable`nselect vdisk file=C:\fzsoon.vhd`nattach vdisk`ncreate partition primary`nformat fs=ntfs quick label=fzsoon`nassign letter=F" -Encoding ascii
Set-Content fzoff.txt "select vdisk file=C:\fzsoon.vhd`ndetach vdisk" -Encoding ascii
Set-Content fzon.txt "select vdisk file=C:\fzsoon.vhd`nattach vdisk`nselect partition 1`nassign letter=F" -Encoding ascii
[void](diskpart /s fzvhd.txt)
$t0=[Diagnostics.Stopwatch]::StartNew()
[Make]::Folders('F:\',60,50,20); [Make]::Folders("$docs\fzsoon",1,1000,15)
Set-Content "$([Environment]::GetFolderPath('Desktop'))\fzreport old.txt" 'x'; Set-Content 'F:\group59\set49\fzreport.txt' 'x'
New-Item -ItemType Directory 'F:\group59\set49\item19\a\b\c' -Force | Out-Null; Set-Content 'F:\group59\set49\item19\a\b\c\fzfar.txt' 'x'
"made in $([math]::Round($t0.Elapsed.TotalSeconds)) s"
function Replug { Away; [void](diskpart /s fzoff.txt); Start-Sleep 2; [void](diskpart /s fzon.txt); Start-Sleep 2; Summon }
function Timeline($query,$limit=90){ K 0x11 $false; Key 0x41; K 0x11 $true; Key 0x08; Start-Sleep -m 400; Paste $query; $w=[Diagnostics.Stopwatch]::StartNew(); $was=''; $since=0; "  $query"
 while($w.Elapsed.TotalSeconds -lt $limit -and ($was -match '^0|^$' -or $w.Elapsed.TotalSeconds-$since -lt 20)){ $rows=@(Rows); $empty=''
  if(!$rows){ try { $empty=((Top).FindAll('Descendants',$FzAll) | % { $_.Current.Name } | ? { $_ -match '^正在搜索|^无搜索' } | Select-Object -First 1) } catch {} }
  $now="$($rows.Count) rows  $empty  $(($rows | Select-Object -First 3) -join ' || ')"; if($now -ne $was){ "      {0,6} ms  {1}" -f [math]::Round($w.Elapsed.TotalMilliseconds),$now; $was=$now; $since=$w.Elapsed.TotalSeconds }; Start-Sleep -m 50 } }
function Rounds($title){ "", "== $title"
 Replug; Timeline 'f fzreport'          # on the desktop, and a better one on F:
 Replug; Timeline 'f fzfar'             # only far down on F:
 Away; Summon; Timeline 'fzreport'      # without f: the desktop and Documents
 Away; Summon; Timeline 'fznowhere' 20  # only the search on the web
 Away }
Launch; Rounds 'all processors'
Stop-Process $p -Force; Start-Sleep 3
$hogs=foreach($i in 1..([int]$env:NUMBER_OF_PROCESSORS)){ Start-Process pwsh -ArgumentList '-NoProfile','-WindowStyle','Hidden','-Command','while($true){}' -PassThru }
$script:p=Start-Process out/fromzero-launcher.exe -PassThru -RedirectStandardError err.txt; $p.ProcessorAffinity=[IntPtr]1; Start-Sleep 40; $p.Refresh(); $script:h=$p.MainWindowHandle
Rounds 'one processor, and another program uses all of them'
$hogs | Stop-Process -Force; Stop-Process $p -Force -ea 0
