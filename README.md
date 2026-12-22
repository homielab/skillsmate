# SkillsMate

A fast, safe desktop app for managing the [skills.sh](https://www.skills.sh/) skills your coding agents use: Claude Code, Codex, Cursor, Gemini CLI and 70+ more. Written in Rust, with a native GPU-drawn interface built on [GPUI](https://gpui.rs).

[![CI](https://github.com/homielab/skillsmate/actions/workflows/ci.yml/badge.svg)](https://github.com/homielab/skillsmate/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

![SkillsMate Overview: skills installed, agents using them, recent updates and skills per agent](docs/screenshots/overview.png)

| Installed | Skill details | Discover |
| --- | --- | --- |
| ![Every global skill with its source, size and the agents that use it](docs/screenshots/installed.png) | ![A skill's SKILL.md, token cost and the agents that use it](docs/screenshots/skill.png) | ![Recommendations from skills.sh based on the skills you already use](docs/screenshots/discover.png) |

## Features

- **Overview:** skills installed, agents using them, disk used, last update, skills per agent, top sources, recent updates, and a "needs attention" list. With nothing installed yet, it welcomes you with the agents it found, a button that suggests popular official skills (nothing is loaded until you press it), and a link to Discover; with no agent found, it names the supported agents and the folders it looks for.
- **Installed:** every global skill, filtered as you type and by kind: changed, from skills.sh, local, or not visible to any agent.
- **Unused skills:** on Installed, **Unused lately** lists the skills Claude Code and Codex didn't use in the last 30 days and what they cost at every session start. Select them all to list them by name only, turn them off in Claude Code or remove them, with one Undo. New installs are left out, and nothing is listed until there is at least two weeks of history. Other agents keep no history SkillsMate can read, so their use isn't counted.
- **Projects:** the skills inside every project you opened in Claude Code or Codex, with the agents that load them and what they add to each session.
- **Always current:** skills added, removed or edited outside the app (the skills CLI, an agent, an editor) show up within about two seconds, without a manual refresh.
- **Plugins:** the skills that Claude Code plugins bring along, which sit in no skills folder: which plugins are enabled, where, and what their skills cost at every session start. Plugins you added on claude.ai are listed too, for the account Claude Code is signed in to, labelled "Synced from claude.ai"; they are managed there, so SkillsMate only shows them. Claude Code loads them in every project, so their skills count on Visibility like any enabled plugin's.
- **Visibility:** what Claude Code really lists of your skills in each project. Its listing has a budget (1% of the context window); when global, project and plugin skills together go over it, Claude Code silently drops descriptions and stops matching those skills. SkillsMate shows where that happens, by how much, the largest entries, descriptions cut at the per-skill cap, and skills hidden from the model.
- **Usage:** how often Claude Code and Codex really used each skill and when they last did, counted from their session transcripts on your computer, shown on Installed, a skill's details, Projects, Plugins and Visibility (split per agent when both use it). Only the counts are kept, so they survive the agents deleting old transcripts. With them, Visibility names the skills most likely to lose their description.
- **Visibility per project:** on the Visibility page, set how Claude Code lists each skill, for one project or for all: in full, by name only (still usable, no budget taken) or off. Where the listing is over budget, one button lists the skills Claude Code never used by name only. Changes go to Claude Code's own `skillOverrides` setting, keep everything else in the file, and can be undone.
- **Groups:** put global skills you use together in a group, such as Web or Writing, then turn whole groups on or off in each project. A skill that another group still needs stays on. It uses the same Claude Code setting as Visibility, in that project only, with Undo; other agents aren't affected.
- **Health:** checks every skill against the [Agent Skills spec](https://agentskills.io/specification) and how agents actually load skills: broken links, out-of-sync copies, skills no agent can see, invalid SKILL.md files, names and descriptions agents can't use well, oversized SKILL.md files, overlapping skills, bundled scripts, and how many tokens your skills add to every session. Broken links and drifted copies have one-click fixes, and all broken links can be removed at once. Overlapping skills can be compared side by side (description, size, token cost, usage, source) and settled in one click: list one by name only or turn it off in Claude Code, or remove it, each with Undo.
- **Updates:** compares installed skills with the versions published on skills.sh, file by file, shows exactly what changed, and tells your local edits apart from upstream updates for skills SkillsMate installed.
- **Preview:** read a skill before you install it, from Discover, Topics and recommendations: its SKILL.md, every file, token cost, what the local scan found and what skills.sh's auditors say. Nothing is saved to disk, and Install gives you exactly the files you read.
- **Install, update, remove, edit:** from Discover, Topics and recommendations. Installs land in `~/.agents/skills` and are linked into the agents you tick in the install dialog (all detected agents by default), exactly like `npx skills add -g -a`. Or install into one of your projects, from Discover, Topics or a skill's details: it goes into the project's `.agents/skills`, is linked for the agents the project uses and recorded in its `skills-lock.json`, exactly like `npx skills add` without `-g`. Update or remove project skills on the Projects page. **Update all** on Overview and Installed updates every skill with a new version on skills.sh that you haven't edited; on Installed, select several skills (shift-click for a range) to update or remove them together, with one Undo for the batch. Edit any SKILL.md in place; edits are validated before saving.
- **New skill:** on Installed or from <kbd>⌘K</kbd>, write a skill with a name, a description and optional instructions (empty starts from a When to use / Steps / Examples template). The name and description are checked against the Agent Skills spec and your installed skills as you type, with tips for a description agents can match. It is saved as `SKILL.md` in `~/.agents/skills` or a project you choose, linked for the agents found there like a local skill, and Undo removes it.
- **Install from GitHub or a folder:** for skills that aren't on skills.sh. On Installed or from <kbd>⌘K</kbd>, enter `owner/repo`, a github.com link (also to a branch or a folder) or pick a folder on your computer. SkillsMate lists the skills it finds by the same rules as the skills CLI, you tick the ones you want, and the local security scan shows its findings before you confirm. Skills from a repo are recorded in the lockfile with their path and folder hash like `skills add owner/repo -g` does; skills from a folder are installed as local skills. Public repos only, read over GitHub's API with no git needed; one Undo for the batch.
- **Export and import:** on Installed, **Export…** saves your global skills.sh skills (source, name and agents) to a JSON file, or to a shell script of `npx skills add … -g` lines when the name ends in `.sh`. **Import…** reads the JSON on another computer, lists what will be installed, what is already there and what can't be had, then installs the missing skills in one batch with one Undo. Local skills aren't on skills.sh, so they are named but not exported.
- **Nothing is lost:** every change moves the old version into a backup first (`<data dir>/SkillsMate/backups`), and Undo restores it. The Backups page lists every backup with its date, skill, change and size; restore any of them (the current version is backed up first, so a restore can be undone too), delete one, or delete all older than 7, 30 or 90 days.
- **Skill details:** rendered SKILL.md, files, token cost, which agents use it and how, with Add and Remove to give the skill to one more agent or take it from one, health findings, version, and what changed upstream. Jump to the files: open SKILL.md in your editor, show the folder in Finder, Explorer or your file manager, copy its path, or copy the skills CLI command that installs it. The same four are a right click away on any skill on Installed.
- **Recommendations:** suggestions from topics and repos you already use, and popular official skills, each with the reason it was picked.
- **Local security scan:** every skill, global, project and plugin, is read on your computer for the few things worth a human look: code that downloads and runs something, encoded commands, packed code that is unpacked and run, a SKILL.md that orders something to run at install, a bundled `node_modules` folder, data sent to webhooks and paste sites, hidden characters, instructions to keep things from you, reading credentials, destructive commands and switched-off permission checks. Findings show the file and line on Health, Projects and Plugins, and before you install. Before an update you see every changed line, with the risky ones marked, and what it adds that your copy doesn't have. Nothing is sent anywhere. It reads text patterns, so a clean result is not a guarantee. The same scan runs in CI: see [Check skills in CI](#check-skills-in-ci).
- **Audits:** checks installed skills against skills.sh's security partners (Gen Agent Trust Hub, Socket, Snyk, Runlayer, ZeroLeaks).
- **Discover, Official, Topics, Agents:** search skills.sh with skills from its official list first (install counts are reported to skills.sh and not verified), browse first-party skills from 100+ companies and curated topics, and see all supported agents.
- **Keyboard:** <kbd>⌘K</kbd> / <kbd>Ctrl K</kbd> jumps to any page, skill or action; <kbd>⌘1</kbd>–<kbd>⌘9</kbd> switch pages; <kbd>⌘R</kbd> rescans; <kbd>Esc</kbd> goes back.
- **App updates:** shows the version and checks GitHub releases for a newer SkillsMate each time it starts (not in the Mac App Store version).
- Light and dark mode follow the system; set `SKILLSMATE_THEME=dark` or `light` to override.

Online checks (updates, audits) run only when you ask, since they send the names of your skills to skills.sh. If you want updates found for you, tick "Check when SkillsMate starts" under Updates on Health: it is off by default and checks at most once a day, then Health and Overview show how many skills have an update. Installing from a GitHub repo contacts GitHub only when you ask for that repo. SkillsMate sends no telemetry.

## Install

Download the package for your system from the [Releases](https://github.com/homielab/skillsmate/releases) page.

With a package manager (coming soon, these aren't published yet):

```sh
brew install --cask homielab/tap/skillsmate    # macOS
winget install HomieLab.SkillsMate             # Windows
scoop install skillsmate                       # Windows, after adding the bucket
```

### macOS

Open `SkillsMate_<version>_universal.dmg` and drag SkillsMate to Applications. It runs on Apple silicon and Intel Macs with macOS 11 or newer.

The app is signed and notarized by Apple.

### Ubuntu / Debian (.deb)

```sh
sudo apt install ./SkillsMate_*_amd64.deb
```

SkillsMate appears in your app launcher. Remove it with `sudo apt remove skills-mate`. Works on Ubuntu 22.04 and newer.

### Any Linux distribution (AppImage)

```sh
chmod +x SkillsMate_*.AppImage
./SkillsMate_*.AppImage
```

On Ubuntu 22.04+, AppImages need FUSE 2: `sudo apt install libfuse2t64` (24.04) or `sudo apt install libfuse2` (22.04).

### Windows

Run `SkillsMate_<version>_x64-setup.exe`. The installer isn't signed yet, so Windows SmartScreen shows "Windows protected your PC": click **More info**, then **Run anyway**. If your browser blocks the download, choose **Keep** from its downloads list.

Each release includes a `SHA256SUMS` file to verify downloads: `sha256sum -c SHA256SUMS --ignore-missing`.

## Check skills in CI

`skillsmate-check` runs the local security scan on every skill in a repo, with no window and no network. It needs only Rust, not the app's graphics libraries:

```sh
cargo install --locked --git https://github.com/homielab/skillsmate skills-core
skillsmate-check .                              # every folder with a SKILL.md
skillsmate-check --allow hides-from-user .      # accept one rule; it is still shown
```

It exits with 0 when nothing serious was found, 1 for a serious finding, and 2 when something couldn't be read. Findings marked `note` are worth a look and don't fail the check. Links aren't followed, so files a skill links to outside its own folder aren't read; a `SKILL.md` that is a link counts as unread.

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
fastlane/        Mac App Store lanes and listing
docs/screenshots/ README screenshots
tools/
  gen_agents.py  Regenerates the agent registry from the upstream CLI source
```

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

## Compatibility with the `skills` CLI

SkillsMate reads and writes the same files as the official CLI ([vercel-labs/skills](https://github.com/vercel-labs/skills)), so you can mix both freely:

- Skills are stored in `<base>/.agents/skills/<name>`; other agents get symlinks (junctions on Windows) or copies in their own skills folders.
- Global installs are tracked in `~/.agents/.skill-lock.json` (or `$XDG_STATE_HOME/skills/.skill-lock.json`), project installs in `skills-lock.json`.
- The agent registry is generated from the upstream CLI's source (see [CONTRIBUTING.md](CONTRIBUTING.md#updating-the-agent-list)).

Unlike the CLI, SkillsMate never silently discards a lockfile it can't read, and it sends no telemetry.

## Contributing

Issues and pull requests are welcome. See [CONTRIBUTING.md](CONTRIBUTING.md), and report security issues privately as described in [SECURITY.md](SECURITY.md).

## Code signing policy

The Windows installer isn't signed yet: SkillsMate has applied to the SignPath Foundation's program for open source projects, and this policy applies once the application is approved.

Free code signing provided by [SignPath.io](https://about.signpath.io/), certificate by [SignPath Foundation](https://signpath.org/).

- Authors and reviewers: the [members](https://github.com/orgs/homielab/people) of the HomieLab organization. A change from anyone else comes as a pull request and is reviewed by a member before it is merged.
- Approvers: the [owners](https://github.com/orgs/homielab/people?query=role%3Aowner) of the HomieLab organization, who approve each signing request by hand.
- Signed files are built by GitHub Actions from this repository's source ([release.yml](.github/workflows/release.yml)).
- Privacy policy: [PRIVACY.md](PRIVACY.md). SkillsMate contacts skills.sh and GitHub only for the features that need them, and the downloadable versions ask GitHub for the latest release when they start; nothing else leaves your computer.

## License

SkillsMate is released under the [MIT License](LICENSE). Copyright © 2026 HomieLab.com.

SkillsMate is an independent project. It is not affiliated with or endorsed by skills.sh or Vercel.
