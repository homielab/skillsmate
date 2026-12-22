# Privacy policy

Last updated: December 23, 2026

SkillsMate is made by HomieLab.com. This policy covers the SkillsMate app for macOS, Linux and Windows.

## The short version

SkillsMate doesn't collect, store or sell any personal data. It has no accounts, no analytics and no tracking.

## What stays on your computer

SkillsMate reads and changes the skill folders your coding agents use, such as `~/.claude/skills` and `~/.agents/skills`, and the skills lockfile of the `skills` command-line tool. Backups of changed skills are kept on your computer, in SkillsMate's own data folder. None of this leaves your computer unless you use one of the online features below.

To show skills in projects and plugins, SkillsMate also reads, without changing them, the list of projects you opened in Claude Code and Codex, Claude Code's installed plugins and its settings. When you change how Claude Code lists a skill, SkillsMate edits the `skillOverrides` entry of Claude Code's settings file for that project or for your user, after backing the file up. To show which skills are actually used, it reads Claude Code's and Codex's session transcripts on your computer and keeps only a count and the latest date per skill in its own data folder: no prompts, replies or file contents are kept.

In the Mac App Store version, macOS asks you to choose your home folder once. SkillsMate only uses that access for the reading and changing described above.

## What is sent over the internet

SkillsMate contacts these services only when you use the feature that needs them, except for the check for a new SkillsMate version noted under GitHub:

- **skills.sh** (search, Discover, Official, Topics, the starter skills Overview suggests when you press Show suggestions, previewing, installing and updating skills): your search terms, and the names and sources of skills you preview, install or update. A preview also asks skills.sh for that skill's security audits.
- **skills.sh audits and update checks** (only when you click Check): the names and sources of your installed skills. Update on a skill that no check covered yet, or that you edited since its check, compares that one skill first, which sends its name and source and nothing about your other skills.
- **skills.sh update check at start** (off by default; only after you tick "Check when SkillsMate starts" on Health, and at most once a day): the names and sources of your installed skills, the same as when you click Check. Untick it to stop.
- **GitHub**: when you use Install from… with a repo, requests for that repo's file list and the files of the skills you pick; in the downloadable versions, when SkillsMate starts, at most once a day, and when you check for app updates yourself, a request for the latest SkillsMate release, and for its short notes when there is a newer one. You can turn off the check at start on About. Installing a new version from About downloads it from that GitHub release, when you click Install or, if you turned on downloading in the background, as soon as the check finds one. The Mac App Store and Microsoft Store versions never make this request.

These requests include no personal identifiers. The services may log your IP address as part of normal web traffic; see their own privacy policies.

## Children

SkillsMate is a developer tool and isn't directed at children.

## Changes

We'll update this page if the app's behavior changes. The date at the top shows the latest version.

## Contact

Questions: open an issue at https://github.com/homielab/skillsmate/issues.
