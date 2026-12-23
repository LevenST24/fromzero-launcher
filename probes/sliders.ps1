. "$PSScriptRoot/probe-lib.ps1"
[Console]::OutputEncoding=[Text.Encoding]::UTF8
Add-Type -AssemblyName System.Drawing
Add-Type -Namespace Q -Name S -MemberDefinition @'
[DllImport("user32.dll")] public static extern bool SystemParametersInfoW(uint a, int b, IntPtr c, uint d);
[DllImport("shell32.dll")] public static extern int SHSetKnownFolderPath(ref Guid id, uint f, IntPtr t, [MarshalAs(UnmanagedType.LPWStr)] string p);
[DllImport("user32.dll")] public static extern bool SetCaretBlinkTime(uint t);
[DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr w);
[DllImport("user32.dll")] public static extern IntPtr SetProcessDpiAwarenessContext(IntPtr c);
'@
$S='C:\fzshot'; New-Item -ItemType Directory -Force $S | Out-Null; $out="$PWD\pics"; New-Item -ItemType Directory -Force $out | Out-Null
function Combo { foreach($k in $args){ K $k $false }; $r=@($args); [array]::Reverse($r); foreach($k in $r){ K $k $true }; Start-Sleep -m 200 }
function Paste($t){ foreach($i in 1..5){ Set-Clipboard -Value $t; if((Get-Clipboard -Raw) -eq $t){ break }; Start-Sleep -m 200 }; Combo 0x11 0x56 }
function Fill($t){ Combo 0x11 0x41; if($t){ Paste $t }else{ Key 0x2E }; Start-Sleep -m 900 }
# Own folders without the machine's user name in their path
$known=@{'文档'='FDD39AD0-238F-46AF-ADB4-6C85480369C7';'桌面'='B4BFCC3A-DB2C-424C-B029-7FE99A87C641';'下载'='374DE290-123F-4565-9164-39C4925E467B';'图片'='33E28130-4E1E-4676-835A-98395C3BC3BB'}
foreach($n in $known.Keys){ $d="C:\我的文件\$n"; New-Item -ItemType Directory -Force $d | Out-Null; $g=[Guid]$known[$n]; "known folder ${n}: $([Q.S]::SHSetKnownFolderPath([ref]$g,0,[IntPtr]::Zero,$d))" }
Copy-Item "$PSScriptRoot\files\*" 'C:\我的文件\文档'; Move-Item 'C:\我的文件\文档\旅行封面.jpg' 'C:\我的文件\图片'; Move-Item 'C:\我的文件\文档\旅行照片.zip' 'C:\我的文件\下载'
# Windows' own programs under the names a Chinese Windows gives them (this machine is English)
$menu="$env:ProgramData\Microsoft\Windows\Start Menu\Programs"; $sh=New-Object -ComObject WScript.Shell
$own=[ordered]@{'文件资源管理器'='explorer.exe';'记事本'='System32\notepad.exe';'计算器'='System32\calc.exe';'画图'='System32\mspaint.exe';'任务管理器'='System32\Taskmgr.exe';'命令提示符'='System32\cmd.exe';'控制面板'='System32\control.exe';'写字板'='write.exe';'字符映射表'='System32\charmap.exe';'资源监视器'='System32\resmon.exe'}
foreach($n in $own.Keys){ $t="$env:WINDIR\$($own[$n])"; if(Test-Path $t){ $l=$sh.CreateShortcut("$S\new.lnk"); $l.TargetPath=$t; $l.Save(); [IO.File]::Move("$S\new.lnk","$menu\$n.lnk",$true) }else{ "not here: $n" } }
foreach($n in 'Calculator','Notepad','Paint','Character Map'){ Get-ChildItem $menu -Recurse -Filter "$n.lnk" | Remove-Item }
"start menu:"; Get-ChildItem $menu,"$env:APPDATA\Microsoft\Windows\Start Menu\Programs" -Recurse -Filter *.lnk -ea 0 | % { "  $($_.FullName)" }
"caret: $([Q.S]::SetCaretBlinkTime([uint32]::MaxValue))"; SetRes 1920 1080; "scale: $([Q.S]::SystemParametersInfoW(0x9F,2,[IntPtr]::Zero,1))"; Start-Sleep 3
Set-Content "$S\at.txt" 0; Copy-Item "$PSScriptRoot\wall.png" $S
@"
Add-Type -AssemblyName System.Windows.Forms,System.Drawing
Add-Type -Namespace Q -Name D -MemberDefinition '[DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr c);'
[void][Q.D]::SetProcessDpiAwarenessContext([IntPtr]-4)
Add-Type -ReferencedAssemblies System.Windows.Forms,System.Drawing -TypeDefinition 'using System;using System.Drawing;using System.Windows.Forms;public class Back:Form{public Bitmap B;public int At;public Back(){DoubleBuffered=true;}protected override void OnPaint(PaintEventArgs e){int x=-(At%B.Width);while(x<Width){e.Graphics.DrawImageUnscaled(B,x,-60);x+=B.Width;}}}'
`$f=[Back]::new(); `$i=[Drawing.Image]::FromFile('$S\wall.png'); `$f.B=[Drawing.Bitmap]::new(`$i.Width,`$i.Height); `$g=[Drawing.Graphics]::FromImage(`$f.B); `$g.DrawImage(`$i,0,0,`$i.Width,`$i.Height)
`$f.FormBorderStyle='None'; `$f.StartPosition='Manual'; `$f.Bounds=[Drawing.Rectangle]::new(0,0,1920,1080); `$f.ShowInTaskbar=`$false
`$t=[Windows.Forms.Timer]::new(); `$t.Interval=15; `$t.add_Tick({ try{ `$n=[int][IO.File]::ReadAllText('$S\at.txt') }catch{ return }; if(`$n -ne `$f.At){ `$f.At=`$n; `$f.Refresh(); [IO.File]::WriteAllText('$S\shown.txt',`$n) } }); `$t.Start(); [Windows.Forms.Application]::Run(`$f)
"@ | Set-Content back.ps1 -Encoding utf8BOM
$b=Start-Process powershell -PassThru -WindowStyle Hidden -ArgumentList '-NoProfile','-ExecutionPolicy','Bypass','-File',"$PWD\back.ps1"; Start-Sleep 4
function Grab($name,$ext='png'){
 Set-Content "$S\free" x; foreach($i in 1..80){ if(Test-Path "$S\ready"){break}; Start-Sleep -m 15 }; Start-Sleep -m 90
 $r=[N.U+R]::new(); [void][N.U]::GetWindowRect($h,[ref]$r); $m=72; $w=$r.Rt-$r.L+2*$m; $q=$r.B-$r.T+2*$m
 $bmp=[Drawing.Bitmap]::new($w,$q); $g=[Drawing.Graphics]::FromImage($bmp); $g.CopyFromScreen($r.L-$m,$r.T-$m,0,0,$bmp.Size); $g.Dispose()
 if($ext -eq 'png'){ $bmp.Save("$out\$name.png",[Drawing.Imaging.ImageFormat]::Png) }else{ $c=[Drawing.Imaging.ImageCodecInfo]::GetImageEncoders() | ? MimeType -eq 'image/jpeg'; $e=[Drawing.Imaging.EncoderParameters]::new(1); $e.Param[0]=[Drawing.Imaging.EncoderParameter]::new([Drawing.Imaging.Encoder]::Quality,[long]95); $bmp.Save("$out\$name.jpg",$c,$e) }
 $bmp.Dispose(); Remove-Item "$S\free"; foreach($i in 1..80){ if(!(Test-Path "$S\ready")){break}; Start-Sleep -m 15 } }
function Up { if(![N.U]::IsWindowVisible($h)){ HotKey; Start-Sleep 1 } }

$cfg="$env:APPDATA\com.levenst.fromzero-launcher\settings.json"
$start=$null
function Shot($name,$key,$value){ Stop-Process -Name fromzero-launcher -Force -ea 0; Start-Sleep -m 500; $j=$start | ConvertFrom-Json; if($key){ $j.glass_settings | Add-Member -Force $key $value }; [IO.File]::WriteAllText($cfg,($j | ConvertTo-Json -Depth 6))
 $script:p=Start-Process out/fromzero-launcher.exe -PassThru -RedirectStandardError err.txt; foreach($i in 1..100){ Start-Sleep -m 100; $p.Refresh(); if($p.MainWindowTitle -eq 'FromZero Launcher'){ break } }; $script:h=$p.MainWindowHandle; Start-Sleep -m 2200; [void][N.U]::SetCursorPos(1910,1070); Up; Start-Sleep -m 300; Fill 'js'; Grab $name 'jpg' }
Launch; Key 0x1B; HotKey; Start-Sleep 1; Combo 0x11 0xBC; Start-Sleep 1; [void]0
$r=[N.U+R]::new(); [void][N.U]::GetWindowRect($h,[ref]$r); if(!(Test-Path $cfg)){ foreach($i in 1..12){ Key 0x09 }; "no settings file yet" }
Stop-Process -Id $p.Id -Force; Start-Sleep 1
$all=@(,@('strength',0,60))
if(!(Test-Path $cfg)){ New-Item -ItemType Directory -Force (Split-Path $cfg) | Out-Null; $start='{"glass_settings":{"style_version":9}}' }else{ $start=Get-Content $cfg -Raw }
Shot 'zero' $null $null; Shot 'zero-again' $null $null
foreach($row in @(,@('strength',0,60))){ $k=$row[0]; foreach($at in 1,2){ $v=$row[$at]; Shot "$k-$at" $k $v }; $k }
foreach($pair in @(@('shadow_opacity',1.0,'shadow_spread',50),@('shadow_opacity',0.5,'shadow_spread',20))){ $keep=$start; $j=$start | ConvertFrom-Json; $j.glass_settings | Add-Member -Force $pair[2] $pair[3]; $script:start=$j | ConvertTo-Json -Depth 6; Shot "shadow-$($pair[3])" $pair[0] $pair[1]; $script:start=$keep }
Stop-Process -Name fromzero-launcher -Force -ea 0; Stop-Process -Id $b.Id -Force
