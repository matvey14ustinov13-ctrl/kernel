# Run QEMU with debug console for a few seconds, then stop it
$p = Start-Process -FilePath 'C:\Program Files\qemu\qemu-system-x86_64.exe' `
    -ArgumentList '-drive','format=raw,file=os.img','-debugcon','file:debug.log','-display','none' `
    -PassThru -WorkingDirectory 'C:\MATEYKA\kernel'
Start-Sleep -Seconds 5
if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
Write-Host 'QEMU stopped'