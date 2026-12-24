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
# Files: finding by part of a name, pinyin and words; new, renamed and deleted ones; previews; opening; browsing.
Clean
[Text.Encoding]::RegisterProvider([Text.CodePagesEncodingProvider]::Instance); $utf8=[Text.UTF8Encoding]::new($false); $gbk=[Text.Encoding]::GetEncoding(936)
function Zip($zPath,$zParts,$zEnc){ $zOut=[IO.File]::Create($zPath); $zArc=[IO.Compression.ZipArchive]::new($zOut,[IO.Compression.ZipArchiveMode]::Create,$false,$zEnc)
 foreach($zName in $zParts.Keys){ $zPen=[IO.StreamWriter]::new($zArc.CreateEntry($zName).Open(),$utf8); $zPen.Write($zParts[$zName]); $zPen.Dispose() }; $zArc.Dispose(); $zOut.Dispose() }
$d='D:\'; if(![IO.Directory]::Exists($d)){ [void][IO.Directory]::CreateDirectory('C:\fzdrive'); subst Y: C:\fzdrive; $d='Y:\' }
$box1="$docs\会议资料"; $far="${d}学习资料"; $tree='C:\fz浏览'
foreach($n in $box1,$far,"$tree\第一层\第二层","$tree\空的","$tree\第十层"){ [void][IO.Directory]::CreateDirectory($n) }
$minutes="$box1\会议纪要 12月.txt"
[IO.File]::WriteAllText($minutes,"第一行：参加的人`r`n第二行：张三、李四`r`n",$utf8)
[IO.File]::WriteAllText("$down\购房合同.txt","甲方：王五`r`n乙方：赵六`r`n",$gbk)
[IO.File]::WriteAllText("$down\安装说明.md","# 安装说明`n`n1. 双击运行`n",$utf8)
[IO.File]::WriteAllText("$docs\成绩单.csv","姓名,语文,数学`r`n孙七,91,88`r`n",$gbk)
[IO.File]::WriteAllText("$far\高数笔记.txt","极限与连续",$utf8)
[IO.File]::WriteAllText("$tree\第一层\第二层\里面的文件.txt","到底了",$utf8)
Add-Type -AssemblyName System.Drawing
$bmp=[Drawing.Bitmap]::new(300,200); $gfx=[Drawing.Graphics]::FromImage($bmp); $gfx.Clear([Drawing.Color]::Red); $bmp.Save("$docs\风景照.png",[Drawing.Imaging.ImageFormat]::Png); $gfx.Dispose(); $bmp.Dispose()
Zip "$down\照片打包.zip" ([ordered]@{'旅行/第一天.txt'='a';'旅行/第二天.txt'='bb'}) $null
Zip "$down\老式打包.zip" ([ordered]@{'中文名字.txt'='a'}) $gbk        # as made by older Chinese programs
$x='<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'; $rel='http://schemas.openxmlformats.org/officeDocument/2006/relationships'; $pkg='http://schemas.openxmlformats.org/package/2006'
Zip "$docs\报告_2025.docx" ([ordered]@{
 '[Content_Types].xml'="$x<Types xmlns=`"$pkg/content-types`"><Default Extension=`"rels`" ContentType=`"application/vnd.openxmlformats-package.relationships+xml`"/><Override PartName=`"/word/document.xml`" ContentType=`"application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml`"/></Types>"
 '_rels/.rels'="$x<Relationships xmlns=`"$pkg/relationships`"><Relationship Id=`"rId1`" Type=`"$rel/officeDocument`" Target=`"word/document.xml`"/></Relationships>"
 'word/document.xml'="$x<w:document xmlns:w=`"http://schemas.openxmlformats.org/wordprocessingml/2006/main`"><w:body><w:p><w:r><w:t>年度总结</w:t></w:r></w:p><w:p><w:r><w:t>收入增长了</w:t></w:r><w:r><w:t>三成</w:t></w:r></w:p></w:body></w:document>" }) $null
$main='http://schemas.openxmlformats.org/spreadsheetml/2006/main'
Zip "$docs\工资表.xlsx" ([ordered]@{
 '[Content_Types].xml'="$x<Types xmlns=`"$pkg/content-types`"><Default Extension=`"rels`" ContentType=`"application/vnd.openxmlformats-package.relationships+xml`"/><Default Extension=`"xml`" ContentType=`"application/xml`"/></Types>"
 '_rels/.rels'="$x<Relationships xmlns=`"$pkg/relationships`"><Relationship Id=`"rId1`" Type=`"$rel/officeDocument`" Target=`"xl/workbook.xml`"/></Relationships>"
 'xl/workbook.xml'="$x<workbook xmlns=`"$main`" xmlns:r=`"$rel`"><sheets><sheet name=`"十二月`" sheetId=`"1`" r:id=`"rId1`"/></sheets></workbook>"
 'xl/_rels/workbook.xml.rels'="$x<Relationships xmlns=`"$pkg/relationships`"><Relationship Id=`"rId1`" Type=`"$rel/worksheet`" Target=`"worksheets/sheet1.xml`"/><Relationship Id=`"rId2`" Type=`"$rel/sharedStrings`" Target=`"sharedStrings.xml`"/><Relationship Id=`"rId3`" Type=`"$rel/styles`" Target=`"styles.xml`"/></Relationships>"
 'xl/styles.xml'="$x<styleSheet xmlns=`"$main`"><cellXfs count=`"2`"><xf numFmtId=`"0`"/><xf numFmtId=`"14`" applyNumberFormat=`"1`"/></cellXfs></styleSheet>"
 'xl/sharedStrings.xml'="$x<sst xmlns=`"$main`" count=`"4`" uniqueCount=`"4`"><si><t>姓名</t></si><si><t>实发工资</t></si><si><t>周八</t></si><si><t>发放日</t></si></sst>"
 'xl/worksheets/sheet1.xml'="$x<worksheet xmlns=`"$main`"><sheetData><row r=`"1`"><c r=`"A1`" t=`"s`"><v>0</v></c><c r=`"B1`" t=`"s`"><v>1</v></c><c r=`"C1`" t=`"s`"><v>3</v></c></row><row r=`"2`"><c r=`"A2`" t=`"s`"><v>2</v></c><c r=`"B2`"><v>8765.5</v></c><c r=`"C2`" s=`"1`"><v>45992</v></c></row></sheetData></worksheet>" }) $null
[IO.File]::WriteAllText("$docs\电子发票.pdf","%PDF-1.4`n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj`n2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj`n3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 300 400]/Resources<<>>>>endobj`ntrailer<</Root 1 0 R>>`n%%EOF",$utf8)
Boot

function Finds($zQuery,$zName,$zWhat){ Q $zQuery; Check "$zWhat ('$zQuery')" "a row '$zName'" { RowNames | ? { $_ -like "$zName *" } } { RowNames } 9 }
Part 'finding' {
 Finds '纪要' '会议纪要 12月.txt' 'found by a part of the name'
 Finds 'huiyi' '会议纪要 12月.txt' 'found by pinyin'
 Finds 'hyjy' '会议纪要 12月.txt' 'found by the first letters of the pinyin'
 Finds '2025 报告' '报告_2025.docx' 'found by two words in another order'
 Finds 'goufang' '购房合同.txt' 'found in Downloads by pinyin'
 Finds 'f 高数' '高数笔记.txt' "found on $d"
 Finds 'find gaoshu' '高数笔记.txt' "found on $d with find and pinyin"
 Q '合同'; Check 'a found file comes before the web search and is selected' 'selected: 购房合同.txt' { (Picked) -like '购房合同.txt *' } { "selected: $(Picked)"; RowNames }
}
# Each preview: what must be there.
function Shows($zName,[string[]]$zWords,$zWhat){ Q "f $zName"; $script:seen=''; $script:words=$zWords
 $zOk=Until { $script:seen=Preview; $script:seen -and !($script:words | ? { !$script:seen.Contains($_) }) } 9
 Say $zOk "preview of $zWhat" ($zWords -join ' + ') "'$(($script:seen -replace '\s+',' '))'; rows: $(@(RowNames | select -First 2) -join ' | ')" }
Part 'previews' {
 Shows '会议纪要' @('第一行：参加的人','张三、李四') 'a UTF-8 text'
 Shows '购房合同' @('甲方：王五','乙方：赵六') 'a GBK text'
 Shows '安装说明' @('# 安装说明','双击运行') 'a Markdown file'
 Shows '成绩单' @('姓名,语文,数学','孙七,91,88') 'a CSV file from Excel (GBK)'
 Shows '照片打包' @('ZIP','2 项','旅行/第一天.txt','旅行/第二天.txt') 'a zip'
 Shows '老式打包' @('中文名字.txt') 'a zip with GBK names'
 Shows '报告_2025' @('年度总结','收入增长了三成') 'a Word file'
 Shows '工资表' @('姓名','实发工资','周八','8765.5','2025') 'an Excel file (45992 is a day in 2025)'
}
Part 'previews of pictures and PDF' {
 Q 'f 风景照'; Check 'preview of a PNG' 'a picture wider than 100 px' { $i=One 'Image' '风景照.png'; $i -and $i.Cached.BoundingRectangle.Width -gt 100 } { "$(Preview)"; All 'Image' | % { "$($_.Cached.Name) $($_.Cached.BoundingRectangle)" } }
 Q 'f 电子发票'; Check 'preview of a PDF' 'a document inside the preview and no message' { $g=One 'Group' '预览'; $k=@(All $null $g | % { $_.Cached.ControlType.ProgrammaticName }); ($k -match 'Document|Pane') -and (Preview) -notmatch '失败|过大|无法|正在加载' } { "$(Preview)" } 10
 Q '合同'; Check 'after the PDF the keyboard is still with the search box' '购房合同.txt' { (Picked) -like '购房合同.txt *' } { "box: $(Box)"; RowNames }
}
function Opens($zPath,$zWhat){ $script:path=$zPath; $zOk=Until { Opened $script:path } 12; Say $zOk "$zWhat opens the file" "a program started with $zPath" "$(Vis); $(Footer); in front: $([N.V]::Title([N.U]::GetForegroundWindow()))"
 if($zOk){ Check 'the launcher is gone then' 'hidden' { !(IsUp) } { Vis } }; Opened $zPath | % { Stop-Process -Id $_.ProcessId -Force -ea 0 }; Start-Sleep 1 }
Part 'opening' {
 Q '会议纪要'; [void](Until { (Picked) -like '会议纪要*' }); Key 0x0D; Opens $minutes 'Enter'
 Summon; Check 'the box is empty after something was opened' "''" { (Box) -eq '' } { Box }
 Q '购房合同'; [void](Until { Rows | ? { $_.Cached.Name -like '购房合同.txt *' } })
 ClickOn (Rows | ? { $_.Cached.Name -like '购房合同.txt *' } | select -First 1); Start-Sleep 1
 Say (IsOpen) 'one click only selects' 'still open' (Vis)
 ClickOn (Rows | ? { $_.Cached.Name -like '购房合同.txt *' } | select -First 1) 2; Opens "$down\购房合同.txt" 'a double click'
}
Part 'Shift+Enter' {
 $script:sh=New-Object -ComObject Shell.Application; $script:was=@($sh.Windows() | % HWND)
 Q '会议纪要'; [void](Until { (Picked) -like '会议纪要*' }); Combo 0x10,0x0D
 $script:win=$null; $ok=Until { $script:win=$sh.Windows() | ? { $_.HWND -notin $script:was -and $_.Document.Folder.Self.Path -eq $box1 } | select -First 1; $script:win } 12
 Say $ok 'Shift+Enter opens the folder of the file' $box1 "$(@($sh.Windows() | % { $_.Document.Folder.Self.Path }) -join ' | '); $(Vis); $(Footer)"
 if($ok){ Check 'and the file is selected there' '会议纪要 12月.txt' { @($script:win.Document.SelectedItems() | % Path) -contains $minutes } { $script:win.Document.SelectedItems() | % Path }; $script:win.Quit() }
}
Part 'browsing' {
 Q "$tree\"; Check 'a folder is listed, the way up first, folders after it' '返回上级目录, 第一层, 第十层, 空的' { $r=@(RowNames); $r.Count -eq 4 -and $r[0] -like '返回上级目录*' -and ($r -join ' ') -match '第一层' } { RowNames }
 [void](Until { RowNames | ? { $_ -like '第一层 *' } }); foreach($i in 1..4){ if((Picked) -like '第一层 *'){ break }; Key 0x28 }
 Key 0x0D; Check 'Enter goes into the folder' "$tree\第一层\" { (Box) -eq "$tree\第一层\" -and (RowNames | ? { $_ -like '第二层 *' }) } { Box; RowNames }
 Key 0x23; Paste '第二'; Check 'what is typed after the path filters' 'only 第二层, selected' { @(RowNames).Count -eq 1 -and (Picked) -like '第二层 *' } { RowNames }
 Key 0x0D; Check 'and Enter goes on' '里面的文件.txt' { RowNames | ? { $_ -like '里面的文件.txt *' } } { Box; RowNames }
 Key 0x08; Check 'Backspace goes one folder up' "$tree\第一层\" { (Box) -eq "$tree\第一层\" } { Box }
 [void](Until { RowNames | ? { $_ -like '第二层 *' } }); Key 0x08; Check 'and one more' "$tree\" { (Box) -eq "$tree\" -and (RowNames | ? { $_ -like '第一层 *' }) } { Box; RowNames }
 [void](Until { (Picked) -like '返回上级目录*' }); Key 0x0D; Check 'Enter on the way up' 'C:\' { (Box) -eq 'C:\' } { Box }
 Q "$tree\空的\"; Check 'an empty folder shows only the way up' '返回上级目录' { @(RowNames).Count -eq 1 -and (RowNames) -like '返回上级目录*' } { RowNames }
 Q 'C:\fz没有这个\'; Check 'a folder that does not exist is named as that' '没有这个文件夹' { RowNames | ? { $_ -match '没有这个文件夹' } } { RowNames }
}
Part 'files that change while the launcher runs' {
 Q '采购清单'; $r=@(Rest); Say (!($r | ? { $_ -like '采购清单*' })) 'a file that does not exist yet is not found' 'none' ($r -join ' | ')
 Away; [IO.File]::WriteAllText("$docs\采购清单.txt",'苹果',$utf8); Start-Sleep 1
 Summon; $r=@(Rest); $script:stale=!($r | ? { $_ -like '采购清单.txt *' })
 Say (!$script:stale) 'summoned again with the same words still in the box, the new file is there' '采购清单.txt' ($r -join ' | ')
 Finds '采购清单' '采购清单.txt' 'typed again, the new file is found'
 Away; [IO.File]::Move("$docs\采购清单.txt","$docs\购物单.txt"); Start-Sleep 1
 Summon; $r=@(Rest); Say (!($r | ? { $_ -like '采购清单.txt *' })) 'renamed while hidden: the old name is gone when summoned again' 'no 采购清单.txt' ($r -join ' | ')
 Finds '购物单' '购物单.txt' 'found by its new name'
 Q '采购清单'; $r=@(Rest); Say (!($r | ? { $_ -like '采购清单.txt *' })) 'and not by the old one' 'no 采购清单.txt' ($r -join ' | ')
 Q '购物单'; [void](Until { (Picked) -like '购物单.txt *' }); [IO.File]::Delete("$docs\购物单.txt"); Key 0x0D
 Check 'Enter on a file deleted a moment ago says so' '文件不在了' { Names 'Text' | ? { $_ -match '文件不在了' } } { Footer; Vis } 5
 Away; Summon; $r=@(Rest); Say (!($r | ? { $_ -like '购物单.txt *' })) 'deleted: gone when summoned again' 'no 购物单.txt' ($r -join ' | ')
}
Finish
Remove-Item $box1,$far,$tree,"$down\购房合同.txt","$down\安装说明.md","$docs\成绩单.csv","$docs\风景照.png","$down\照片打包.zip","$down\老式打包.zip","$docs\报告_2025.docx","$docs\工资表.xlsx","$docs\电子发票.pdf" -Recurse -Force -ea 0
