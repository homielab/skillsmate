# Changelog

## [Unreleased]

## [0.7.0] - 2026-12-24

### Added
- Health warns when agents have different versions of the same skill and there is no main copy to compare them with.
- Health and Visibility tell you when a global skill hides a project's skill of the same name from Claude Code.

### Fixed
- Windows: with `SKILLSMATE_THEME` set, the title bar takes the app's light or dark colour instead of the system's, also after the system switches between light and dark.
- An update is installed only when its signature names that exact version and file, so a file signed for another version or system is refused.

## [0.6.0] - 2026-12-23

### Added
- SkillsMate now speaks Vietnamese. It follows your system language, and About has a Language choice.
- About (under Setup): the version, what is new in it, and links to check for updates, star the project, send feedback, share, donate and see more HomieLab apps. After an update that brings something new, About carries a "New" mark until you open it.
- A new SkillsMate installs from inside the app: About shows what the new version brings, with Install and restart, Skip this version and Later. For the macOS .dmg, the Linux AppImage and the Windows installer; the download is checked against SkillsMate's signature before it is installed. A .deb, a Scoop install and the store versions are updated the way they were installed. About can also download new versions in the background (off unless you turn it on).
- The check for a new SkillsMate at start runs at most once a day and can be turned off on About (downloaded builds; the App Store updates its own).
- Skill details has an Open folder button at the top.
- Windows: SkillsMate is built for the Microsoft Store too. That version installs without the SmartScreen warning, is updated by the Store, and keeps its backups in `.skillsmate` in your home folder.
- Every list of skills shows each skill's folder: Installed, Projects, Plugins and Visibility.
- Select all and Deselect all on every list you tick: Installed (beside the filters, for what they show), the skills found by Install from… and the skills of a group.
- Plugins shows the plugins you added on claude.ai and their skills, so you can tell where those skills in your sessions come from. Claude Code loads them in every project, so Visibility counts them in the listing and its budget.
- Tables in a skill's instructions show as tables, on skill details and in the preview before installing, instead of one paragraph of `| … |` text. Cells wrap, so a wide table never widens the page; a very large table shows its first rows and columns and says how many more it has.

### Changed
- Projects opens as a short list of projects once there are more than three: click one to see its skills. The agents that load a project's skills are named once on the project, and Remove no longer shows in red on every row.
- Overview shows what your global skills cost at every session start in place of the disk size (the same figure as Health: the agent that loads the most), puts agents that see the same number of skills on one bar, and counts local skills among the sources.
- Installed shows use in a few words ("used 4×, last 5 days ago") so it is no longer cut off, and Install from… is the button that stands out.
- Every page and list that scrolls shows a scrollbar, so a long SKILL.md or list no longer looks as if it ends at the window's edge.
- Icons across the app: every page in the sidebar, the buttons, the numbers at the top of a page, section titles and empty lists.

### Fixed
- Settings are no longer lost: two things saved at the same moment at start could undo each other (a new setup then showed What's New, or a daily check ran twice), and a settings file that can't be read is kept as `settings.json.bad` instead of being written over. A newer version's settings survive a save by an older one.
- Dates follow your computer's time zone: Backups, Installed, Overview and skill details no longer show yesterday's date and "yesterday" for something done just after midnight.
- Update keeps a skill where the `skills` CLI put it: one installed as a copy for a single agent (`skills add -a <agent>`) is updated in that agent's folder, and is no longer moved to `.agents/skills` where other agents would load it too. One installed as copies (`skills add --copy`) has every copy updated, the one in `.agents/skills` too. Its backup is listed as an update, and what the CLI recorded about it in the lockfile stays.
- Undo keeps what you changed after the action: the version it takes away is saved under Setup › Backups ("Undone"), where you can restore it. Undoing many skills at once no longer pushes older backups out, and a folder that can't be fully removed is still saved whole.
- Undo, Restore and moving a skill to another disk keep the links inside a skill's folder, and stop instead of leaving out a file they can't read.
- Undoing a visibility change puts back only the skill visibility; everything else Claude Code wrote to its settings since stays.
- A restore that fails halfway leaves the skill as it was, with no half-copied folder.
- A full disk can no longer lose a skill: a remove, update, restore or undo that stops halfway leaves the skill in place or in a backup you can restore under Setup › Backups, also after a fix or an agent removal that stopped halfway.
- The security scan no longer stalls on a skill with one very long line, and a skill too large to check is read once, not twice.
- The security scan catches more ways to download and run a script: `|& bash`, a setting with spaces or `exec -a` before the shell, `. <( curl …)` with extra spaces, `iex` followed by a tab or by `irm('…')`, and `curl.exe`. Words split by more kinds of invisible characters are still found, and one stray byte in a text file such as a `.txt` no longer turns off the check for hidden instructions.
- Update on a skill that wasn't checked yet asks skills.sh about that skill only, not about every installed skill.
- An update check no longer offers an update for a skill you removed, updated or edited while it ran or since; a skill changed outside SkillsMate reads as not checked instead of up to date.
- "not checked" and "not on skills.sh" on Health count only skills that are still installed.
- Plugins counts a skill once when two enabled plugins share a name, like Visibility and Claude Code's own listing; the plugin whose skills are left out says so.
- Health no longer says every skill matches its published version when a skill was edited or added while the check ran, or after the skill that matched was removed.
- Update on a skill that turns out to be up to date says so instead of opening a dialog with nothing in it, and clicking Update twice while it checks asks skills.sh once.
- Overview keeps its "updates available" line after the list refreshes.
- On Windows, the app file's properties show SkillsMate as the product name.
- A confirmation that is open is never replaced by another one that finishes loading later; the late one is dropped with a message.
- Installing a skill you already have says that it replaces your copy, which goes to Backups.
- Backups names a single skill installed with Install from… by its name and "Installed", not "Several skills at once".
- The security check reads UTF-16 files (what Windows PowerShell writes), and the `.git`, `__pycache__` and `metadata.json` files in an installed skill's folder.
- The security check catches more ways to download and run code: `iex (irm …)`, `. <(curl …)`, and a pipe into `env -i bash` or `env X=1 bash`.
- "Tells the agent to keep something from you" is checked in every text file, not only Markdown, and a soft hyphen, joiner or variation selector can't split a phrase to hide it.
- `allowed-tools` written as a list is checked like the one-line form.
- Undo can be tried again after it fails, and undoing several skills at once changes nothing when one of them can't be undone.

## [0.5.1] - 2026-12-22

### Fixed
- On Windows, the app starts on computers without the Microsoft Visual C++ runtime.

## [0.5.0] - 2026-12-22

### Added
- Preview a skill before you install it: its instructions, every file, token cost, and what the security scan and skills.sh's auditors found.
- The security scan catches code that hides until it runs, skills that order your agent to run something at install, and bundled `node_modules` folders.
- See every changed line before you confirm an update, with the risky ones marked.
- Find skills you haven't used lately, see what they cost, and list them by name only, turn them off or remove them together.
- Put skills in groups, such as Web or Writing, and turn whole groups on or off for Claude Code in each project.
- Install skills into a single project, and update or remove them on the Projects page.
- Update every skill at once, or select several to update or remove together.
- Install from any public GitHub repo or a folder on your computer.
- Choose which agents get a skill, when you install it or later.
- Create a new skill in the app, with tips as you type.
- Restore any earlier version from the new Backups page.
- Compare overlapping skills side by side and keep the one you prefer.
- Export your skills and import them on another computer.
- Usage counts now include Codex.
- Open a skill's files, show its folder, or copy its path or install command.
- Let SkillsMate check for skill updates once a day at start. It is off until you turn it on.
- A welcome for new setups shows the agents it found and suggests popular skills when you ask.
- Check a repo's skills in CI with `skillsmate-check`, which fails on serious findings.

### Changed
- Search lists official skills first, because install counts can be inflated.
- Skills changed outside the app show up within seconds.
- Starts about twice as fast with hundreds of skills.
- Skill folders match skills CLI 1.12.1, and lockfiles from newer CLI versions are read but never changed.

### Fixed
- Update checks say so when skills.sh can't be reached, instead of showing every skill as current.
- Undo and Restore leave your skill alone when a backup is damaged.
- On Windows, removing, updating and undoing work for skills that agents use through a link.
- The security scan reads every file, whatever its size or name, and catches a download piped into a shell when it sits in backticks or is split over lines.
- A skill too large or too deeply nested to check is flagged on Health, and fails `skillsmate-check`, instead of passing as clean.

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
