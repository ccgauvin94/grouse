# grouse-tools guidance

Read `../../AGENTS.md` and `../../docs/GROUSE_TOOLS_CONTRACT.md` before changing this directory.
The contract owns client/server property, namespace, compatibility, settings and releases; this
file only records local working rules.

## Boundary

- This package owns Grouse-facing MCP schemas and server behavior, not Goose sessions or native UI.
- `assistant-state` and Nextcloud remain backend services. Do not move their stores or copy their
  credentials here. Prepared send executes its one allowlisted action through Goose ACP.
- Canonical presentation is `grouse-tools__*`. Legacy names are migration fallback only.
- `tool_list()` is dynamic: state discovery must change the next `tools/list`, dispatch and
  capability report together. Never reintroduce an import-time `TOOLS` snapshot.
- `grouse_tools_info` reports root `VERSION` and independent `CONTRACT_VERSION`. Update generated
  constants with `python3 ../../scripts/sync-version.py <full-semver>`, never by hand.
- Prepared send is non-idempotent. Keep the exact action/argument/recipient allowlists. A lost
  response is `UnknownSendOutcome`, not a definite failure and never an automatic retry. If the
  mail succeeds but the board update fails, say exactly that — never "Not sent".

## Commands

```sh
make test                                      # Python 3.12 stdlib unittest
uv build                                       # wheel + sdist
podman build -t localhost/grouse-tools:dev -f Containerfile .
python3 ../../scripts/sync-version.py --check
```

The monorepo's `grouse-tools.yml` and `gate.yml` also smoke the packaged wheel and a real HTTP
container. `release.yml` publishes the wheel and container archive from the same tag as the clients.

## Vendor

`vendor/` is a snapshot, not a second upstream. Refresh only with `scripts/sync-vendor.sh`, review
the diff, and rerun all tests. Do not edit generated uniffi/Kotlin files here; those live under
`core/` and `clients/` and follow the root guide.
