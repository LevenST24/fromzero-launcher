. "$PSScriptRoot/probe-lib.ps1"
$ws=New-Object -ComObject WScript.Shell
Get-ChildItem "$env:ProgramData\Microsoft\Windows\Start Menu","$env:APPDATA\Microsoft\Windows\Start Menu","$env:PUBLIC\Desktop" -Recurse -Filter *.lnk -ea 0 | ? { $_.Name -match 'Chrome|Edge' } | % { $s=$ws.CreateShortcut($_.FullName); "$($_.FullName) | '$($s.TargetPath)' | '$($s.Arguments)' | $($s.IconLocation)" }
$p=Start-Process out/fromzero-launcher.exe -PassThru; $f=$null; foreach($i in 1..60){ Start-Sleep 1; $f=Get-ChildItem $env:LOCALAPPDATA,$env:APPDATA -Filter apps_cache.json -Recurse -Depth 3 -ea 0 | select -First 1; if($f){ break } }; Start-Sleep 3
@(Get-Content $f.FullName -Raw -Encoding utf8 | ConvertFrom-Json) | ? { $_.name -match 'Chrome|Edge' } | % { $_ | ConvertTo-Json -Compress }
$p.Refresh(); $h=$p.MainWindowHandle; if(![N.U]::IsWindowVisible($h)){ HotKey; Start-Sleep 1 }
foreach($q in 'chrome','edge','taskmgr','pwsh'){ Txt $q; Start-Sleep 1; "rows for ${q}:"; $el=$E::FromHandle($h); $el.FindAll('Descendants',$FzAll) | ? { $_.Current.ControlType.ProgrammaticName -match 'ListItem' } | % { "  $($_.Current.Name)" }; foreach($c in $q.ToCharArray()){ Key 8 } }
Stop-Process -Id $p.Id -Force
