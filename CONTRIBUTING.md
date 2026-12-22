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

Debug builds open a page at start with `SKILLSMATE_OPEN=<page>` (e.g. `health`), `SKILLSMATE_OPEN=skill:<name>` or `SKILLSMATE_OPEN=preview:<owner>/<repo>/<skill>`; `SKILLSMATE_THEME=light|dark` overrides the system appearance; `SKILLSMATE_WINDOW=1440x900` sets the window size (for store screenshots).

To test against a throwaway setup instead of your real skills, point `HOME` and `SKILLSMATE_DATA_DIR` at a temporary folder, and unset variables that move an agent's folder (`CLAUDE_CONFIG_DIR`, `CODEX_HOME`).

## Project rules

- `crates/skills-core` holds all skill logic. It has no UI dependencies, forbids `unsafe`, and every change comes with tests.
- `app/src/data` turns core results into everything the window shows. Filesystem and network work runs on a background Tokio runtime, off the UI thread.
- `app/src/ui` is the GPUI interface. It renders what `data` returns and keeps view state only.
- Paths, lockfile formats and naming must match the official [`skills` CLI](https://github.com/vercel-labs/skills). Check its source before changing that behavior.
- Never overwrite a lockfile that failed to parse or has an unknown schema version.
- Treat SKILL.md files and skills.sh data as untrusted: limit sizes, sanitize names and displayed text, keep paths inside skill folders, and render content as text.
- Back up before anything destructive (remove, update, edit, fix), so Undo works.
- Text the user reads goes through `t!("…")` (`app/src/i18n.rs`) and gets its Vietnamese in `app/lang/vi.txt`; a test fails when one is missing. Set `SKILLSMATE_LANG=vi` to run a debug build in Vietnamese.

## Before you open a pull request

```sh
cargo fmt --all
cargo clippy --all-targets -- -D warnings
cargo test --workspace
```

CI runs the same checks on Linux for every push to main; a release runs the tests on Linux, macOS and Windows. For UI changes, add a screenshot to the pull request.

## Keeping in step with the skills CLI

SkillsMate must install skills exactly where the [`skills` CLI](https://github.com/vercel-labs/skills) does. Check upstream before each release:

1. Clone it and list what changed since the commit named at the top of `crates/skills-core/src/agents/table.rs`:

   ```sh
   git clone https://github.com/vercel-labs/skills /tmp/skills
   git -C /tmp/skills log --oneline <commit>..HEAD -- src/agents src/lock src/utils/constants.ts
   ```

2. Regenerate the agent table. Don't edit it by hand; when the script stops on a detection rule or path it doesn't know, add it to `SPECIAL_DETECT`, `SPECIAL_GLOBAL` or `ROOTS` in the script (and a `Root` in `agents/mod.rs` for a new environment variable):

   ```sh
   python3 tools/gen_agents.py /tmp/skills/src/agents/definitions.ts "$(git -C /tmp/skills rev-parse --short HEAD)" \
     > crates/skills-core/src/agents/table.rs
   ```

3. Compare `src/lock/global.ts` and `src/lock/local.ts` with `crates/skills-core/src/lock.rs`: lock paths, `CURRENT_VERSION` and entry fields. Unknown fields are kept, so new optional fields need no change; a new version does.
4. Compare `getAgentBaseDir` and `readsCanonicalGlobally` in `src/agents/` with `Agent::skills_dir` and `Agent::reads_canonical`.
5. Update the agent count in `registry_matches_upstream_size_and_ids_are_unique`, run the checks above, and note the upstream commit in the changelog.

## Releasing (maintainers)

1. Bump `version` in the root `Cargo.toml`. For a release with something to announce (not a patch), add its 3 to 5 plain lines to `app/whats-new.md` and, in Vietnamese, to `app/whats-new.vi.md`: About shows them, and they are the store's release notes. Commit.
2. Tag and push: `git tag v0.2.0 && git push origin v0.2.0`.
3. The Release workflow tests, builds the Linux `.deb` and AppImage, the macOS `.dmg` and the Windows installer, and publishes them with checksums. It also builds the Microsoft Store package (below), which is not published. It then uploads the published `.deb` to the Launchpad PPA (`ppa:homielab/skillsmate`) as a signed source package for each Ubuntu series in `.github/workflows/ppa.yml` (`packaging/build-source.sh`, `debian/`). Launchpad can't build the app itself (no network, older Rust), so the package carries the released binary.

The downloaded builds update themselves from the release (feature `self-update`, `app/src/data/self_update.rs`, the `cargo-packager-updater` crate): the publish job signs the macOS `.app.tar.gz`, the AppImage and the Windows installer with minisign and writes `latest.json` (`packaging/update-manifest.sh`), which the app reads from the latest release. The secret key is the `UPDATE_SIGN_KEY` repository secret (the base64 of a minisign key file without a password); its public half is `PUBKEY` in `self_update.rs`. A release signed with another key can't be installed by the copies people already have, so keep that key. To try an update without a release, a debug build reads `SKILLSMATE_UPDATE_URL` (a `latest.json`) and `SKILLSMATE_UPDATE_PUBKEY`.

To build the packages for your own platform: `packaging/macos/build-app.sh && packaging/macos/package-dmg.sh` on macOS (unsigned without `APPLE_SIGNING_IDENTITY`; output in `target/macos/`), `cargo packager --release -f deb,appimage` on Linux, `cargo packager --release -f nsis` on Windows (output in `target/release/`).

### Microsoft Store

The Store build (`--features ms-store`) has no update check, because the Store updates it, and keeps its data in `~/.skillsmate`: Windows hides what a Store app creates under AppData in a folder of its own and deletes it with the app, backups included.

`packaging/windows/build-msix.ps1` builds `target/msix/SkillsMate_<version>_x64.msix` on Windows (needs the Windows SDK for `makeappx`). The Release workflow runs it and keeps the package with the run as the `windows-store` artifact; it isn't part of the GitHub release, since an unsigned package can't be installed. Upload it to the app's submission in Partner Center: the Store signs it.

The package's identity in `packaging/windows/AppxManifest.xml` is the one Partner Center shows under Product identity; the Store refuses any other.

To try the package on a Windows computer, run `packaging/windows/build-msix.ps1 -Install` as administrator: it installs a copy signed with a certificate made on the spot, checks that the app starts and that a skill can be installed, updated, removed and restored from inside the package (`crates/skills-core/examples/package_check.rs`, in a folder of its own, not your skills), saves a picture of the screen as `target/msix/screenshot.png`, and removes the copy and the certificate again. To keep it installed, turn on Developer Mode, extract the `.msix` (it is a zip) and run `Add-AppxPackage -Register AppxManifest.xml` in the extracted folder.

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
