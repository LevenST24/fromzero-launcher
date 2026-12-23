. "$PSScriptRoot/probe-lib.ps1"
[Console]::OutputEncoding=[Text.Encoding]::UTF8
# A table exported by a web system in GBK as .xls; a RAR called .zip; an empty picture.
# main: nothing or HTML source, "压缩包可能已损坏", "图片加载失败". Branch: the table, the RAR's list, "文件是空的".
$dir=[Environment]::GetFolderPath('MyDocuments'); $gbk=[Text.Encoding]::GetEncoding(936)
$html='<html><head><meta charset="gb2312"></head><table border=1><tr><th>姓名</th><th>工资</th></tr><tr><td>张三</td><td align=right>5000</td></tr></table></html>'
[IO.File]::WriteAllBytes("$dir\fztable.xls",$gbk.GetBytes($html))
[IO.File]::WriteAllBytes("$dir\fzpack.zip",[Convert]::FromBase64String('UmFyIRoHAM+QcwAADQAAAAAAAADiw3QgkDcABgAAAAYAAAADx6QEyTao9FAdMBIApIEAAHN1YlxkaXIyXGZpbGUyLnR4dACwfLUwZmlsZTIK+lF0IJA/AAgAAAAIAAAAA30kt3FIqPRQHTAaAKSBAABzdWJcd2l0aCBzcGFjZVxsb25nIGZuLnR4dADwCEdMbG9uZyBmbgojwXQgklcABQAAAAUAAAADwYnsL+Co9FAdMDIApIEAAHN1YlzDvMi1xKnDtuG4i8OoXGZpbGUudHh0AALGAvw1KQEg9gse6FwAZmlsZQAudHh0ALByoRVmaWxlChRcdCCQNwAGAAAABgAAAAME9yniMKj0UB0wEgCkgQAAc3ViXGRpcjFcZmlsZTEudHh0APAChIVmaWxlMQrRdXTgkC0AAAAAAAAAAAADAAAAADao9FAUMAgA7UEAAHN1YlxkaXIyALB/JjP75XTgkDMAAAAAAAAAAAADAAAAAEio9FAUMA4A7UEAAHN1Ylx3aXRoIHNwYWNlAPDLG06903TgkC4AAAAAAAAAAAADAAAAACSo9FAUMAkA7UEAAHN1YlxlbXB0eQDwcNkb8Ed04JJDAAAAAAAAAAAAAwAAAADgqPRQFDAeAO1BAABzdWJcw7zItcSpw7bhuIvDqAACxgL8NSkBIPYLHugAsDR2F89rdOCQLQAAAAAAAAAAAAMAAAAAMKj0UBQwCADtQQAAc3ViXGRpcjEA8MVYh6xSdOCQKAAAAAAAAAAAAAMAAAAA1aj0UBQwAwDtQQAAc3ViALAO1STEPXsAQAcA'))
[IO.File]::WriteAllBytes("$dir\fzempty.jpg",[byte[]]@())
Launch
foreach($n in 'fztable','fzpack','fzempty'){ Txt "f $n"; Start-Sleep 3; Look $n; Key 0x1B; Start-Sleep 1; HotKey; Start-Sleep 1 }
Stop-Process $p -Force; Remove-Item "$dir\fz*"
