if (Test-Path debug.log) {
    $bytes = [System.IO.File]::ReadAllBytes('debug.log')
    Write-Host ('size: ' + $bytes.Length)
    $s = -join ($bytes | ForEach-Object { if ($_ -ge 32 -and $_ -lt 127) { [char]$_ } else { '.' } })
    Write-Host $s
} else {
    Write-Host 'no debug.log'
}