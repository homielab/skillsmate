<h1 align="center">
  <img src="packaging/icons/skillsmate-256.png" width="96" alt=""><br>
  SkillsMate
</h1>

<p align="center">
  The desktop app for the <a href="https://www.skills.sh/">skills.sh</a> skills your coding agents use.<br>
  See what is installed, what it costs every session and whether it is safe, for Claude Code, Codex, Cursor, Gemini CLI and 70+ more.
</p>

<p align="center">
  <a href="https://github.com/homielab/skillsmate/releases/latest"><img src="https://img.shields.io/github/v/release/homielab/skillsmate" alt="Latest release"></a>
  <a href="https://github.com/homielab/skillsmate/actions/workflows/ci.yml"><img src="https://github.com/homielab/skillsmate/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue.svg" alt="License: MIT"></a>
  <img src="https://img.shields.io/badge/macOS%20%C2%B7%20Windows%20%C2%B7%20Linux-555" alt="macOS, Windows, Linux">
</p>

![SkillsMate Overview: skills installed, agents using them, what they cost every session and what needs attention](docs/screenshots/overview.png)

| Installed | Skill details | Health |
| --- | --- | --- |
| ![Every global skill with its source, folder, how often it is used and the agents that load it](docs/screenshots/installed.png) | ![A skill's SKILL.md, token cost, health findings and the agents that use it](docs/screenshots/skill.png) | ![Problems, warnings and tips for every skill, and what they cost at every session start](docs/screenshots/health.png) |

| Projects | Discover |
| --- | --- |
| ![The skills inside each project, what they add to every session and how often they are used](docs/screenshots/projects.png) | ![Recommendations from skills.sh based on the skills you already use](docs/screenshots/discover.png) |

Free and open source, written in Rust with a native GPU-drawn interface ([GPUI](https://gpui.rs)). No account, no telemetry. English and Vietnamese.

## What it does

**See what you have**
- Every skill in one place: global, per project and from Claude Code plugins, with the agents that load each one.
- What your skills cost at the start of every session, and where Claude Code silently drops descriptions because its listing is over budget.
- How often Claude Code and Codex really use each skill, so the ones you never use are easy to turn off or remove.

**Change it safely**
- Install, update, remove and edit, from skills.sh, a GitHub repo or a folder, for the agents and projects you choose.
- Read a skill before you install it, and every changed line before you update it.
- Every change is backed up first, with Undo and a Backups page to restore any earlier version.
- Groups switch sets of skills on or off per project; Export and Import move your setup to another computer.

**Keep it healthy**
- Health finds broken links, out-of-sync copies, invalid SKILL.md files and overlapping skills, most with a one-click fix.
- A local security scan flags download-and-run code, hidden instructions, credential reads and more. Nothing leaves your computer.
- Audits from skills.sh's security partners, on request.

**Find more**
- Search skills.sh, browse official skills from 100+ companies and curated topics, and get recommendations based on what you already use.
- <kbd>⌘K</kbd> / <kbd>Ctrl K</kbd> jumps to any page, skill or action.

It reads and writes the same files as the [`skills` CLI](https://github.com/vercel-labs/skills), so you can use both. The full list is in [docs/features.md](docs/features.md).

## Install

| System | Get it |
| --- | --- |
| **macOS** 11+, Apple silicon and Intel | [Mac App Store](https://apps.apple.com/app/skillsmate-agent-skills/id6833176697) · `brew install --cask homielab/tap/skillsmate` · [.dmg](https://github.com/homielab/skillsmate/releases/latest) |
| **Windows**, x64 | [Microsoft Store](https://apps.microsoft.com/detail/9P09X6FFRK8P) · Scoop (below) · [installer](https://github.com/homielab/skillsmate/releases/latest) |
| **Ubuntu** 22.04+ | PPA (below) · [.deb](https://github.com/homielab/skillsmate/releases/latest) |
| **Other Linux**, x86-64 | [AppImage](https://github.com/homielab/skillsmate/releases/latest) |

```sh
# Windows, with Scoop
scoop bucket add homielab https://github.com/homielab/scoop-bucket
scoop install homielab/skillsmate

# Ubuntu, with the PPA (updates arrive with your system's)
sudo add-apt-repository ppa:homielab/skillsmate
sudo apt install skills-mate

# Ubuntu / Debian, from the downloaded .deb
sudo apt install ./SkillsMate_*_amd64.deb

# Any Linux, AppImage (Ubuntu needs FUSE 2: libfuse2t64 on 24.04, libfuse2 on 22.04)
chmod +x SkillsMate_*.AppImage && ./SkillsMate_*.AppImage
```

- The macOS app is signed and notarized by Apple.
- The Windows installer isn't signed yet: on "Windows protected your PC", click **More info**, then **Run anyway**.
- The .dmg, the AppImage and the Windows installer update themselves from About; the stores, Homebrew, Scoop and the PPA update the app their own way.
- Each release has a `SHA256SUMS` file: `sha256sum -c SHA256SUMS --ignore-missing`.

## Privacy

Online checks (updates, audits) run only when you ask, because they send the names of your skills to skills.sh. The downloadable versions ask GitHub for the latest SkillsMate release at start, at most once a day, and About can turn that off. Nothing else leaves your computer: see the [privacy policy](PRIVACY.md) and [what goes online](docs/features.md#what-goes-online).

## Check skills in CI

`skillsmate-check` runs the local security scan on every skill in a repo, with no window and no network. It needs only Rust, not the app's graphics libraries:

```sh
cargo install --locked --git https://github.com/homielab/skillsmate skills-core
skillsmate-check .                              # every folder with a SKILL.md
skillsmate-check --allow hides-from-user .      # accept one rule; it is still shown
```

It exits with 0 when nothing serious was found, 1 for a serious finding, and 2 when something couldn't be read. Findings marked `note` are worth a look and don't fail the check. Links aren't followed, so files a skill links to outside its own folder aren't read; a `SKILL.md` that is a link counts as unread.

## Build from source

You need Rust 1.100 or newer. On macOS, Xcode (for the Metal shader compiler). On Debian/Ubuntu: `sudo apt install build-essential pkg-config libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libfontconfig-dev libfreetype-dev libx11-xcb-dev libxcb1-dev libvulkan-dev`.

```sh
cargo run                 # run the app
cargo test --workspace
packaging/macos/build-app.sh      # macOS: universal SkillsMate.app in target/macos/
cargo packager --release -f deb,appimage   # Linux packages (cargo install cargo-packager)
cargo packager --release -f nsis           # Windows installer
# Live checks against skills.sh (network; run when the site changes):
cargo test -p skills-core --test directory_live -- --ignored
# Live checks against GitHub (installing from a repo):
cargo test -p skills-core --test source_live -- --ignored
# Start and rescan times on a generated 500-skill library:
cargo test --release -p skillsmate time_large_library -- --ignored --nocapture
```

## Layout

```
crates/
  skills-core/   UI-free core: agent registry, lockfiles, SKILL.md parsing, scanning, skills.sh search
app/             The app (binary: `skillsmate`)
  src/data/      Turns core results into everything the window shows
  src/ui/        GPUI window: pages, shared widgets, overlays
packaging/
  icons/         App glyph (SVG), rendered PNGs, Windows .ico
  manifests.sh   Homebrew, winget and Scoop manifests for a published release
  macos/         macOS Info.plist, icon assets, entitlements, app/dmg/App Store build scripts
  windows/       Microsoft Store package: manifest, logos, build script
fastlane/        Mac App Store lanes and listing
docs/            Full feature list, README screenshots
tools/
  gen_agents.py  Regenerates the agent registry from the upstream CLI source
```

## Compatibility with the `skills` CLI

SkillsMate reads and writes the same files as the official CLI ([vercel-labs/skills](https://github.com/vercel-labs/skills)), so you can mix both freely:

- Skills are stored in `<base>/.agents/skills/<name>`; other agents get symlinks (junctions on Windows) or copies in their own skills folders.
- Global installs are tracked in `~/.agents/.skill-lock.json` (or `$XDG_STATE_HOME/skills/.skill-lock.json`), project installs in `skills-lock.json`.
- The agent registry is generated from the upstream CLI's source (see [CONTRIBUTING.md](CONTRIBUTING.md#updating-the-agent-list)).

Unlike the CLI, SkillsMate never silently discards a lockfile it can't read, and it sends no telemetry.

## Contributing

Issues and pull requests are welcome. See [CONTRIBUTING.md](CONTRIBUTING.md), and report security issues privately as described in [SECURITY.md](SECURITY.md).

## License

SkillsMate is released under the [MIT License](LICENSE). Copyright © 2026 HomieLab.com.

SkillsMate is an independent project. It is not affiliated with or endorsed by skills.sh or Vercel.
