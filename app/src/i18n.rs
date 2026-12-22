//! The app's languages: English, which the code is written in, and
//! Vietnamese from `app/lang/vi.txt`.
//!
//! Text the user reads goes through one of these, with the English text as
//! the key:
//! - `t!("Installed")`: the text in the app's language (`&'static str`).
//! - `t!("{} of {} selected", a, b)`: the same, filled in (`String`). Only
//!   `{}` and `{0}`, `{1}`… are placeholders (a translation may reorder
//!   them); format the numbers first.
//! - `plural(n, "skill", "skills")` (`data::state`): "3 skills".
//! - `tk!("Overview")` marks a text kept in a `const` or `static`; whoever
//!   shows it calls [`tr`].
//!
//! A test reads the sources and fails when one of these texts has no
//! Vietnamese line, so a new text can't be forgotten.

use std::collections::HashMap;
use std::fmt::Display;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::OnceLock;

use skills_core::settings::Settings;
use skills_core::Env;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    En,
    Vi,
}

/// What the user picked on About.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    System,
    Is(Lang),
}

impl Lang {
    /// From a language tag such as `vi`, `vi-VN` or `vi_VN.UTF-8`.
    fn from_tag(tag: &str) -> Option<Self> {
        let tag = tag.trim().to_ascii_lowercase();
        let code = tag.split(['-', '_', '.']).next().unwrap_or("");
        match code {
            "vi" => Some(Self::Vi),
            "en" => Some(Self::En),
            _ => None,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::Vi => "vi",
        }
    }
}

impl Choice {
    /// From the saved setting.
    pub fn from_setting(saved: Option<&str>) -> Self {
        saved
            .and_then(Lang::from_tag)
            .map_or(Self::System, Self::Is)
    }

    pub fn to_setting(self) -> Option<String> {
        match self {
            Self::System => None,
            Self::Is(lang) => Some(lang.code().to_owned()),
        }
    }

    /// The language this choice means on this computer.
    pub fn lang(self) -> Lang {
        match self {
            Self::Is(lang) => lang,
            Self::System => system(),
        }
    }
}

/// The system's language when the app has it, else English.
fn system() -> Lang {
    sys_locale::get_locale()
        .and_then(|tag| Lang::from_tag(&tag))
        .unwrap_or(Lang::En)
}

static LANG: AtomicU8 = AtomicU8::new(0);

pub fn lang() -> Lang {
    match LANG.load(Ordering::Relaxed) {
        1 => Lang::Vi,
        _ => Lang::En,
    }
}

pub fn set_lang(lang: Lang) {
    LANG.store(lang as u8, Ordering::Relaxed);
}

/// At start: the saved choice, else the system's language. Debug builds take
/// `SKILLSMATE_LANG=vi|en` first.
pub fn init(env: Option<&Env>) {
    let forced = cfg!(debug_assertions)
        .then(|| std::env::var("SKILLSMATE_LANG").ok())
        .flatten()
        .and_then(|tag| Lang::from_tag(&tag));
    let saved = env.and_then(|env| Settings::load(env).language);
    set_lang(forced.unwrap_or_else(|| Choice::from_setting(saved.as_deref()).lang()));
}

const VI: &str = include_str!("../lang/vi.txt");

/// The lines of a language file: blocks apart by an empty line, each the
/// English text and under it the translation. `\n` stands for a line break,
/// `#` starts a comment line.
fn parse(text: &'static str) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    let mut lines = text
        .lines()
        .filter(|l| !l.starts_with('#'))
        .map(str::trim_end);
    while let Some(en) = lines.next() {
        if en.is_empty() {
            continue;
        }
        let to = lines.next().unwrap_or("");
        pairs.push((en.replace("\\n", "\n"), to.replace("\\n", "\n")));
    }
    pairs
}

fn vi() -> &'static HashMap<String, &'static str> {
    static MAP: OnceLock<HashMap<String, &'static str>> = OnceLock::new();
    MAP.get_or_init(|| {
        parse(VI)
            .into_iter()
            .map(|(en, to)| (en, &*Box::leak(to.into_boxed_str())))
            .collect()
    })
}

/// `en` in `lang`; `en` itself when there is no translation.
pub fn tr_in(lang: Lang, en: &str) -> &str {
    match lang {
        Lang::En => en,
        Lang::Vi => vi().get(en).copied().unwrap_or(en),
    }
}

/// `en` in the app's language.
pub fn tr(en: &str) -> &str {
    tr_in(lang(), en)
}

/// `template` with its `{}` / `{0}` placeholders replaced by `args`; `{{`
/// and `}}` are braces.
pub fn fill(template: &str, args: &[&dyn Display]) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let mut next = 0;
    let mut rest = template;
    while let Some(at) = rest.find(['{', '}']) {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        if tail.starts_with("{{") || tail.starts_with("}}") {
            out.push_str(&tail[..1]);
            rest = &tail[2..];
        } else if let Some(end) = tail.strip_prefix('{').and_then(|t| t.find('}')) {
            let index = tail[1..=end].parse().unwrap_or(next);
            next = index + 1;
            if let Some(arg) = args.get(index) {
                out.push_str(&arg.to_string());
            }
            rest = &tail[end + 2..];
        } else {
            out.push_str(&tail[..1]);
            rest = &tail[1..];
        }
    }
    out.push_str(rest);
    out
}

/// "1 skill", "3 skills", "6,802 skills"; Vietnamese has one form.
pub fn count(n: usize, one: &str, many: &str) -> String {
    let number = skills_core::stats::format_count(n as u64);
    match lang() {
        Lang::En if n == 1 => format!("1 {one}"),
        Lang::En => format!("{number} {many}"),
        Lang::Vi => format!("{number} {}", tr(one)),
    }
}

/// Text in the app's language: see the module's notes.
#[macro_export]
macro_rules! t {
    ($text:literal) => {
        $crate::i18n::tr($text)
    };
    ($text:literal, $($arg:expr),+ $(,)?) => {
        $crate::i18n::fill(
            $crate::i18n::tr($text),
            &[$(&$arg as &dyn ::std::fmt::Display),+],
        )
    };
}

/// Marks a text kept in a `const`; it is translated by [`tr`] where shown.
#[macro_export]
macro_rules! tk {
    ($text:literal) => {
        $text
    };
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::path::Path;

    use super::*;

    #[test]
    fn fills_in_order_or_by_number() {
        assert_eq!(fill("{} of {}", &[&2, &"five"]), "2 of five");
        assert_eq!(fill("{1} trong {0}", &[&2, &"five"]), "five trong 2");
        assert_eq!(fill("{{{}}} 100%", &[&"x"]), "{x} 100%");
        assert_eq!(fill("no args {", &[]), "no args {");
        assert_eq!(t!("{} — {}", 1, "a"), "1 — a");
    }

    #[test]
    fn languages_come_from_tags_and_settings() {
        assert_eq!(Lang::from_tag("vi_VN.UTF-8"), Some(Lang::Vi));
        assert_eq!(Lang::from_tag("en-GB"), Some(Lang::En));
        assert_eq!(Lang::from_tag("fr-FR"), None);
        assert_eq!(Choice::from_setting(Some("vi")), Choice::Is(Lang::Vi));
        assert_eq!(Choice::from_setting(Some("xx")), Choice::System);
        assert_eq!(Choice::from_setting(None).to_setting(), None);
        assert_eq!(Choice::Is(Lang::Vi).to_setting().as_deref(), Some("vi"));
    }

    #[test]
    fn untranslated_text_stays_english() {
        assert_eq!(tr_in(Lang::Vi, "no such text here"), "no such text here");
        assert_eq!(tr_in(Lang::En, "About"), "About");
    }

    /// The numbers of the placeholders in `text`, in order of use.
    fn holes(text: &str) -> Vec<usize> {
        let mut found = Vec::new();
        let mut next = 0;
        let text = text.replace("{{", "").replace("}}", "");
        let mut rest = text.as_str();
        while let Some(at) = rest.find('{') {
            let Some(end) = rest[at..].find('}') else {
                break;
            };
            let index = rest[at + 1..at + end].parse().unwrap_or(next);
            next = index + 1;
            found.push(index);
            rest = &rest[at + end + 1..];
        }
        found.sort_unstable();
        found
    }

    /// The string literal `code` starts with, unescaped.
    fn literal(code: &str) -> Option<String> {
        let mut chars = code.strip_prefix('"')?.chars();
        let mut out = String::new();
        loop {
            match chars.next()? {
                '"' => return Some(out),
                '\\' => match chars.next()? {
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    'u' => {
                        let hex: String =
                            chars.by_ref().skip(1).take_while(|c| *c != '}').collect();
                        out.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?);
                    }
                    '\n' => {
                        // A line continuation: skip the next line's indent.
                        let rest = chars.as_str().trim_start();
                        chars = rest.chars();
                    }
                    other => out.push(other),
                },
                c => out.push(c),
            }
        }
    }

    /// Every text of `source` that goes through `t!`, `tk!` or `plural`,
    /// with whether it is filled in.
    fn texts(source: &str) -> Vec<(String, bool)> {
        let mut found = Vec::new();
        for (marker, filled) in [("t!(", true), ("tk!(", false), ("plural(", false)] {
            for (at, _) in source.match_indices(marker) {
                let named = source[..at]
                    .chars()
                    .next_back()
                    .is_some_and(|c| c.is_alphanumeric() || c == '_');
                if named {
                    continue;
                }
                let after = &source[at + marker.len()..];
                let start = if marker == "plural(" {
                    // The singular is the first text of the call.
                    match after.find(['"', ';', '{']) {
                        Some(i) if after[i..].starts_with('"') => i,
                        _ => continue,
                    }
                } else {
                    after.len() - after.trim_start().len()
                };
                let Some(text) = literal(&after[start..]) else {
                    continue;
                };
                let rest = after[start..].trim_start();
                let args = filled && !rest[text_len(rest)..].trim_start().starts_with(')');
                found.push((text, args));
            }
        }
        found
    }

    /// Length in `code` of the string literal it starts with.
    fn text_len(code: &str) -> usize {
        let mut escaped = false;
        for (i, c) in code.char_indices().skip(1) {
            match c {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '"' => return i + 1,
                _ => {}
            }
        }
        code.len()
    }

    fn sources(dir: &Path, out: &mut Vec<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                sources(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") && !path.ends_with("i18n.rs") {
                // A Windows checkout may end lines with \r\n.
                out.extend(std::fs::read_to_string(&path).map(|s| s.replace("\r\n", "\n")));
            }
        }
    }

    #[test]
    fn every_text_has_its_vietnamese() {
        let mut files = Vec::new();
        sources(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut files,
        );
        let used: Vec<(String, bool)> = files.iter().flat_map(|f| texts(f)).collect();
        assert!(used.len() > 20, "the sources weren't read");

        let pairs = parse(VI);
        let mut missing = BTreeSet::new();
        for (en, filled) in &used {
            match vi().get(en) {
                None => {
                    missing.insert(en.replace('\n', "\\n"));
                }
                Some(to) if *filled => {
                    // A translation may leave one out ("is" / "are"), never add one.
                    let known = holes(en);
                    assert!(
                        holes(to).iter().all(|h| known.contains(h)),
                        "placeholders of: {en}"
                    );
                }
                Some(_) => {}
            }
        }
        assert!(
            missing.is_empty(),
            "add to app/lang/vi.txt:\n\n{}\n",
            missing.into_iter().collect::<Vec<_>>().join("\n\n")
        );

        // The file has no line twice, none empty and none left over; what
        // follows `# skills-core` are texts the core makes.
        let own = VI.split("# skills-core").next().unwrap_or(VI);
        let known: BTreeSet<&str> = used.iter().map(|(en, _)| en.as_str()).collect();
        let mut seen = BTreeSet::new();
        for (en, to) in &pairs {
            assert!(!to.trim().is_empty(), "no translation: {en}");
            assert!(seen.insert(en.as_str()), "twice in vi.txt: {en}");
        }
        for (en, _) in parse(Box::leak(own.to_owned().into_boxed_str())) {
            assert!(known.contains(en.as_str()), "no longer used: {en}");
        }
    }

    /// The texts the core hands over in English, which `data` translates
    /// where it shows them: each has its Vietnamese, and each line under
    /// `# skills-core` is still a text of the core word for word, so a
    /// reworded one can't quietly stay English.
    #[test]
    fn core_texts_have_their_vietnamese() {
        use skills_core::manage::UpdateState;
        use skills_core::security::Rule;

        let core = Path::new(env!("CARGO_MANIFEST_DIR")).join("../crates/skills-core/src");
        let mut files = Vec::new();
        sources(&core, &mut files);
        assert!(files.len() > 5, "the core's sources weren't read");

        let mut texts: Vec<String> = Vec::new();
        for rule in Rule::ALL {
            texts.push(rule.title().to_owned());
            texts.push(rule.why().to_owned());
        }
        texts.extend(UpdateState::ALL.iter().map(|s| s.label().to_owned()));
        // Health's fixed titles and reasons: a text alone on its line.
        let health = std::fs::read_to_string(core.join("health.rs")).unwrap_or_default();
        let code = health.split("#[cfg(test)]").next().unwrap_or("");
        for line in code.lines().map(str::trim) {
            let Some(text) = literal(line) else { continue };
            let after = &line[text_len(line)..];
            let whole = matches!(after, ".into()," | ".to_owned(),");
            if whole && !text.contains('{') && text.contains(' ') {
                texts.push(text);
            }
        }
        assert!(texts.len() > 30, "the core's texts weren't found");
        let missing: Vec<String> = texts
            .into_iter()
            .filter(|t| !vi().contains_key(t))
            .collect();
        assert!(
            missing.is_empty(),
            "add to app/lang/vi.txt under # skills-core:\n\n{}\n",
            missing.join("\n\n")
        );

        let section = VI.split("# skills-core").nth(1).unwrap_or("");
        for (en, _) in parse(Box::leak(section.to_owned().into_boxed_str())) {
            let quoted = format!("\"{}\"", en.replace('"', "\\\""));
            assert!(
                files.iter().any(|f| f.contains(&quoted)),
                "no longer a text of skills-core: {en}"
            );
        }
    }
}
