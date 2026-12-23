. "$PSScriptRoot/probe-lib.ps1"
Add-Type -Namespace G -Name D -MemberDefinition @'
[DllImport("user32.dll")] static extern IntPtr GetDC(IntPtr w); [DllImport("gdi32.dll")] static extern uint GetPixel(IntPtr d,int x,int y);
public static string P(int x,int y){ uint v=GetPixel(GetDC(IntPtr.Zero),x,y); return (v&255)+","+((v>>8)&255)+","+((v>>16)&255); }
'@
$h=[IntPtr]::Zero
[Environment]::OSVersion.VersionString
# A window that covers the screen and changes its colour twice a second, for the launcher to stand on
Set-Content behind.ps1 'Add-Type -AssemblyName System.Windows.Forms; $f=[Windows.Forms.Form]::new(); $f.FormBorderStyle="None"; $f.ShowInTaskbar=$false; $f.StartPosition="Manual"; $f.Bounds=[Drawing.Rectangle]::new(0,0,2600,1600); $f.BackColor=[Drawing.Color]::FromArgb(0,160,0); $t=[Windows.Forms.Timer]::new(); $t.Interval=500; $script:k=0; $t.add_Tick({ if(Test-Path still.txt){return}; $script:k++; $f.BackColor=[Drawing.Color]::FromArgb(($script:k%2)*200,160,40) }); $t.Start(); [Windows.Forms.Application]::Run($f)'
$b=Start-Process powershell -PassThru -WindowStyle Hidden -ArgumentList '-NoProfile','-File','behind.ps1'; Start-Sleep 4
function Edges($what){ $s=[Windows.Forms.SystemInformation]::PrimaryMonitorSize; "   ${what}: left edge $([G.D]::P(0,[int]($s.Height/2))) top $([G.D]::P([int]($s.Width/2),0))  (frame is 191,211,63 or 232,216,56)" }
function Log { @(Get-Content err.txt | Select-String '^GLASS' -Raw) }
function Sum($what,$from){ $l=Log; $n=$l.Count; $new=@($l | select -Skip $from); $mid=$new | % { if($_ -match 'middle (\S+)'){$Matches[1]} } | group | sort Count -desc | select -First 4 | % { "$($_.Name) x$($_.Count)" }
 $age=@($new | % { if($_ -match 'age (\S+)'){[double]$Matches[1]} } | sort); "   ${what}: $($new.Count) pictures; middle of the glass sees: $($mid -join ' | '); age median $($age[[int]($age.Count/2)]) worst $($age[-1]) ms" ; if($new){ "      last: $($new[-1])" } }
foreach($src in 'dda','gdi','none'){
 "######## $src"; Remove-Item still.txt -ea 0
 if($src -eq 'none'){ Remove-Item env:FZ_SOURCE -ea 0 } else { $env:FZ_SOURCE=$src }
 Launch; if(![N.U]::IsWindowVisible($h)){ HotKey }; Start-Sleep 1
 $n=(Log).Count; Start-Sleep 5; Sum 'open, 5 s' $n; Edges 'open'
 Vis; "   open, colours change: $(Usage 5)"
 Set-Content still.txt x; Start-Sleep 1; $n=(Log).Count; "   open, still: $(Usage 5)"; Sum 'still' $n; Remove-Item still.txt
 foreach($i in 1..6){ HotKey; Start-Sleep -m (30*$i) ; HotKey; Start-Sleep -m 700 }
 if(![N.U]::IsWindowVisible($h)){ HotKey }
 $n=(Log).Count; Start-Sleep 3; Vis; Sum 'after 6 quick rounds, 3 s' $n
 & probes/dda/target/release/dda.exe mode; Start-Sleep 2; Vis; if(![N.U]::IsWindowVisible($h)){ HotKey }; Start-Sleep 1; $n=(Log).Count; Start-Sleep 3; Sum 'after another resolution, 3 s' $n; Edges 'then'
 & probes/dda/target/release/dda.exe mode 1024 768; Start-Sleep 2; if(![N.U]::IsWindowVisible($h)){ HotKey }; Start-Sleep 1
 if($src -eq 'dda'){
  HotKey; Start-Sleep 1
  $o=1..4 | % { Start-Process probes/dda/target/release/dda.exe -ArgumentList hold -PassThru -NoNewWindow }; Start-Sleep 3
  HotKey; Start-Sleep 1; $n=(Log).Count; Start-Sleep 3; Sum 'four others duplicate the screen' $n; Edges 'then'
  $o | Stop-Process -Force; Start-Sleep 2; $n=(Log).Count; Start-Sleep 3; Sum 'they are gone' $n }
 HotKey; Start-Sleep 1; $n=(Log).Count; Start-Sleep 2; "   hidden: $((Log).Count-$n) pictures in 2 s; $(Usage 5)"
 Get-Content err.txt | Select-String 'glass|GDIREAD' -Raw | ? { $_ -notmatch '^GLASS' } | group | % { "   $($_.Name) x$($_.Count)" } | select -First 14
 Stop-Process -Id $p.Id -Force; Start-Sleep 3 }
$b | Stop-Process -Force
