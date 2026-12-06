#!/usr/bin/env bash
# Fast iteration loop for the desktop: build the native tree and run it against
# the in-repo core, skipping the flatpak round-trip (the app module is rebuilt
# from an empty appdir every time, ~30s even with a warm ccache, and the export
# + install add a few more).
#
# Measured 2026-12-05: a QML or C++ edit costs ~2s here; the core is a cargo
# no-op unless core/ changed. Use `just desktop` (build-flatpak.sh) when you
# want the installed flatpak app itself.
#
# Extra arguments are passed to the app (e.g. --no-session).
set -euo pipefail
cd "$(dirname "$0")"
REPO="$(cd ../.. && pwd)"
CORE_LIB="$REPO/core/target/release/libgrouse_core.so"

# One distrobox entry for the whole loop: cargo (incremental, no-op when the
# core is clean), then cmake-ninja (only changed translation units), then exec
# so the app replaces the shell and Ctrl+C reaches it.
distrobox enter kde-build -- bash -lc '
    set -e
    cd "$1/core" && cargo build --release -p grouse-core
    cd "$1/clients/desktop"
    if [ ! -f build/CMakeCache.txt ]; then
        cmake -B build -S . -DCMAKE_BUILD_TYPE=Debug
    fi
    cmake --build build -j"$(nproc)"
    GROUSE_CORE="$2" exec ./build/grouse-desktop "${@:3}"
' _ "$REPO" "$CORE_LIB" "$@"
