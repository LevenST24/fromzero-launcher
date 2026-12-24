. "$PSScriptRoot/probe-lib.ps1"
Add-Type -AssemblyName System.IO.Compression.FileSystem; [Text.Encoding]::RegisterProvider([Text.CodePagesEncodingProvider]::Instance); $d=[Environment]::GetFolderPath('MyDocuments')
$ja="はじめに`r`nこの度はお買い上げいただき、誠にありがとうございます。`r`n動作環境`r`nセーブデータの削除について"
[IO.File]::WriteAllBytes("$d\fzjapan.txt",[Text.Encoding]::GetEncoding(932).GetBytes($ja)); [IO.File]::WriteAllBytes("$d\fzchina.txt",[Text.Encoding]::GetEncoding(936).GetBytes("安装说明`r`n请先关闭杀毒软件，再运行安装程序。"))
$z=[IO.Compression.ZipFile]::Open("$d\fzzip.zip",'Create',[Text.Encoding]::GetEncoding(936)); foreach($n in '備份.txt','設備清單.txt','張學偉.txt','内侧.txt'){ [void]$z.CreateEntry($n) }; $z.Dispose()
$z=[IO.Compression.ZipFile]::Open("$d\fzjzip.zip",'Create',[Text.Encoding]::GetEncoding(932)); foreach($n in 'はじめに.txt','セーブデータ/01.dat'){ [void]$z.CreateEntry($n) }; $z.Dispose()
$p=Start-Process out/fromzero-launcher.exe -PassThru; Start-Sleep 14; $p.Refresh(); $h=$p.MainWindowHandle
foreach($q in 'taskmgr','pwsh','fzjapan','fzchina','fzzip','fzjzip'){ if(![N.U]::IsWindowVisible($h)){ HotKey; Start-Sleep 1 }; Txt $q; Start-Sleep 3; "== $q"; $E::FromHandle($h).FindAll('Descendants',$FzAll) | ? { $_.Current.ControlType.ProgrammaticName -match 'ListItem|Text' -and $_.Current.Name.Trim() } | % { "  $($_.Current.ControlType.ProgrammaticName.Substring(12)) $($_.Current.Name)" } | select -First 14; foreach($c in $q.ToCharArray()){ Key 8 } }
Stop-Process -Id $p.Id -Force
