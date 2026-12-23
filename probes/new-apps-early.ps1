# After an update: how long until an app that the saved list lacks can be found?
# The list is one that v0.4.0 saved. The drives are imitated by one folder of 50,000
# files that is named 60 times: about as much as a scan may read (3 million files).
. "$PSScriptRoot/probe-lib.ps1"
$data = "$env:APPDATA\com.levenst.fromzero-launcher"; $cache = "$env:LOCALAPPDATA\com.levenst.fromzero-launcher"
$big = 'C:\fz-big'
[void](New-Item $data, $cache -ItemType Directory -Force)
foreach ($d in 1..100) { $dir = [IO.Directory]::CreateDirectory("$big\$d").FullName; foreach ($f in 1..500) { [IO.File]::Create("$dir\save-$f.dat").Dispose() } }
[void](New-Item 'C:\fz-tool\Portable' -ItemType Directory -Force); Copy-Item C:\Windows\System32\charmap.exe 'C:\fz-tool\Portable\Portable.exe'
$lnk = (New-Object -ComObject WScript.Shell).CreateShortcut("$env:APPDATA\Microsoft\Windows\Start Menu\Programs\Zebra Tool.lnk")
$lnk.TargetPath = 'C:\Windows\System32\charmap.exe'; $lnk.Save()
$no = [Text.UTF8Encoding]::new($false)
[IO.File]::WriteAllText("$data\settings.json", (@{ theme = 'dark'; custom_app_dirs = @('C:\fz-tool') + @($big) * 60 } | ConvertTo-Json), $no)
$old = '[{"name":"Portable","path":"C:\\fz-tool\\Portable\\Portable.exe","target":"C:\\fz-tool\\Portable\\Portable.exe","pinyin_initials":"portable","pinyin_full":"portable","icon_path":"C:\\none.png"}]'
[IO.File]::WriteAllText("$cache\apps_cache.json", $old, $no)

function Names { $own = [Windows.Automation.PropertyCondition]::new($E::ProcessIdProperty, $p.Id)
 $w = $E::RootElement.FindFirst('Children', $own); if (!$w) { return @() }; try { $w.FindAll('Descendants', $FzAll).Current.Name } catch { @() } }
function Until($what, $pattern, $max = 150) { while ($clock.Elapsed.TotalSeconds -lt $max) { if (@(Names) -match $pattern) { return "{0}: {1:n1} s after the start" -f $what, $clock.Elapsed.TotalSeconds }; Start-Sleep -m 150 }; "$what`: NOT within $max s" }
$clock = [Diagnostics.Stopwatch]::StartNew()
$p = Start-Process out/fromzero-launcher.exe -PassThru -RedirectStandardError err.txt
Until 'the search box is there' '^搜索应用和文件$'
Until 'the saved list is there' '应用列表已更新|已成功加载'
Txt 'portable'
Until 'a program of the saved list is found' '^Portable .*应用'
foreach ($i in 1..8) { Key 0x08 }
Txt 'zebra'
Until 'an app the saved list lacks is found' '^Zebra Tool .*应用'
while ($clock.Elapsed.TotalSeconds -lt 150 -and [IO.File]::ReadAllText("$cache\apps_cache.json") -notmatch 'Zebra') { Start-Sleep -m 150 }
"the drives are read and the list is saved: {0:n1} s after the start" -f $clock.Elapsed.TotalSeconds
Start-Sleep 5
$items = [IO.File]::ReadAllText("$cache\apps_cache.json") | ConvertFrom-Json
"saved: $($items.Count) apps, Portable among them: $($items.name -contains 'Portable'), icons: $(@(Get-ChildItem "$cache\icons\*.png" -ea 0).Count), Zebra's icon: $(Test-Path ($items | ? name -eq 'Zebra Tool').icon_path)"
"still running: $(!$p.HasExited)"; Stop-Process $p -Force -ea 0
