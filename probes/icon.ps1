. "$PSScriptRoot/probe-lib.ps1"
Add-Type -AssemblyName System.Drawing
Add-Type -Namespace Q -Name S -MemberDefinition '[DllImport("user32.dll")] public static extern bool SystemParametersInfoW(uint a, int b, IntPtr c, uint d);[DllImport("shell32.dll", CharSet=CharSet.Unicode)] public static extern uint ExtractIconExW(string f, int i, IntPtr[] l, IntPtr[] s, uint n);[DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern uint PrivateExtractIconsW(string f, int i, int x, int y, IntPtr[] h, IntPtr id, uint n, uint fl);'
$out="$PWD\pics"; New-Item -ItemType Directory -Force $out | Out-Null
function Shot($name,$x,$y,$w,$q){ $b=[Drawing.Bitmap]::new($w,$q); $g=[Drawing.Graphics]::FromImage($b); $g.CopyFromScreen($x,$y,0,0,$b.Size); $b.Save("$out\$name.png"); $g.Dispose(); $b.Dispose() }
function Screen { [Windows.Forms.SystemInformation]::PrimaryMonitorSize }
$dir='C:\FromZero'; New-Item -ItemType Directory -Force $dir | Out-Null; Copy-Item out\* $dir; Get-ChildItem $dir | % { "$($_.Name) $($_.Length)" }
$exe="$dir\fromzero-launcher.exe"; $setup=(Get-ChildItem $dir -Filter *setup.exe).FullName
foreach($f in $exe,$setup){ foreach($s in 16,32,256){ $h2=[IntPtr[]]::new(1); $n=[Q.S]::PrivateExtractIconsW($f,0,$s,$s,$h2,[IntPtr]::Zero,1,0); if($h2[0] -ne [IntPtr]::Zero){ [Drawing.Icon]::FromHandle($h2[0]).ToBitmap().Save("$out\own-$(if($f -eq $exe){'exe'}else{'setup'})-$s.png") }; "$(Split-Path $f -Leaf) $s -> $n" } }
SetRes 1920 1080
function Theme($light){ $k='HKCU:\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize'; Set-ItemProperty $k SystemUsesLightTheme $light -Type DWord; Set-ItemProperty $k AppsUseLightTheme $light -Type DWord; Stop-Process -Name explorer -Force; Start-Sleep 6; if(!(Get-Process explorer -ea 0)){ Start-Process explorer; Start-Sleep 5 } }
function Promote { foreach($k in Get-ChildItem 'HKCU:\Control Panel\NotifyIconSettings' -ea 0){ $v=Get-ItemProperty $k.PSPath; if($v.ExecutablePath -like '*fromzero*'){ Set-ItemProperty $k.PSPath IsPromoted 1 -Type DWord; "promoted $($v.ExecutablePath)" } } }
@"
Add-Type -AssemblyName System.Windows.Forms,System.Drawing
`$f=[Windows.Forms.Form]::new(); `$f.Text='icon'; `$f.StartPosition='Manual'; `$f.Location='1500,100'; `$f.Icon=[Drawing.Icon]::new('$PWD\src-tauri\icons\icon.ico'); [Windows.Forms.Application]::Run(`$f)
"@ | Set-Content form.ps1 -Encoding utf8BOM
Launch $exe; Promote
$q=Start-Process $setup -PassThru; Start-Sleep 3
foreach($scale in 0,2){
 if($scale){ "scale: $([Q.S]::SystemParametersInfoW(0x9F,$scale,[IntPtr]::Zero,1))"; Start-Sleep 3; Stop-Process -Id $p.Id -Force -ea 0; Start-Sleep 1; Launch $exe }
 foreach($light in 0,1){ Theme $light; Start-Process explorer $dir; Start-Sleep 5; $s=Screen; "screen $($s.Width)x$($s.Height)"
  Shot "s$scale-l$light" 0 0 $s.Width $s.Height; Get-Process explorer | % { "explorer $($_.Id)" } } }
"alive: $(!$p.HasExited)"
