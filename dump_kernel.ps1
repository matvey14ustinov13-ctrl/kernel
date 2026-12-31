$b = [System.IO.File]::ReadAllBytes("$PSScriptRoot\build\kernel.bin")
Write-Host ("len=" + $b.Length)
$hex = ''
$n = [Math]::Min(96, $b.Length)
for ($i = 0; $i -lt $n; $i++) { $hex += ('{0:X2} ' -f $b[$i]) }
Write-Host $hex