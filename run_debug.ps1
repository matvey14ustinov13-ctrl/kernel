# Run QEMU with debug console + exception/reset logging, then stop it
if (Test-Path 'C:\MATEYKA\kernel\qemu_int.log') { Remove-Item 'C:\MATEYKA\kernel\qemu_int.log' -Force }
if (Test-Path 'C:\MATEYKA\kernel\debug.log') { Remove-Item 'C:\MATEYKA\kernel\debug.log' -Force }
$p = Start-Process -FilePath 'C:\Program Files\qemu\qemu-system-x86_64.exe' `
    -ArgumentList '-drive','format=raw,file=os.img','-debugcon','file:debug.log','-display','none','-d','int,cpu_reset','-D','qemu_int.log' `
    -PassThru -WorkingDirectory 'C:\MATEYKA\kernel'
Start-Sleep -Seconds 5
if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
Write-Host ('QEMU stopped, exit code: ' + $p.ExitCode)