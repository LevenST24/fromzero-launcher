. "$PSScriptRoot/probe-lib.ps1"
# Weeks of use in $minutes minutes, one table row a minute: what only ever grows is the find.
# Job: about 6 minutes more than $minutes, so timeout-minutes: 60. One build in each job.
$minutes=[int]($env:MINUTES ?? 40)
$id='com.levenst.fromzero-launcher'
function Paste($t){ Set-Clipboard $t; Start-Sleep -m 60; K 0x11 $false; K 0x41 $false; K 0x41 $true; K 0x56 $false; K 0x56 $true; K 0x11 $true }
$isItem=[Windows.Automation.PropertyCondition]::new($E::ControlTypeProperty,[Windows.Automation.ControlType]::ListItem)
function Top { try { $E::FromHandle($h) } catch { $null } }
function Rows { try { @((Top).FindAll('Descendants',$isItem) | % { $_.Current.Name }) } catch { @() } }
function Shown { [N.U]::IsWindowVisible($h) }
function Summon { foreach($i in 1..5){ if(Shown){ return }; HotKey; foreach($j in 1..20){ if(Shown){ Start-Sleep -m 150; return }; Start-Sleep -m 50 } } }
function Away { foreach($i in 1..5){ if(!(Shown)){ return }; Key 0x1B; Start-Sleep -m 200 } }
function Views { @(Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" | ? CommandLine -match 'fromzero') }
Add-Type -Namespace N -Name G -MemberDefinition '[DllImport("user32.dll")] public static extern uint GetGuiResources(IntPtr p, uint f);'
function MB($n){ [math]::Round($n/1MB,1) }
function Folder($path){ if(!(Test-Path $path)){ return 0 }; MB ((Get-ChildItem $path -Recurse -File -Force -ea 0 | Measure-Object Length -Sum).Sum) }

# --- what is looked at
$keep='C:\fzkeep'; New-Item -ItemType Directory $keep,"$keep\all" -Force | Out-Null
Add-Type -AssemblyName System.Drawing, System.IO.Compression, System.IO.Compression.FileSystem
function Picture($file,$w,$h2,$n){ $b=[Drawing.Bitmap]::new($w,$h2); $g=[Drawing.Graphics]::FromImage($b); $g.Clear([Drawing.Color]::FromArgb(255,($n*37)%256,($n*91)%256,120)); $g.FillEllipse([Drawing.Brushes]::White,$n%200,20,$w/2,$h2/2)
 $kind=if($file -like '*.jpg'){[Drawing.Imaging.ImageFormat]::Jpeg}else{[Drawing.Imaging.ImageFormat]::Png}; $b.Save($file,$kind); $g.Dispose(); $b.Dispose() }
function Zip($file,$parts){ if(Test-Path $file){ Remove-Item $file }; $z=[IO.Compression.ZipFile]::Open($file,'Create'); foreach($name in $parts.Keys){ $w=[IO.StreamWriter]::new($z.CreateEntry($name).Open()); $w.Write($parts[$name]); $w.Dispose() }; $z.Dispose() }
$all="$keep\all"
Picture "$all\a photo.jpg" 6000 4000 5
Picture "$all\b shot.png" 2560 1440 9
$body=-join (1..400 | % { "<w:p><w:r><w:t>Line $_ of a letter, 第 $_ 行</w:t></w:r></w:p>" })
Zip "$all\c letter.docx" ([ordered]@{ '[Content_Types].xml'='<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"/>'; 'word/document.xml'="<w:document xmlns:w=`"http://schemas.openxmlformats.org/wordprocessingml/2006/main`"><w:body>$body</w:body></w:document>" })
$cells=-join (1..3000 | % { "<row r=`"$_`"><c r=`"A$_`"><v>$_</v></c><c r=`"B$_`" t=`"inlineStr`"><is><t>客户 $_</t></is></c></row>" })
Zip "$all\d table.xlsx" ([ordered]@{ '[Content_Types].xml'='<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"/>'
 'xl/workbook.xml'='<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="S" sheetId="1" r:id="rId1"/></sheets></workbook>'
 'xl/_rels/workbook.xml.rels'='<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>'
 'xl/worksheets/sheet1.xml'="<worksheet xmlns=`"http://schemas.openxmlformats.org/spreadsheetml/2006/main`"><sheetData>$cells</sheetData></worksheet>" })
$many=[ordered]@{}; foreach($i in 1..800){ $many["folder/file $i.txt"]='x' }; Zip "$all\e pack.zip" $many
Set-Content "$all\f long.txt" (1..20000 | % { "line $_ 中文内容" }) -Encoding utf8
$pdf="%PDF-1.4`n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj`n2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj`n3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 400 400]/Contents 4 0 R/Resources<</Font<</F1<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>>>>>>>endobj`n4 0 obj<</Length 44>>stream`nBT /F1 24 Tf 50 200 Td (A page of a PDF) Tj ET`nendstream endobj`ntrailer<</Root 1 0 R>>`n%%EOF"
[IO.File]::WriteAllText("$all\g page.pdf",$pdf); [IO.File]::WriteAllText("$all\h page.pdf",$pdf.Replace('A page','B page')+"`n")
Copy-Item (Get-ChildItem C:\Windows\Media\*.wav | Select-Object -First 1).FullName "$all\i sound.wav"
$film=[Convert]::FromBase64String(@'
AAAAIGZ0eXBpc29tAAACAGlzb21pc28yYXZjMW1wNDEAAAAIZnJlZQAADiZtZGF0AAACrQYF//+p3EXpvebZSLeWLNgg2SPu73gyNjQgLSBjb3JlIDE2NCByMzEwOCAzMWUxOWY5IC0gSC4yNjQvTV
BFRy00IEFWQyBjb2RlYyAtIENvcHlsZWZ0IDIwMDMtMjAyMyAtIGh0dHA6Ly93d3cudmlkZW9sYW4ub3JnL3gyNjQuaHRtbCAtIG9wdGlvbnM6IGNhYmFjPTEgcmVmPTMgZGVibG9jaz0xOjA6MCBh
bmFseXNlPTB4MzoweDExMyBtZT1oZXggc3VibWU9NyBwc3k9MSBwc3lfcmQ9MS4wMDowLjAwIG1peGVkX3JlZj0xIG1lX3JhbmdlPTE2IGNocm9tYV9tZT0xIHRyZWxsaXM9MSA4eDhkY3Q9MSBjcW
09MCBkZWFkem9uZT0yMSwxMSBmYXN0X3Bza2lwPTEgY2hyb21hX3FwX29mZnNldD0tMiB0aHJlYWRzPTMgbG9va2FoZWFkX3RocmVhZHM9MSBzbGljZWRfdGhyZWFkcz0wIG5yPTAgZGVjaW1hdGU9
MSBpbnRlcmxhY2VkPTAgYmx1cmF5X2NvbXBhdD0wIGNvbnN0cmFpbmVkX2ludHJhPTAgYmZyYW1lcz0zIGJfcHlyYW1pZD0yIGJfYWRhcHQ9MSBiX2JpYXM9MCBkaXJlY3Q9MSB3ZWlnaHRiPTEgb3
Blbl9nb3A9MCB3ZWlnaHRwPTIga2V5aW50PTI1MCBrZXlpbnRfbWluPTUgc2NlbmVjdXQ9NDAgaW50cmFfcmVmcmVzaD0wIHJjX2xvb2thaGVhZD00MCByYz1jcmYgbWJ0cmVlPTEgY3JmPTQwLjAg
cWNvbXA9MC42MCBxcG1pbj0wIHFwbWF4PTY5IHFwc3RlcD00IGlwX3JhdGlvPTEuNDAgYXE9MToxLjAwAIAAAANuZYiEABT//u3P4FMtlu8DOIF4wBWM/PPdVDDY2dDrMUkx+1oFOW2Ntxiqm6HLSM
Su/rPIf9nqXHNnvhtA4LgNxuCx/bxiPHKGTN/gAibuY8gG5SBJhf6TqgmXatCM/Aom0XV3l6AUxwKWTTgkEx2y+8RR0SHYGPXZcg8J4pNC3PIuTkgS1WArkS3xRHE9KGxLRpjU7PkzjzRKIUEuLEb1
Be0D2TErDDZw2jJJsblg5UziINzxHQyj6e+Q70ImYb+kpTeMXxBRrSFudtjejBtJXdLhis1SaDFQ/F8XpGiaybxQ/uM7HTiejLpdZE1IIw4XOq1ijdjyOGF7GsjMptUsc+QviZv92vw0PobYOTw5WE
PSdnb3/g997cuzv/7VfmVKtZbGzmHyF0Q016h/aJxH49HW25RRgH6LvT4XKi9LlEceOwr0fWysy0F2h8D8kx1JqHM8N8A8QZlnnsHCHJRBf61CezEcOy4LjrfAYnoyfmEReIGq2N78Hg+fnKTv+cRb
wXsub8IMIROp5aVnP62C8QkOCJmUs9dluYqi+OCcOf4/rA67LFJShZqj9L+8yYAmM1eyhmlzjAgs7Mwt4UUatMUuNHWJ8hKWOk3HXwsY/hkD/HCMij9N6PTIb6Xl3DM78Da0xlr2dXnI2JNNb7G3EJ
amNSPPrcZxlNq1DHPGIsW76KEpvO7IdYSFsLn40iXHwxj7thV+kyU3gLMtAq4F77ZO8MXru8aWYzTVGIrHUKAezF6NUbp5kOfWnHu3nSfcRQ3US4Gy8wWeq85zFsOX0FRmt/BhCMmQawNfH+ki1INA
5zN2cdq1aoZNB2xOjEoh3Dg0f9K33j/i8sWiQrGEYzGOuyFpsRwOYx4C4OPsFdjWTha+30woKfSOdypUPmZft5lJIKvyColLFbleHaUnsonL7K15oMhPvava0ovDFbuUwubEF643mcaQ+7I4A9Cw0j
Oz0ifGnpb1cTHuAvfYDulLFmrA4VNQcbPqldGXvyJCXC5CdprJE6c0b1BAkpgp5J+8bRvFTysgj/cI0j0rXYLbCBXx4eRU2v79icYasKzrzg9AELPmLSNpjkK08WxKAd87YX3dGD5JK+M+B+5ZBQuv
zt1SZPAHrxNWATAUjH5IrNJnEXTWcV8/vwJNJe4gxEQfOjx698UpvwYPEiEAAADZQZokbEFP5ES0mHZ0ANW9gWcAz/4bQC7w8tBURuMKLtig4M8GCfS86aV0EPHM9sVcEBCMnXNnxkEdPdmDA6Yba6
7TXIa0QrX7+3bua8FYgKUZAtEkoYy/weUBR33v9K0n1iRNP6h/un6Lly3Kkf1GjoUXiGHbikvh30UVZxJwK7y7gadQLIkYEY5jbSOkPKg+hsy6bi4f6Rg/QPDIWi4R6eBxw5jtJwB2l7nuh1noGbwa
B7pF5b3MiVsqwQ0JOIn5e0c4y5zbOkTBF5qaS3p4utNWZNySyaOpgAAAAD5BnkJ4gh9XM/XToGvrvzWIgBWMK0Yt7+GKbupEf21lGxfMEMftpLp6w58lCJPctY5DtYXbit5FcOUdAygLMQAAAAwBnm
F0Q/8uQ8ENOBgAAAASAZ5jakP/Luqyjdgy1xgBAiHJAAAA7kGaaEmoQWiZTAgn/4cMaOPzztwpqcAFqVwOH/8PsB4N2lHQ7hjUa42bJ6HxgqydEcfPYjJN//OkOkY9pE2+p846YEJZ/6N6Zl1RQOZF
rNfosgI7z35wZpCUhlRri6SGNVEZJfqxg7xdT/4Lf4wl3GfiK2uaY+ems8OG8wipjLqxbFotv3sol4mE15Q5+vixpRsk332oQUZGyOUzT5Ur4/76K2KJoqA/2/jsX7iW7CsrDuBzzD8JaAzq1BHA43
g8mI4sqEHn0s5OU2cD7Cq2Py0tMNmZphsGnIXxB07nDoypp/vIbm7DL8Egzf9p0sEAAAA3QZ6GRREsEP9XM+E7kJQALY7Z/+RcvIBku/2UwKE/Wfn+WQ85h02gTrZTyD62wM2reZ8Ru0elUQAAABIB
nqV0Q/8vc56enOoYH2XAXoEAAAASAZ6nakP/H8G7GZtr34km6osgAAABDEGarEmoQWyZTAgn/4cDDYk8KxnCVCgACVgWj7NUnFsw61/cCgefgFTcJ+/v55SZmr1M+tOcGOdeZSu17th/hkiqxAwUom
K8DjT7rRKmnS2xfYO4H976BCPAcIlEHZNnL/i8nbSJejnw1ubUq+ErO3l5OKY9JhKmGqDN4NB3560VAna4eqMjoCWe27+WaQwqtTijjU2dmAyZr0McpHkWe2VEoslhhdciK2acnla3ZwDvj8zPXU78
7OwIM+yq+AZstHkZeQRRabKRVTO3W+o8VqI9hgYdn1Q9HdLEXnwGprLkAoDoQQiMkI2gbxDgTcpJL+/G9AgqT4cHV7OEL/LaXDCIU1zLIhW57KNpK6cAAAA7QZ7KRRUsEP9XMvtd4/YKvuSIhnb/1G
wA1e5LSt4QvSeqxvtOV295K51Ric9ko2LZDKQhmjd1rxT2hWsAAAATAZ7pdEP/IeyTP0c8ncZtOaYW1AAAABABnutqQ/8fwbsMlCVZ2uXAAAABA0Ga8EmoQWyZTAgn/4cC5YOAA2ViMZ9dNpgIdaHc
JofzP3+XMCxass9Pdev08/wd+/dN9SA/uGIos0dhpKVUSXHzFKpnQ0pAwKCvSxgqJJduX/OW6Ia8h5TdN2Kt72SzoVuA8+2AbolfgsiLiAmNOQjQPRaDK4IZSHTC4HXEkPUiY9DzLJzLhoTDdy5Kwn
ADVigH1zFLUthLSXq9LbaSmLpR6DFWIHktxOsJbDoUHjvLjdu6foxU00QSj/71FFLfkK/jXUygBlXN47AXhRRCuQCPeEiXwkhb+ly3f0dR4z7PKEy8+G10XQfh8Dtf+5xVys9AWxdg6BaZCoBUnFIc
D1RO0uEAAAA+QZ8ORRUsEP9XMv6yf+jMrhEa+wAsgApn5hltf/vWzhTVKZfVrrPQ9kGHbKQq+iBpF98E+kPYdV2QySiDaIEAAAAMAZ8tdEP/H8G6UStzAAAADQGfL2pD/yGfBqIAf6IAAADoQZs0Sa
hBbJlMCCX/AAUoQij6oAJXBWGKLsj07Z8RTRfjAPHVwA0D2//KXA4z2jiG3DgK/com6MPIGKy97vSJq3UIiMXu6WGCYVrLzHICZMRRuSH/Aoy2LbsIfGXfTcIbe3et+f2+L/g6zI5tbnDWjpzbbeEe
mC0Jo9W+RS/ABfvWNWf1APP7xZxsAIorYzRnHEOJTbLWdKiFTkOXbP6G5Nmqudxa/iH15HmUfbJ+U2MpG+UTW0t3a/T31BDNaODxGWNIm1c9pVGtB2CovXuAeMIF3bOPx0w4gw77CNhiYRsCbh10jG
O5YAAAADtBn1JFFSwQ/1cy/rJ/77Mil6WpYhYQAVpBj6EzyJHKm/ZOY0MI09AUnPYMOTSl31F187j432lb7oTMQQAAAAwBn3F0Q/8fwboCQboAAAASAZ9zakP/IdsCXAXC9gFtoxioAAAAv0GbeEmo
QWyZTAh//wApKWUnL4mYgMDpgBXdBSvnj6K7UZRnqWWaSxlRIHf/ekv/CNT/lqMFdeovH9Jg3YXPsH7cC4gDMUUmgrJKndZeyEtF2B5V615Vi7Mgjthwg4X3gC9g2Jr4p+NY6U1IZ8975CWlAbE+LB
+rtJyrMYpD4DS2HVKqKdDIZPlFopzd5Xrlg7rF/vQZ3XENTmHsS7FKONgFYe/FH2cO82WtSa2gV19uw/B6VxQWt2aWnRGgOP6dAAAANUGflkUVLBD/VzLb8E/PpORJ3qClf+AD+3MPn1i/TIipatXK
BzmNDRkHEFrhpRCofFjC2ss8AAAADgGftXRD/x9gb/W5EyIJAAAAFgGft2pD/xx0utHmYsyhgACCBn8X+TEAAARnbW9vdgAAAGxtdmhkAAAAAAAAAAAAAAAAAAAD6AAAE4gAAQAAAQAAAAAAAAAAAA
AAAAEAAAAAAAAAAAAAAAAAAAABAAAAAAAAAAAAAAAAAABAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAgAAA5F0cmFrAAAAXHRraGQAAAADAAAAAAAAAAAAAAABAAAAAAAAE4gAAAAAAAAA
AAAAAAAAAAAAAAEAAAAAAAAAAAAAAAAAAAABAAAAAAAAAAAAAAAAAABAAAAAAKAAAABaAAAAAAAkZWR0cwAAABxlbHN0AAAAAAAAAAEAABOIAAAQAAABAAAAAAMJbWRpYQAAACBtZGhkAAAAAAAAAA
AAAAAAAAAoAAAAyABVxAAAAAAALWhkbHIAAAAAAAAAAHZpZGUAAAAAAAAAAAAAAABWaWRlb0hhbmRsZXIAAAACtG1pbmYAAAAUdm1oZAAAAAEAAAAAAAAAAAAAACRkaW5mAAAAHGRyZWYAAAAAAAAA
AQAAAAx1cmwgAAAAAQAAAnRzdGJsAAAAwHN0c2QAAAAAAAAAAQAAALBhdmMxAAAAAAAAAAEAAAAAAAAAAAAAAAAAAAAAAKAAWgBIAAAASAAAAAAAAAABFUxhdmM2MC4zMS4xMDIgbGlieDI2NAAAAA
AAAAAAAAAAGP//AAAANmF2Y0MBZAAK/+EAGWdkAAqs2UKN+TARAAADAAEAAAMACg8SJZYBAAZo6+Dksiz9+PgAAAAAEHBhc3AAAAABAAAAAQAAABRidHJ0AAAAAAAAFpYAABaWAAAAGHN0dHMAAAAA
AAAAAQAAABkAAAgAAAAAFHN0c3MAAAAAAAAAAQAAAAEAAADYY3R0cwAAAAAAAAAZAAAAAQAAEAAAAAABAAAoAAAAAAEAABAAAAAAAQAAAAAAAAABAAAIAAAAAAEAACgAAAAAAQAAEAAAAAABAAAAAA
AAAAEAAAgAAAAAAQAAKAAAAAABAAAQAAAAAAEAAAAAAAAAAQAACAAAAAABAAAoAAAAAAEAABAAAAAAAQAAAAAAAAABAAAIAAAAAAEAACgAAAAAAQAAEAAAAAABAAAAAAAAAAEAAAgAAAAAAQAAKAAA
AAABAAAQAAAAAAEAAAAAAAAAAQAACAAAAAAcc3RzYwAAAAAAAAABAAAAAQAAABkAAAABAAAAeHN0c3oAAAAAAAAAAAAAABkAAAYjAAAA3QAAAEIAAAAQAAAAFgAAAPIAAAA7AAAAFgAAABYAAAEQAA
AAPwAAABcAAAAUAAABBwAAAEIAAAAQAAAAEQAAAOwAAAA/AAAAEAAAABYAAADDAAAAOQAAABIAAAAaAAAAFHN0Y28AAAAAAAAAAQAAADAAAABidWR0YQAAAFptZXRhAAAAAAAAACFoZGxyAAAAAAAA
AABtZGlyYXBwbAAAAAAAAAAAAAAAAC1pbHN0AAAAJal0b28AAAAdZGF0YQAAAAEAAAAATGF2ZjYwLjE2LjEwMA==
'@)
[IO.File]::WriteAllBytes("$all\j film.mp4",$film)
# 1000 different pictures outside the user's own folders: each one is allowed to the page for itself.
foreach($d in 0..9){ New-Item -ItemType Directory "$keep\p$d" -Force | Out-Null; foreach($i in 0..99){ Picture ("$keep\p$d\{0:d3}.png" -f $i) 640 400 ($d*100+$i) } }
$menu="$env:APPDATA\Microsoft\Windows\Start Menu\Programs\fzlong"; New-Item -ItemType Directory $menu -Force | Out-Null
$shell=New-Object -ComObject WScript.Shell
$exes=@(Get-ChildItem C:\Windows\System32\*.exe | Select-Object -First 200 | % FullName)
$script:apps=0
# A program comes, another goes: the list, its cache and the icons follow.
function NewApp { $script:apps++; $l=$shell.CreateShortcut("$menu\fzapp $apps.lnk"); $l.TargetPath=$exes[$apps % $exes.Count]; $l.Arguments="--$apps"; $l.Save(); if($apps -gt 5){ Remove-Item "$menu\fzapp $($apps-5).lnk" -ea 0 } }

# --- a window that never stands still, for the glass to draw
$mover=@'
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
$f=[Windows.Forms.Form]::new(); $f.StartPosition='Manual'; $f.Size=[Drawing.Size]::new(500,400); $f.Text='mover'; $f.BackColor='Orange'
$l=[Windows.Forms.Label]::new(); $l.Text='moving text'; $l.Font=[Drawing.Font]::new('Arial',40); $l.AutoSize=$true; $f.Controls.Add($l)
$t=[Windows.Forms.Timer]::new(); $t.Interval=15; $script:n=0; $t.add_Tick({ $script:n++; $f.Location=[Drawing.Point]::new([int](250+200*[math]::Sin($script:n/40)),[int](180+120*[math]::Cos($script:n/33))); $f.BackColor=[Drawing.Color]::FromArgb(255,$script:n%256,140,60) }); $t.Start()
[Windows.Forms.Application]::Run($f)
'@
Set-Content "$keep\mover.ps1" $mover -Encoding utf8
$m=Start-Process pwsh -ArgumentList '-NoProfile','-WindowStyle','Hidden','-STA','-File',"$keep\mover.ps1" -PassThru
Start-Sleep 5
Launch
"Windows $([Environment]::OSVersion.Version), $env:NUMBER_OF_PROCESSORS processors; launcher shown: $(Shown)"

$script:table=[Collections.Generic.List[object]]::new()
function Measure-Now($minute,$what){
 $p.Refresh(); if($p.HasExited){ "THE LAUNCHER HAS ENDED after $minute minutes, code $($p.ExitCode)"; Get-Content err.txt -Tail 5; return }
 $r=[ordered]@{ min=$minute; did=$what; priv=MB $p.PrivateMemorySize64; ws=MB $p.WorkingSet64; hnd=$p.HandleCount; gdi=[N.G]::GetGuiResources($p.Handle,0); usr=[N.G]::GetGuiResources($p.Handle,1); thr=$p.Threads.Count }
 $views=Views; $pids=@($p.Id)+@($views | % ProcessId)
 foreach($k in 'browser','renderer','gpu-process','utility','crashpad-handler'){ $r["$k"]=@(0,0,0,0) }
 foreach($v in $views){ $k=if($v.CommandLine -match '--type=([\w-]+)'){ $Matches[1] }else{ 'browser' }; if(!$r.Contains($k)){ $r[$k]=@(0,0,0,0) }
  $q=Get-Process -Id $v.ProcessId -ea 0; if($q){ $o=$r[$k]; $r[$k]=@(($o[0]+(MB $q.PrivateMemorySize64)),($o[1]+(MB $q.WorkingSet64)),($o[2]+$q.HandleCount),($o[3]+$q.Threads.Count)) } }
 $gpu=@(Get-CimInstance Win32_PerfFormattedData_GPUPerformanceCounters_GPUProcessMemory -ea 0 | ? { $_.Name -match '^pid_(\d+)_' -and $pids -contains [int]$Matches[1] })
 $r['gpuMB']=if($gpu){ MB (($gpu | Measure-Object DedicatedUsage -Sum).Sum + ($gpu | Measure-Object SharedUsage -Sum).Sum) }else{ -1 }
 $local="$env:LOCALAPPDATA\$id"
 $r['icons']=Folder "$local\icons"; $r['iconN']=@(Get-ChildItem "$local\icons" -File -ea 0).Count; $r['profile']=Folder "$local\EBWebView"
 $r['local']=Folder $local; $r['config']=[math]::Round((Get-ChildItem "$env:APPDATA\$id" -Recurse -File -ea 0 | Measure-Object Length -Sum).Sum/1KB,1)
 $script:table.Add($r)
 $four={ param($a) "$($a[0])/$($a[1])/$($a[2])/$($a[3])" }
 "{0,3} {1,-8}|{2,6} {3,6} {4,5} {5,4} {6,4} {7,3} |{8,-20}|{9,-20}|{10,-20}|{11,-20}|{12,6} |{13,5} {14,4} {15,6} {16,6} {17,5}" -f $r.min,$r.did,$r.priv,$r.ws,$r.hnd,$r.gdi,$r.usr,$r.thr,(& $four $r.browser),(& $four $r.renderer),(& $four $r.'gpu-process'),(& $four $r.utility),$r.gpuMB,$r.icons,$r.iconN,$r.profile,$r.local,$r.config
}
"min did     | priv MB  ws  hnd  gdi  usr thr |browser p/ws/hnd/thr|renderer            |gpu process         |utility             |gpu MB|icons   n profil  local confKB"

$script:summons=0; $script:queries=0; $script:previews=0; $script:saves=0
$clock=[Diagnostics.Stopwatch]::StartNew(); $script:end=0
function Left { $clock.Elapsed.TotalSeconds -lt $script:end }
function Do-Summons { Away; while(Left){ HotKey; Start-Sleep -m 130; if(!(Shown)){ continue }; $script:summons++; HotKey; Start-Sleep -m 90 }; Away }
function Do-Typing { Summon
 $words='n','note','we','calc','f note','g cat','set','fzapp','xyz','p'
 for($i=0; Left; $i++){ K 0x11 $false; Key 0x41; K 0x11 $true; Txt $words[$i % $words.Count]; $script:queries++; Start-Sleep -m 350
  if($i % 4 -eq 0){ Paste "$all\"; Start-Sleep -m 500; foreach($k in 1..10){ if(Left){ Key 0x28; $script:previews++; Start-Sleep -m 500 } } }
  if($i % 4 -eq 2){ Paste "$keep\p$($script:round % 10)\"; Start-Sleep -m 500; foreach($k in 1..60){ if(Left){ K 0x28 $false; K 0x28 $true; $script:previews++; Start-Sleep -m 170 } } } }
 Away }
function Do-Folders { $places='C:\Windows\System32\','C:\Windows\','C:\','C:\Program Files\','C:\Windows\Fonts\'
 for($i=0; Left; $i++){ Summon; Paste $places[$i % $places.Count]; Start-Sleep -m 600; Key 0x28; Key 0x28; Start-Sleep -m 400
  K 0x11 $false; Key 0xBC; K 0x11 $true; Start-Sleep -m 400
  try { $save=(Top).FindFirst('Descendants',[Windows.Automation.PropertyCondition]::new($E::AutomationIdProperty,'settings-save')); $save.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern).Invoke(); $script:saves++ } catch { Key 0x1B; Summon }
  Start-Sleep -m 500; Away; Start-Sleep -m 200 } }
Measure-Now 0 'started'
$did=0; $script:round=0
while($did -lt $minutes){
 foreach($what in 'summons','typing','folders','hidden'){
  $did++; $script:end=$did*60-8; NewApp
  switch($what){ 'summons'{ Do-Summons } 'typing'{ Do-Typing } 'folders'{ Do-Folders } 'hidden'{ Away; while(Left){ Start-Sleep 1 } } }
  Measure-Now $did $what
  if($p.HasExited){ $did=$minutes }
  while($clock.Elapsed.TotalSeconds -lt $did*60){ Start-Sleep -m 200 }
 }
 $script:round++
}
"", "done: $summons summons, $queries searches, $previews previews, $saves times settings saved, $apps new apps; visible at the end: $(Shown)"
"", "the hidden minutes, first and last, and the growth in each round of 4 minutes over the second half:"
$hidden=@($table | ? { $_.did -eq 'hidden' })
if($hidden.Count -ge 2){
 $late=@($hidden | Select-Object -Last ([math]::Max(2,[math]::Ceiling($hidden.Count/2))))
 $show={ param($name,$get) $first=& $get $hidden[0]; $last=& $get $hidden[-1]; $step=((& $get $late[-1])-(& $get $late[0]))/($late.Count-1); "  {0,-22} {1,8} -> {2,8}   {3,8:n2} a round" -f $name,$first,$last,$step }
 foreach($k in 'priv','ws','hnd','gdi','usr','thr','gpuMB','icons','iconN','profile','local','config'){ & $show $k { param($r) $r[$k] } }
 foreach($k in 'browser','renderer','gpu-process','utility'){ foreach($n in 0..3){ & $show "$k $(('private','ws','handles','threads')[$n])" { param($r) $r[$k][$n] } } }
}
"", "largest things in the profile:"
Get-ChildItem "$env:LOCALAPPDATA\$id" -Recurse -File -Force -ea 0 | Group-Object { ($_.DirectoryName -replace '^.*fromzero-launcher\\?','') } | % { [pscustomobject]@{ MB=MB (($_.Group | Measure-Object Length -Sum).Sum); n=$_.Count; dir=$_.Name } } | Sort-Object MB -Descending | Select-Object -First 12 | % { "  {0,7} MB {1,5} files  {2}" -f $_.MB,$_.n,$_.dir }
"", "last lines of its log:"; Get-Content err.txt -Tail 6
"log lines: $(@(Get-Content err.txt).Count)"
Stop-Process $p,$m -Force -ea 0; Remove-Item $menu -Recurse -Force -ea 0
