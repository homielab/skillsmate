# Changelog

## [Unreleased]

### Added
- Preview a skill before you install it: read its instructions and files, see its token cost, and what the security scan and skills.sh's auditors found.
- The security scan now catches hidden code that unpacks itself, skills that order your agent to run something at install, and bundled `node_modules` folders.
- See every changed line before you confirm an update, with the risky ones marked.
- Find skills you no longer use: Unused lately on Installed shows what they cost, and lists them by name only, turns them off or removes them together.
- Put skills in groups, such as Web or Writing, and turn whole groups on or off for Claude Code in each project.
- Check a repo's skills in CI with `skillsmate-check`: it runs the local security scan without a window or network and fails on serious findings.
- Install a skill into one of your projects instead of globally, and update or remove project skills from the Projects page, with a backup and Undo for every change.
- Update all skills with a new version on skills.sh in one step, or select several skills on Installed (shift-click for a range) to update or remove them together. One Undo restores the whole batch, and a skill that fails doesn't stop the others.
- Skills added, removed or edited outside the app, with the skills CLI, an agent or an editor, show up within a couple of seconds without pressing ⌘R.
- Set up a new computer or share your setup with a team: export your skills from Installed, import the file elsewhere, and see what will be installed first.
- Usage counts now include Codex: see how often Claude Code and Codex used each skill, on Installed and in a skill's details.
- Faster with large libraries: with 500 skills and 30 projects, the app shows your skills twice as fast at start, and picks up outside changes over three times as fast.
- A first-run welcome on Overview: with no skills installed, see which agents were found, and ask for a few popular official skills to start with. With no agent found, see which agents are supported and where SkillsMate looks for them.
- Create a new skill from Installed or ⌘K: give it a name, a description and optional instructions, see problems and tips as you type, then save it globally or into a project, linked for your agents. Undo removes it.
- Sort out overlapping skills from Health: compare the two side by side with their description, size, token cost, usage and source, then list one by name only or turn it off in Claude Code, or remove it. Every choice can be undone.
- Choose which agents get a skill: tick them when you install or create one, and add or remove an agent later from the skill's details. Updates keep your choice, and every change can be undone.
- Install skills that aren't on skills.sh: from Installed or ⌘K, enter a public GitHub repo (`owner/repo` or a link, also to a branch or folder) or pick a folder on your computer, tick the skills you want, read what the security scan found, then install. One Undo removes them.
- Check for skill updates when SkillsMate starts: tick it under Updates on Health. It is off by default, since it sends the names of your skills to skills.sh, and runs at most once a day. Health and Overview then show how many skills have an update.
- Jump from a skill to its files: on a skill's details, or with a right click on Installed, open SKILL.md in your editor, show the folder in Finder, Explorer or your file manager, copy its path, or copy the skills CLI command that installs it.
- Getting ready for `brew install --cask`, `winget install` and `scoop install`: `packaging/manifests.sh <version>` writes the Homebrew cask and the winget and Scoop manifests of a release. They aren't published yet.
- A Backups page lists every backup with its date, skill, change and size. Restore any of them, not only the last change, and undo the restore; delete one, or delete all older than 7, 30 or 90 days.

### Changed
- Search lists skills from skills.sh's official list first, with an Official label, instead of trusting install counts alone.
- Agent paths now match the skills CLI 1.12.1 (upstream commit fbf1a44). Windsurf, Roo, Kiro, Junie, Goose, Qwen Code and 23 more agents now read the shared `.agents/skills` folder, so installing for them needs no extra copy or link; skills in their old folders, such as `.windsurf/skills` or `~/.codeium/windsurf/skills`, still show up. Antigravity, Cortex, Hermes, Ona and OpenClaw get a link in their own global folder. Hermes, Qwen Code, Reasonix and OpenClaw follow their home-folder variables (`HERMES_HOME`, `QWEN_HOME`, `REASONIX_HOME`, `OPENCLAW_HOME`, `OPENCLAW_STATE_DIR`). iFlow CLI is no longer listed, as upstream dropped it.
- A skills lockfile from a newer skills CLI is now read, so update history still shows, but SkillsMate never changes it.

## [0.4.0] - 2026-12-21

First release of this repository.

### Added
- A native desktop app for the skills.sh skills of Claude Code, Codex, Cursor, Gemini CLI and 70+ more coding agents, written in Rust with a GPU-drawn interface. It starts fast, uses little memory and scrolls smoothly through long lists.
- Overview, Installed, Projects and Plugins: every skill on your computer, where it comes from, which agents use it and what it costs at every session start.
- Visibility: what Claude Code really lists of your skills in each project, and per project whether each skill is listed in full, by name only or not at all.
- Health and a local security scan: broken links, out-of-sync copies, invalid SKILL.md files and risky content, with one-click fixes. Nothing leaves your computer.
- Install, update, remove and edit skills, with a backup and Undo for every change.
- Discover, Official and Topics to browse skills.sh, with recommendations based on the skills you already use.
- A ⌘K / Ctrl K command palette, light and dark mode.
- Downloads for macOS (signed and notarized), Linux (deb, AppImage) and Windows.
