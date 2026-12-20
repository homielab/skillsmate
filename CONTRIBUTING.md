# Contributing to SkillsMate

Bug reports, fixes and features are welcome. For anything larger than a small fix, open an issue first so we can agree on the approach.

## Setup

You need Rust 1.100 or newer ([rustup](https://rustup.rs)). On macOS, Xcode (GPUI compiles its Metal shaders with it). On Debian/Ubuntu:

```sh
sudo apt install build-essential pkg-config libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libfontconfig-dev libfreetype-dev libx11-xcb-dev libxcb1-dev libvulkan-dev
```

Then:

```sh
cargo run                 # run the app
cargo test --workspace    # run the tests
```

Debug builds open a page at start with `SKILLSMATE_OPEN=<page>` (e.g. `health`) or `SKILLSMATE_OPEN=skill:<name>`; `SKILLSMATE_THEME=light|dark` overrides the system appearance; `SKILLSMATE_WINDOW=1440x900` sets the window size (for store screenshots).

To test against a throwaway setup instead of your real skills, point `HOME` and `SKILLSMATE_DATA_DIR` at a temporary folder, and unset variables that move an agent's folder (`CLAUDE_CONFIG_DIR`, `CODEX_HOME`).

## Project rules

- `crates/skills-core` holds all skill logic. It has no UI dependencies, forbids `unsafe`, and every change comes with tests.
- `app/src/data` turns core results into everything the window shows. Filesystem and network work runs on a background Tokio runtime, off the UI thread.
- `app/src/ui` is the GPUI interface. It renders what `data` returns and keeps view state only.
- Paths, lockfile formats and naming must match the official [`skills` CLI](https://github.com/vercel-labs/skills). Check its source before changing that behavior.
- Never overwrite a lockfile that failed to parse or has an unknown schema version.
- Treat SKILL.md files and skills.sh data as untrusted: limit sizes, sanitize names and displayed text, keep paths inside skill folders, and render content as text.
- Back up before anything destructive (remove, update, edit, fix), so Undo works.

## Before you open a pull request

```sh
cargo fmt --all
cargo clippy --all-targets -- -D warnings
cargo test --workspace
```

CI runs the same checks on Linux, macOS and Windows. For UI changes, add a screenshot to the pull request.

## Updating the agent list

`crates/skills-core/src/agents/table.rs` is generated from the upstream CLI. Don't edit it by hand:

```sh
git clone --depth 1 https://github.com/vercel-labs/skills /tmp/skills
python3 tools/gen_agents.py /tmp/skills/src/agents.ts "$(git -C /tmp/skills rev-parse --short HEAD)" \
  > crates/skills-core/src/agents/table.rs
```

## Releasing (maintainers)

1. Bump `version` in the root `Cargo.toml`, and commit.
2. Tag and push: `git tag v0.2.0 && git push origin v0.2.0`.
3. The Release workflow tests, builds the Linux `.deb` and AppImage, the macOS `.dmg` and the Windows installer, and publishes them with checksums.

To build the packages for your own platform: `packaging/macos/build-app.sh && packaging/macos/package-dmg.sh` on macOS (unsigned without `APPLE_SIGNING_IDENTITY`; output in `target/macos/`), `cargo packager --release -f deb,appimage` on Linux, `cargo packager --release -f nsis` on Windows (output in `target/release/`).

### Mac App Store

The App Store build is sandboxed (`--features app-store`): it asks for the home folder on first launch and has no update check. It's signed by Xcode's automatic signing with an App Store Connect API key, so no certificates are needed locally.

Put the key in `fastlane/.env` (git-ignored): `ASC_KEY_ID`, `ASC_ISSUER_ID`, and `ASC_KEY_PATH` if the `.p8` file isn't in `~/.appstoreconnect/private_keys/`. Then:

```sh
fastlane mac beta      # build the universal .pkg and upload it (build number = latest + 1)
fastlane mac listing   # upload name, description, keywords, URLs and screenshots from fastlane/
fastlane mac submit    # submit the latest uploaded build for review
```

Store screenshots are 1440×900 window captures.

## License

By contributing, you agree that your contributions are licensed under the [MIT License](LICENSE).
