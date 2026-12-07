#!/bin/bash
# Builds gpclick.exe (x86-64 Windows) with Homebrew LLVM. No MinGW needed.
set -euo pipefail
cd "$(dirname "$0")"
LLVM="${LLVM:-$(brew --prefix llvm@18 2>/dev/null || brew --prefix llvm)}/bin"
WORK=$(mktemp -d); trap 'rm -rf "$WORK"' EXIT
printf 'LIBRARY kernel32.dll\nEXPORTS\nExitProcess\nGetCommandLineW\nSleep\nlstrcmpiW\nGetStdHandle\nWriteFile\nWideCharToMultiByte\n' > "$WORK/kernel32.def"
printf 'LIBRARY user32.dll\nEXPORTS\nFindWindowW\nEnumChildWindows\nGetWindowTextW\nSendMessageW\nGetClassNameW\nGetDlgCtrlID\nGetParent\n' > "$WORK/user32.def"
printf 'LIBRARY shell32.dll\nEXPORTS\nCommandLineToArgvW\n' > "$WORK/shell32.def"
for d in kernel32 user32 shell32; do
  "$LLVM/llvm-dlltool" -m i386:x86-64 -d "$WORK/$d.def" -l "$WORK/$d.lib"
done
"$LLVM/clang" --target=x86_64-pc-windows-msvc -O2 -fno-stack-protector -ffreestanding \
  -fno-builtin -c gpclick.c -o "$WORK/gpclick.obj"
"$LLVM/lld-link" /nologo /subsystem:console /entry:mainCRTStartup /nodefaultlib \
  "$WORK/gpclick.obj" "$WORK/kernel32.lib" "$WORK/user32.lib" "$WORK/shell32.lib" \
  /out:gpclick.exe
echo "built $(pwd)/gpclick.exe"
