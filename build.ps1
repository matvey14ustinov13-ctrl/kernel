# ===================================================================
#  build.ps1 - build simple kernel (Rust + C + asm)
#  Run:  powershell -ExecutionPolicy Bypass -File build.ps1
# ===================================================================

$ErrorActionPreference = "Stop"
Set-Location $PSScriptRoot
# .NET (ReadAllBytes/WriteAllBytes) резолвит относительные пути от
# [Environment]::CurrentDirectory, а не от Set-Location PowerShell.
# Поэтому фиксируем текущий каталог процесса на каталог скрипта.
[Environment]::CurrentDirectory = $PSScriptRoot

# --- tool paths ---
$NASM  = "C:\Program Files\NASM\nasm.exe"
$CLANG = "C:\Program Files\LLVM\bin\clang.exe"
$LDD   = "C:\Program Files\LLVM\bin\ld.lld.exe"
$RUSTC = "$env:USERPROFILE\.cargo\bin\rustc.exe"

$SRC = "src"
$BUILD = "build"

New-Item -ItemType Directory -Force -Path $BUILD | Out-Null

Write-Host "==> Assembling boot sector (boot.asm)" -ForegroundColor Cyan
& $NASM -f bin "$SRC\boot.asm" -o "$BUILD\boot.bin"
if ($LASTEXITCODE -ne 0) { throw "nasm boot.asm failed" }

Write-Host "==> Assembling entry.asm (elf64)" -ForegroundColor Cyan
& $NASM -f elf64 "$SRC\entry.asm" -o "$BUILD\entry.o"
if ($LASTEXITCODE -ne 0) { throw "nasm entry.asm failed" }

Write-Host "==> Compiling kernel.c (clang)" -ForegroundColor Cyan
& $CLANG --target=x86_64-unknown-none-elf -ffreestanding -c "$SRC\kernel.c" -o "$BUILD\kernel.obj"
if ($LASTEXITCODE -ne 0) { throw "clang kernel.c failed" }

Write-Host "==> Compiling kmain.rs (rustc)" -ForegroundColor Cyan
& $RUSTC --edition 2021 --target x86_64-unknown-none -C relocation-model=static -C opt-level=z -C panic=abort --emit obj "$SRC\kmain.rs" -o "$BUILD\kmain.obj"
if ($LASTEXITCODE -ne 0) { throw "rustc kmain.rs failed" }

Write-Host "==> Linking kernel (ld.lld)" -ForegroundColor Cyan
# kmain.rs uses alloc (shlang + heap), so link core/alloc/compiler_builtins rlibs.
# Path is built from $env:USERPROFILE (rustc --print sysroot output may be
# mojibake on non-ASCII Windows usernames when captured through a pipe).
$RUSTUP_HOME_DIR = if ($env:RUSTUP_HOME) { $env:RUSTUP_HOME } else { Join-Path $env:USERPROFILE ".rustup" }
$CORE = Get-ChildItem -Path (Join-Path $RUSTUP_HOME_DIR "toolchains\*\lib\rustlib\x86_64-unknown-none\lib\libcore-*.rlib") -ErrorAction SilentlyContinue | Select-Object -First 1 -ExpandProperty FullName
if (-not $CORE) { throw "cannot find libcore rlib (install target x86_64-unknown-none)" }
$RLIB = Split-Path $CORE
$ALLOC = (Get-ChildItem $RLIB -Filter "liballoc-*.rlib" -ErrorAction SilentlyContinue | Select-Object -First 1).FullName
$BUILTINS = (Get-ChildItem $RLIB -Filter "libcompiler_builtins-*.rlib" -ErrorAction SilentlyContinue | Select-Object -First 1).FullName
if (-not $ALLOC -or -not $BUILTINS) { throw "cannot find liballoc/compiler_builtins rlibs in $RLIB" }
& $LDD --entry=_start -T "$PWD\linker.ld" --gc-sections --oformat=binary -o "$BUILD\kernel.bin" "$BUILD\entry.o" "$BUILD\kernel.obj" "$BUILD\kmain.obj" $CORE $ALLOC $BUILTINS
if ($LASTEXITCODE -ne 0) { throw "ld.lld failed" }

Write-Host "==> Building UEFI loader (BOOTX64.EFI)" -ForegroundColor Cyan
$LLDLINK = "C:\Program Files\LLVM\bin\lld-link.exe"
& $CLANG --target=x86_64-pc-windows-msvc -ffreestanding -fno-builtin -fno-stack-protector -fno-exceptions -fno-unwind-tables -fno-asynchronous-unwind-tables -mno-red-zone -c "uefi\loader.c" -o "$BUILD\loader.obj"
if ($LASTEXITCODE -ne 0) { throw "clang UEFI loader failed" }
& $LLDLINK /nologo /subsystem:efi_application /entry:efi_main /machine:x64 /nodefaultlib /out:"$BUILD\BOOTX64.EFI" "$BUILD\loader.obj"
if ($LASTEXITCODE -ne 0) { throw "lld-link UEFI loader failed" }

Write-Host "==> Building os.img" -ForegroundColor Cyan
$boot = [System.IO.File]::ReadAllBytes("$BUILD\boot.bin")
$kernel = [System.IO.File]::ReadAllBytes("$BUILD\kernel.bin")

if ($boot.Length -ne 512) { throw "boot.bin must be 512 bytes, got $($boot.Length)" }
# boot.asm loads KERNEL_SECTORS=256 sectors (131072 bytes) of the kernel
if ($kernel.Length -gt 131072) { throw "kernel.bin is $($kernel.Length) bytes, max is 131072 (256 sectors)" }

$img = New-Object byte[] (1024 * 1024)  # 1 MB image
[Array]::Copy($boot, 0, $img, 0, 512)
# kernel starts at LBA sector 2 = byte offset 1024 (matches boot.asm KERNEL_LBA_START)
[Array]::Copy($kernel, 0, $img, 1024, $kernel.Length)
[System.IO.File]::WriteAllBytes("$PWD\os.img", $img)

Write-Host "==> Done: os.img" -ForegroundColor Green
Write-Host "    boot sector : 512 bytes"
Write-Host "    kernel      : $($kernel.Length) bytes"
Write-Host ""
Write-Host "Run:  qemu-system-x86_64 -drive format=raw,file=os.img" -ForegroundColor Yellow