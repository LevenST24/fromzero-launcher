. "$PSScriptRoot/probe-lib.ps1"
# The launcher as a new standard user named 张 三, installed in Program Files as the
# MSI does, in the session of runneradmin. Nothing exists in the profile yet.
function Paste($t){ Set-Clipboard $t; Start-Sleep -m 300; K 0x11 $false; Key 0x41; Key 0x56; K 0x11 $true; Start-Sleep 2 }
$who='张 三'; $pass='Fz-8kq!2pLm-77'; $id='com.levenst.fromzero-launcher'
net user $who $pass /add; net localgroup Users $who /add 2>$null
$cred=[pscredential]::new("$env:COMPUTERNAME\$who",(ConvertTo-SecureString $pass -AsPlainText -Force))
$sid=([Security.Principal.NTAccount]::new($env:COMPUTERNAME,$who)).Translate([Security.Principal.SecurityIdentifier]).Value
$app="$env:ProgramFiles\FromZero Launcher"; [void](New-Item -ItemType Directory $app -Force); Copy-Item out\fromzero-launcher.exe $app
$log='C:\fzlog'; [void](New-Item -ItemType Directory $log -Force); icacls $log /grant '*S-1-5-32-545:(OI)(CI)M' | Out-Null
$sys=Get-ItemProperty HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System
"EnableLUA=$($sys.EnableLUA) ConsentPromptBehaviorUser=$($sys.ConsentPromptBehaviorUser)"
# Whether the default profile has the key that login entries go to.
reg load HKU\fzdefault C:\Users\Default\NTUSER.DAT 2>&1 | Out-Null
"Run key in the default profile: $(Test-Path 'Registry::HKEY_USERS\fzdefault\Software\Microsoft\Windows\CurrentVersion\Run')"
[gc]::Collect(); reg unload HKU\fzdefault 2>&1 | Out-Null
$n=0
function LaunchAs { $script:n++; $script:p=Start-Process "$app\fromzero-launcher.exe" -Credential $cred -LoadUserProfile -WorkingDirectory $app -PassThru -RedirectStandardError "$log\err$n.txt"
 Start-Sleep 18; $p.Refresh(); $script:h=$p.MainWindowHandle; if($h -eq 0){ foreach($w in $E::RootElement.FindAll('Children',$FzAll)){ if($w.Current.ProcessId -eq $p.Id){ $script:h=[IntPtr]$w.Current.NativeWindowHandle } } }
 "start ${n}: running=$(!$p.HasExited) $(Vis)"; if([N.U]::GetForegroundWindow() -ne $h){ HotKey; Start-Sleep 1; "after the hotkey: $(Vis)" }
 Get-Content "$log\err$n.txt" | % { "   err: $_" } }
function OwnerOf($q){ $o=Invoke-CimMethod $q GetOwner; $o.User }
$before=@(Get-Process | % Id)
function NewOnes($what){ Start-Sleep 4; "[$what] programs of the user:"; Get-CimInstance Win32_Process | ? { $_.ProcessId -notin $before -and $_.Name -notmatch 'webview|fromzero|conhost|svchost' } | % { if((OwnerOf $_) -eq $who){ "   $($_.Name): $($_.CommandLine)" } }
 foreach($w in $E::RootElement.FindAll('Children',$FzAll)){ if($w.Current.ProcessId -notin $before -and $w.Current.ProcessId -ne $p.Id -and $w.Current.Name){ "   window: $($w.Current.Name)" } } }

'=== the first start, nothing in the profile'
LaunchAs
$at=(Get-ItemProperty "Registry::HKEY_LOCAL_MACHINE\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList\$sid").ProfileImagePath
"profile: $at; folders: $((Get-ChildItem $at -Directory | % Name) -join ', ')"
Look 'home page of a new user'
"Run key of the new user: $(Test-Path "Registry::HKEY_USERS\$sid\Software\Microsoft\Windows\CurrentVersion\Run")"
$data="$at\AppData\Local\$id"; "data: $((Get-ChildItem $data -Force | % Name) -join ', '); icons $(@(Get-ChildItem $data\icons -Filter *.png -ea 0).Count); apps $((Get-Content $data\apps_cache.json -Raw -Encoding utf8 | ConvertFrom-Json).Count)"
"settings: $((Get-ChildItem "$at\AppData\Roaming\$id" -ea 0 | % Name) -join ', ')"
Paste 'notepad'; Look 'an app from the start menu of all users'; Key 0x0D; NewOnes 'Enter on it'
Stop-Process $p -Force; Start-Sleep 2

'=== files in the profile, login entry, a program that needs administrator rights'
$docs="$at\Documents"; [void](New-Item -ItemType Directory $docs,"$at\Pictures" -Force)
$odd="100% & #1 + it's %TEMP% [a] 😀"
Set-Content -LiteralPath "$docs\zqa $odd.txt" 'text of the file' -Encoding utf8
Add-Type -AssemblyName System.Drawing
$b=[Drawing.Bitmap]::new(60,40); $b.Save("$log\a.png"); [IO.File]::Copy("$log\a.png","$at\Pictures\zqb $odd.png")
$pdf="%PDF-1.4`n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj`n2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj`n3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 200]>>endobj`ntrailer<</Root 1 0 R>>`n%%EOF"
[IO.File]::WriteAllText("$docs\zqc $odd.pdf",$pdf)
# A program that asks for administrator rights, in the start menu of all users.
Set-Content "$log\e.cs" 'class P{static void Main(){System.Threading.Thread.Sleep(20000);}}'
Set-Content "$log\e.manifest" '<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0"><trustInfo xmlns="urn:schemas-microsoft-com:asm.v3"><security><requestedPrivileges><requestedExecutionLevel level="requireAdministrator" uiAccess="false"/></requestedPrivileges></security></trustInfo></assembly>'
& C:\Windows\Microsoft.NET\Framework64\v4.0.30319\csc.exe /nologo "/win32manifest:$log\e.manifest" "/out:$app\zqelev.exe" "$log\e.cs"
$sh=New-Object -ComObject WScript.Shell; $l=$sh.CreateShortcut("$env:ProgramData\Microsoft\Windows\Start Menu\Programs\zqelev.lnk"); $l.TargetPath="$app\zqelev.exe"; $l.Save()
# A folder of the start menu that this user may not read.
$no="$env:ProgramData\Microsoft\Windows\Start Menu\Programs\zq closed"; [void](New-Item -ItemType Directory $no); icacls $no /inheritance:r /grant 'Administrators:F' | Out-Null
$cfg="$at\AppData\Roaming\$id"; [void](New-Item -ItemType Directory $cfg -Force); Set-Content "$cfg\settings.json" '{"autostart":true}'; icacls $cfg /grant "${who}:(OI)(CI)F" /T | Out-Null
LaunchAs
"login entry: $((Get-ItemProperty "Registry::HKEY_USERS\$sid\Software\Microsoft\Windows\CurrentVersion\Run" -ea 0).'fromzero-launcher')"
foreach($q in 'zqa','zqb','zqc'){ Paste $q; Start-Sleep 3; Look "preview of $q" }
Paste 'zqa'; Start-Sleep 2; Key 0x0D; NewOnes 'Enter on zqa'
if(![N.U]::IsWindowVisible($h)){ HotKey; Start-Sleep 1 }
Paste 'zqb'; Start-Sleep 2; K 0x10 $false; Key 0x0D; K 0x10 $true; NewOnes 'Shift+Enter on zqb'; Look 'after Shift+Enter'
if(![N.U]::IsWindowVisible($h)){ HotKey; Start-Sleep 1 }
Paste 'C:\Users\runneradmin\'; Look "another user's folder"
Paste 'zqelev'; Look 'the program that needs administrator rights'; Key 0x0D; Start-Sleep 5
"consent prompt: $(@(Get-Process consent -ea 0).Count); started: $(@(Get-Process zqelev -ea 0).Count)"; Look 'while Windows asks'
Get-Process consent,CredentialUIBroker -ea 0 | Stop-Process -Force; Start-Sleep 3
if(![N.U]::IsWindowVisible($h)){ HotKey; Start-Sleep 1 }; Look 'after the prompt was closed'
Stop-Process $p -Force; Start-Sleep 2

'=== the same user with Chinese as display language and region (takes some minutes)'
try {
 Install-Language zh-CN -ErrorAction Stop | Out-Null; "installed: $((Get-InstalledLanguage).LanguageId -join ', ')"
 # Any program of that user keeps the hive loaded meanwhile.
 $keep=Start-Process cmd '/c ping -n 60 127.0.0.1 >nul' -Credential $cred -LoadUserProfile -WorkingDirectory $app -PassThru; Start-Sleep 2
 reg add "HKU\$sid\Control Panel\Desktop" /v PreferredUILanguages /t REG_MULTI_SZ /d zh-CN /f | Out-Null
 reg add "HKU\$sid\Control Panel\International" /v LocaleName /d zh-CN /f | Out-Null
 LaunchAs
 Look 'home page in Chinese'
 foreach($q in '控制面板','下载','xiazai','downloads','桌面','文档','图片'){ Paste $q; Start-Sleep 1; Look "search $q" }
 Paste "$at\"; Look 'browsing the profile'
 Stop-Process $p -Force
} catch { "no Chinese: $_" }
Remove-Item -Recurse -Force $no; Remove-Item "$env:ProgramData\Microsoft\Windows\Start Menu\Programs\zqelev.lnk"; net user $who /delete | Out-Null
