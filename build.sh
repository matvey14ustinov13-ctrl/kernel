#!/bin/bash
# ===================================================================
#  build.sh - build simple kernel (Rust + C + asm)
#  Run:  bash build.sh
# ===================================================================

set -e

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$SCRIPT_DIR"

# --- tool paths ---
NASM="nasm"
CLANG="clang"
LDD="ld.lld"
LLDLINK="${LLDLINK:-lld-link}"
RUSTC="rustc"

SRC="src"
BUILD="build"

mkdir -p "$BUILD"

echo "==> Assembling boot sector (boot.asm)"
$NASM -f bin "$SRC/boot.asm" -o "$BUILD/boot.bin"

echo "==> Assembling entry.asm (elf64)"
$NASM -f elf64 "$SRC/entry.asm" -o "$BUILD/entry.o"

echo "==> Compiling kernel.c (clang)"
$CLANG --target=x86_64-unknown-none-elf -ffreestanding -c "$SRC/kernel.c" -o "$BUILD/kernel.obj"

echo "==> Compiling kmain.rs (rustc)"
$RUSTC --edition 2021 --target x86_64-unknown-none -C relocation-model=static -C opt-level=z -C panic=abort --emit obj "$SRC/kmain.rs" -o "$BUILD/kmain.obj"

echo "==> Linking kernel (ld.lld)"
# kmain.rs uses alloc (shlang + heap), so link core/alloc/compiler_builtins rlibs
SYSROOT=$($RUSTC --print sysroot)
RLIB="$SYSROOT/lib/rustlib/x86_64-unknown-none/lib"
CORE=$(ls "$RLIB"/libcore-*.rlib 2>/dev/null | head -n 1)
ALLOC=$(ls "$RLIB"/liballoc-*.rlib 2>/dev/null | head -n 1)
BUILTINS=$(ls "$RLIB"/libcompiler_builtins-*.rlib 2>/dev/null | head -n 1)
if [ -z "$CORE" ] || [ -z "$ALLOC" ] || [ -z "$BUILTINS" ]; then
    echo "Error: cannot find Rust rlibs in $RLIB (install target x86_64-unknown-none)"
    exit 1
fi
$LDD --entry=_start -T "$SCRIPT_DIR/linker.ld" --gc-sections --oformat=binary -o "$BUILD/kernel.bin" "$BUILD/entry.o" "$BUILD/kernel.obj" "$BUILD/kmain.obj" $CORE $ALLOC $BUILTINS

echo "==> Building UEFI loader (BOOTX64.EFI)"
$CLANG --target=x86_64-pc-windows-msvc -ffreestanding -fno-builtin \
    -fno-stack-protector -fno-exceptions -fno-unwind-tables \
    -fno-asynchronous-unwind-tables -mno-red-zone \
    -c "uefi/loader.c" -o "$BUILD/loader.obj"
$LLDLINK /nologo /subsystem:efi_application /entry:efi_main /machine:x64 \
    /nodefaultlib /out:"$BUILD/BOOTX64.EFI" "$BUILD/loader.obj"

echo "==> Building os.img"
BOOT_SIZE=$(wc -c < "$BUILD/boot.bin")
KERNEL_SIZE=$(wc -c < "$BUILD/kernel.bin")

if [ "$BOOT_SIZE" -ne 512 ]; then
    echo "Error: boot.bin must be 512 bytes, got $BOOT_SIZE"
    exit 1
fi

# boot.asm loads KERNEL_SECTORS=256 sectors (131072 bytes) of the kernel
if [ "$KERNEL_SIZE" -gt 131072 ]; then
    echo "Error: kernel.bin is $KERNEL_SIZE bytes, max is 131072 (256 sectors)"
    exit 1
fi

# Create 1MB image
dd if=/dev/zero of=os.img bs=1024 count=1024 2>/dev/null

# Copy boot sector
dd if="$BUILD/boot.bin" of=os.img bs=1 count=512 conv=notrunc 2>/dev/null

# Copy kernel at offset 1024 (LBA sector 2)
dd if="$BUILD/kernel.bin" of=os.img bs=1 seek=1024 conv=notrunc 2>/dev/null

echo "==> Done: os.img"
echo "    boot sector : 512 bytes"
echo "    kernel      : $KERNEL_SIZE bytes"
echo ""
echo "Run:  qemu-system-x86_64 -drive format=raw,file=os.img"