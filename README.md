[![Core](https://github.com/ccgauvin94/grouse/actions/workflows/core.yml/badge.svg)](https://github.com/ccgauvin94/grouse/actions/workflows/core.yml)
[![License: AGPL v3](https://img.shields.io/badge/license-AGPL--3.0-blue.svg)](LICENSE)

# grouse

Native chat clients for a self-hosted [goose](https://github.com/aaif-goose/goose)
agent.

grouse is built on the official goose SDK (`agent-client-protocol`, Client role),
with a **custom WebSocket transport** — `WsTransport`'s `ConnectTo` implementation
in `core/grouse-core/src/transport.rs`, *not* `agent-client-protocol-http`. The
stock HTTP client cannot send grouse's `X-Secret-Key` header or implement its TLS
policy. See [AGENTS.md](AGENTS.md) for the architecture and the protocol notes.
The server owns sessions, memory, tools, and model choice. The clients render
transcripts and send prompts.

<details>
<summary>Screenshots</summary>

| Android Chat | Android Menu | Android Goose Roam |
| :---: | :---: | :---: |
| <img width="260" alt="Android Chat" src="https://github.com/user-attachments/assets/9bbeaec9-2f89-4237-8add-173bf1d0d7a4" /> | <img width="260" alt="Android Menu" src="https://github.com/user-attachments/assets/d3141077-e8fc-41b6-a450-bd6432ab99aa" /> | <img width="260" alt="Android Goose Roam" src="https://github.com/user-attachments/assets/ccbd4cc2-6881-47a0-a1e5-d83d0e4df8c8" /> |

| Linux desktop |
| :---: |
| <img width="800" alt="Linux desktop" src="https://github.com/user-attachments/assets/a03f7e10-c635-4d58-a8f9-c4f508826277" /> |

</details>

## Support

| Platform | UI | Status | Release | Download |
|---|---|---|---|---|
| Android | Kotlin + Jetpack Compose | Supported | [![Android](https://github.com/ccgauvin94/grouse/actions/workflows/android.yml/badge.svg)](https://github.com/ccgauvin94/grouse/actions/workflows/android.yml) | [APK](https://github.com/ccgauvin94/grouse/releases/latest/download/grouse-android.apk) |
| Linux | Qt 6 + KF6 Kirigami | Supported | [![Flatpak](https://github.com/ccgauvin94/grouse/actions/workflows/flatpak.yml/badge.svg)](https://github.com/ccgauvin94/grouse/actions/workflows/flatpak.yml) | [Flatpak](https://github.com/ccgauvin94/grouse/releases/latest/download/grouse-desktop.flatpak) |
| macOS | SwiftUI | Beta — included in 0.4; built on a Mac (`clients/macos/build.sh`), no CI compile or release artifact yet ([notes](clients/macos/README.md)) | | |
| iOS | SwiftUI | Not planned* | | |
| TUI | Rust | Planned | | |

<sub><i>* Lack of testing equipment</i></sub>

## Architecture

Wire protocol: ACP (JSON-RPC 2.0) over WebSocket. A second transport, roam, carries
the same protocol over an iroh connection between two peers.

Client logic lives once, in Rust, under `core/`, and is exposed through a uniffi
interface for the Kotlin app and a C ABI for the desktop app. The UIs are native and
thin; protocol behavior is not duplicated in them.

- `core/grouse-core`: ACP client built on the goose SDK. Connection, sessions,
  prompts, tools, permissions, transcript, caches. See the proposed
  [portable ACP architecture](docs/ACP-AGNOSTIC-CLIENT.md) for the base/Goose/Grouse split.
- `core/grouse-roam-core`: roam transport (iroh).
- `core/grouse-unstable`: `_goose/unstable/*` shim for server methods not yet in the
  SDK.
- `server/grouse-tools`: the Grouse-owned MCP server (identity, files, notify/ask_user,
  state proxy and prepared send), with stdio and Streamable-HTTP transports. It shares the
  root `VERSION` and release tag with the clients; see
  [the client/server contract](docs/GROUSE_TOOLS_CONTRACT.md).
- `clients/android`: Kotlin + Jetpack Compose.
- `clients/desktop`: Qt 6 + KF6 Kirigami.
- `clients/macos`: SwiftUI spike and first app slice (experimental; built on a Mac only).
- `clients/cli`: placeholder, no implementation.

## Building

Rust core:

```sh
cargo test --manifest-path core/Cargo.toml
cargo clippy --manifest-path core/Cargo.toml --all-targets --no-deps -- -D warnings
```

A devcontainer is available (`scripts/dev-env.sh`); see `CONTRIBUTING.md`.

Grouse-tools and the shared release version:

```sh
make -C server/grouse-tools test
python3 scripts/sync-version.py --check
```

Android (Android SDK/NDK, JDK 17):

```sh
cd clients/android
./gradlew assembleDebug
```

The APK includes a prebuilt `libgrouse_core.so`, so regenerate the native library and
uniffi bindings after any change under `core/`:

```sh
just android-libs
```

Desktop (Flatpak bundle):

```sh
just desktop
```

macOS is not a supported release target yet: the SwiftUI slice and the uniffi Swift
bindings live in `clients/macos/` and build only on a Mac (`./build.sh` there). CI
checks that the bindings still generate and that listener defaults keep up, but it
does **not** compile Swift. See `clients/macos/README.md`.

## Releasing

```sh
git tag v0.3 && git push origin v0.3
```

The tag runs the release workflow, which builds the signed Android APK and the
desktop Flatpak and attaches them to the GitHub release. See `AGENTS.md` for signing
and native-library requirements.

## Changelog

See [CHANGELOG.md](CHANGELOG.md) for what changed in each release.

## License

AGPL-3.0. See [LICENSE](LICENSE).

