#!/usr/bin/env python3
"""Synchronise the monorepo release version and its generated package constants.

    python3 scripts/sync-version.py 0.5.0           # write VERSION + generated files
    python3 scripts/sync-version.py --check         # verify the current checkout
    python3 scripts/sync-version.py --check 0.5.0   # also require this exact version

Android and macOS read VERSION directly. Desktop uses a generated copy because
Flatpak builds clients/desktop as an isolated module source. The Rust handshake,
Python wheel and standalone installer use the other generated files below.
CONTRACT_VERSION is independent and is preserved: it changes only when the
grouse-tools wire contract changes.
"""

from __future__ import annotations

import argparse
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parents[1]
VERSION_FILE = ROOT / "VERSION"
RUST_FILE = ROOT / "core/grouse-core/src/version.rs"
PYTHON_FILE = ROOT / "server/grouse-tools/src/grouse_tools/_version.py"
INSTALL_HTML_FILE = ROOT / "server/grouse-tools/install.html"
DESKTOP_VERSION_FILE = ROOT / "clients/desktop/VERSION"
SEMVER = re.compile(r"^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$")


def rust_source(version: str) -> str:
    return f"""// SPDX-License-Identifier: AGPL-3.0-or-later

/// Generated from the monorepo's root VERSION by scripts/sync-version.py.
/// Client handshakes and the one-click grouse-tools install share this release.
pub(crate) const GROUSE_VERSION: &str = "{version}";
"""


def python_source(version: str) -> str:
    current = PYTHON_FILE.read_text() if PYTHON_FILE.exists() else ""
    match = re.search(r"^CONTRACT_VERSION = (\d+)$", current, re.MULTILINE)
    if not match:
        raise RuntimeError(f"{PYTHON_FILE.relative_to(ROOT)} has no CONTRACT_VERSION")
    contract = match.group(1)
    return f'''"""Generated from the Grouse monorepo's root VERSION by scripts/sync-version.py."""

VERSION = "{version}"
CONTRACT_VERSION = {contract}
'''


def install_html_source(version: str) -> str:
    current = INSTALL_HTML_FILE.read_text()
    updated, count = re.subn(
        r'const GROUSE_VERSION = "[^"]+";',
        f'const GROUSE_VERSION = "{version}";',
        current,
    )
    if count != 1:
        raise RuntimeError(f"{INSTALL_HTML_FILE.relative_to(ROOT)} has no GROUSE_VERSION constant")
    return updated


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version", nargs="?", help="full MAJOR.MINOR.PATCH version to write/check")
    parser.add_argument("--check", action="store_true", help="fail instead of writing drift")
    args = parser.parse_args()

    requested = args.version
    if requested is not None:
        requested = requested.removeprefix("v")
        if not SEMVER.fullmatch(requested):
            parser.error("version must be full MAJOR.MINOR.PATCH (for example 0.5.0)")
    current = VERSION_FILE.read_text().strip() if VERSION_FILE.exists() else ""
    version = requested or current
    if not SEMVER.fullmatch(version):
        parser.error("VERSION must contain full MAJOR.MINOR.PATCH")
    if args.check and requested is not None and current != requested:
        print(f"VERSION is {current}, but the release tag is v{requested}", file=sys.stderr)
        return 1

    expected = {
        RUST_FILE: rust_source(version),
        PYTHON_FILE: python_source(version),
        INSTALL_HTML_FILE: install_html_source(version),
        DESKTOP_VERSION_FILE: version + "\n",
    }
    drift = [path for path, content in expected.items()
             if not path.exists() or path.read_text() != content]
    if args.check:
        if drift:
            for path in drift:
                print(f"stale generated version file: {path.relative_to(ROOT)}", file=sys.stderr)
            print(f"run: python3 scripts/sync-version.py {version}", file=sys.stderr)
            return 1
        print(f"Grouse release version: {version} (Android, desktop, macOS, Rust, grouse-tools)")
        return 0

    VERSION_FILE.write_text(version + "\n")
    for path, content in expected.items():
        path.write_text(content)
        print(f"wrote {path.relative_to(ROOT)}")
    print(f"Grouse release version: {version}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
