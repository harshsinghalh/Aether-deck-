#!/usr/bin/env bash
# Translate rustc's GCC runtime names to LLVM-MinGW's compiler-rt and static libunwind.
set -euo pipefail
bin=${MINGW_BIN:?set MINGW_BIN to the extracted llvm-mingw bin directory}
compiler="$bin/x86_64-w64-mingw32-gcc"
args=()
for arg in "$@"; do
    case "$arg" in
        -lgcc_eh) args+=("$bin/../x86_64-w64-mingw32/lib/libunwind.a") ;;
        -lgcc) args+=("$("$compiler" -print-libgcc-file-name)") ;;
        -no-pie) ;; # Unused by clang with the PE/COFF target.
        *) args+=("$arg") ;;
    esac
done
exec "$compiler" "${args[@]}"
