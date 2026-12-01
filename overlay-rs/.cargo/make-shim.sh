#!/bin/sh
# Recreate the libgcc shims from llvm-mingw (run from overlay-rs/). LLVM_MINGW defaults to C:/llvm-mingw.
R="${LLVM_MINGW:-/c/llvm-mingw}"
mkdir -p .cargo/mingw-shim
cp "$R/x86_64-w64-mingw32/lib/libunwind.a" .cargo/mingw-shim/libgcc_eh.a
cp "$(ls "$R"/lib/clang/*/lib/windows/libclang_rt.builtins-x86_64.a | tail -1)" .cargo/mingw-shim/libgcc.a
