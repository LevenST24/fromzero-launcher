param($set)
$k='SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore'
foreach($r in 'HKLM:','HKCU:'){ foreach($n in 'graphicsCaptureWithoutBorder','graphicsCaptureWithoutBorder\NonPackaged'){ $p="$r\$k\$n"
 "$p = $((Get-ItemProperty $p -ea 0).Value)"
 if($set){ New-Item $p -Force -ea 0 | Out-Null; Set-ItemProperty $p Value $set } } }
if($set){ Restart-Service camsvc -Force -ea 0; Start-Sleep 2; "set to $set; service $((Get-Service camsvc -ea 0).Status)" }
