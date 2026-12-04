#!/bin/sh
# User-local native linker for Linux machines without a system C compiler.
set -eu
zig="${ASCII_EYE_ZIG:-$HOME/.local/opt/zig-x86_64-linux-0.17.1/zig}"
if [ ! -x "$zig" ]; then
    printf 'Missing linker: %s. Set ASCII_EYE_ZIG to your zig executable.\n' "$zig" >&2
    exit 1
fi
exec "$zig" cc -target x86_64-linux-gnu "$@"
