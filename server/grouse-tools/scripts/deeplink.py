#!/usr/bin/env python3
"""Print a goose://extension deeplink for a deployment.

    scripts/deeplink.py http://grouse-tools:8770/mcp
    scripts/deeplink.py https://grouse.example.net/mcp --name grouse-tools
    scripts/deeplink.py --stdio /opt/grouse-tools/run_stdio.py
    scripts/deeplink.py --uvx                      # this checkout's root VERSION, pinned
    scripts/deeplink.py --uvx grouse-tools         # explicit PyPI package name
    scripts/deeplink.py --uvx git+https://example/repo#subdirectory=server/grouse-tools

Three install shapes:

  http    Streamable HTTP: one process for every session, for a server.
  stdio   a child from a checkout: one child PER SESSION, for a laptop/single user.
  uvx     the same stdio server from a package/git spec. With no SPEC, this reads the
          monorepo root VERSION and pins that exact tag + server/grouse-tools subdirectory.
"""
import argparse
import pathlib
import sys
import urllib.parse

ROOT = pathlib.Path(__file__).resolve().parents[3]
DEFAULT_SPEC = (
    "git+https://github.com/ccgauvin94/grouse.git"
    f"@v{(ROOT / 'VERSION').read_text().strip()}#subdirectory=server/grouse-tools"
)


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("url", nargs="?", help="the /mcp endpoint, reachable from the goose server")
    ap.add_argument("--stdio", metavar="PATH", help="emit a stdio deeplink for run_stdio.py")
    ap.add_argument("--uvx", metavar="SPEC", nargs="?", const=DEFAULT_SPEC,
                    help="emit a uvx deeplink; SPEC defaults to this release's pinned git subdirectory")
    ap.add_argument("--cmd", default="python3",
                    help="stdio command (Desktop allows cu/docker/jbang/npx/uvx/goose only)")
    ap.add_argument("--name", default="grouse-tools")
    ap.add_argument("--description", default="Grouse: attachments, notify, threads and My Day")
    ap.add_argument("--timeout", type=int, default=300)
    ap.add_argument("--env", action="append", default=[], metavar="KEY",
                    help="add an env key the installer will prompt for (repeatable)")
    args = ap.parse_args()

    common = {"name": args.name, "id": args.name, "description": args.description,
              "timeout": str(args.timeout)}
    envs = [("env", key) for key in args.env]

    if args.uvx:
        spec = args.uvx
        argv = ["grouse-tools"] if spec == "grouse-tools" else ["--from", spec, "grouse-tools"]
        query = [("cmd", "uvx")] + [("arg", a) for a in argv] + list(common.items()) + envs
    elif args.stdio:
        query = [("cmd", args.cmd), ("arg", args.stdio)] + list(common.items()) + envs
        if args.cmd == "python3":
            sys.stderr.write(
                "note: goose Desktop only accepts cu/docker/jbang/npx/uvx/goose for a stdio\n"
                "      deeplink, so this link is for a config.yaml edit or a CLI install.\n")
    elif args.url:
        query = [("url", args.url)] + list(common.items()) + envs
    else:
        ap.error("give a URL, or --stdio PATH, or --uvx [SPEC]")

    print("goose://extension?" + urllib.parse.urlencode(query))


if __name__ == "__main__":
    main()
