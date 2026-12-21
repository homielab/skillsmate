//! Writing a new skill: checks a name and description against the Agent
//! Skills spec and the Health rules, and renders the SKILL.md.

use crate::health::{name_problem, says_when, DESCRIPTION_MAX, DESCRIPTION_SHORT};

/// What's wrong with a draft. `name` and `description` block saving; `tips`
/// are the Health page's advice and don't.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Check {
    pub name: Option<String>,
    pub description: Option<String>,
    pub tips: Vec<String>,
}

impl Check {
    pub fn ok(&self) -> bool {
        self.name.is_none() && self.description.is_none()
    }
}

/// Checks a draft. `taken` says whether a skill with that name (or folder)
/// already exists where it would go.
pub fn check(name: &str, description: &str, taken: impl Fn(&str) -> bool) -> Check {
    let mut out = Check::default();
    let name = name.trim();
    if name.is_empty() {
        out.name = Some("Give it a name, such as \"release-notes\".".into());
    } else if let Some(problem) = name_problem(name) {
        out.name = Some(format!("The name {problem}."));
    } else if taken(name) {
        out.name = Some(format!(
            "A skill named \"{name}\" is already installed there."
        ));
    }

    let description = one_line(description);
    let len = description.chars().count();
    if len == 0 {
        out.description =
            Some("Say what the skill does and when to use it; agents choose skills by it.".into());
    } else if len > DESCRIPTION_MAX {
        out.description = Some(format!(
            "{len} characters; the limit is {DESCRIPTION_MAX}. Some agents truncate or reject longer ones."
        ));
    } else {
        if len < DESCRIPTION_SHORT {
            out.tips
                .push("A longer description helps agents use the skill when they should.".into());
        }
        if !says_when(&description) {
            out.tips
                .push("Add \"Use when…\" so agents know when to pick it.".into());
        }
    }
    out
}

/// The body used when the user leaves it empty.
pub fn template_body(name: &str) -> String {
    format!("# {name}\n\n## When to use\n\n- \n\n## Steps\n\n1. \n\n## Examples\n\n")
}

/// The SKILL.md for a draft: frontmatter with the name and description (on
/// one line, quoted as YAML needs), then `body` or the template.
pub fn skill_md(name: &str, description: &str, body: &str) -> String {
    let name = name.trim();
    let description = serde_json::to_string(&one_line(description)).unwrap_or_default();
    let body = if body.trim().is_empty() {
        template_body(name)
    } else {
        let mut b = body.trim_start_matches(['\r', '\n']).to_owned();
        if !b.ends_with('\n') {
            b.push('\n');
        }
        b
    };
    // A JSON string is a valid YAML double-quoted scalar.
    format!("---\nname: {name}\ndescription: {description}\n---\n\n{body}")
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skill_md;

    #[test]
    fn explains_bad_names_and_descriptions() {
        let free = |_: &str| false;
        assert!(check("", "x", free).name.is_some());
        assert!(check("Release Notes", "x", free).name.is_some());
        assert!(check("a--b", "x", free).name.is_some());
        assert!(check(&"a".repeat(65), "x", free).name.is_some());
        assert!(check("pdf", "x", |n| n == "pdf").name.is_some());
        assert!(check("ok", "  \n ", free).description.is_some());
        assert!(check("ok", &"word ".repeat(300), free)
            .description
            .is_some());

        let good = check(
            "release-notes",
            "Writes release notes from merged pull requests. Use when preparing a release.",
            free,
        );
        assert!(good.ok() && good.tips.is_empty(), "{good:?}");
        let tips = check("release-notes", "Release notes.", free);
        assert!(tips.ok());
        assert_eq!(tips.tips.len(), 2);
    }

    #[test]
    fn renders_a_skill_md_that_parses_back() {
        let desc = "Fixes \"quoted\" things: colons, # hashes\nand 'quotes'. Use when stuck.";
        let text = skill_md(" tricky ", desc, "");
        let meta = skill_md::parse(&text).expect("valid SKILL.md");
        assert_eq!(meta.name, "tricky");
        assert_eq!(
            meta.description,
            "Fixes \"quoted\" things: colons, # hashes and 'quotes'. Use when stuck."
        );
        assert!(text.contains("## When to use"));

        let own = skill_md("mine", "Mine. Use when testing.", "# Mine\nDo it.");
        assert!(own.ends_with("# Mine\nDo it.\n"));
    }
}
