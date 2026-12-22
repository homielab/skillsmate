//! Online directory pages: Discover (search and recommendations), Official
//! and Topics.
//!
//! Official and Topics are fetched the first time they're asked for and kept
//! for the session; `force` fetches again.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use skills_core::directory::{to_skill_slug, Official, Topic, TopicDetail, SITE_BASE};
use skills_core::recommend::{recommend, Installed};
use skills_core::sanitize::sanitize_name;
use skills_core::search::{format_installs, SearchHit, MIN_QUERY_LEN};

use crate::data::preview::Previewed;
use crate::data::state::{plural, AppState, State};

const MAX_RECOMMENDATIONS: usize = 12;
const MAX_STARTERS: usize = 6;
/// How long the first search waits for the official list.
const OFFICIAL_WAIT: Duration = Duration::from_secs(4);

#[derive(Default)]
pub struct ExploreState {
    pub official: Option<Official>,
    /// Search asked for the official list once; it doesn't wait for it again.
    pub official_tried: bool,
    pub previewed: Option<Previewed>,
    pub topics: Option<Vec<Topic>>,
    pub topic_cache: HashMap<String, TopicDetail>,
}

/// Whether `(source, name)` is installed, matching by name or slug.
fn is_installed(installed: &HashSet<(String, String)>, source: &str, name: &str) -> bool {
    let slug = to_skill_slug(name);
    installed
        .iter()
        .any(|(s, n)| s == source && (n == name || to_skill_slug(n) == slug))
}

/// Only GitHub `owner/repo` sources can be downloaded from skills.sh.
fn installable(source: &str) -> bool {
    source.matches('/').count() == 1
}

/// A skill on skills.sh, as listed in search results, topics and
/// recommendations.
pub struct SkillCard {
    pub name: String,
    /// Description, or why it's recommended. May be empty.
    pub description: String,
    pub source: String,
    pub slug: String,
    /// "12.3K installs", or "".
    pub installs: String,
    pub url: String,
    pub installed: bool,
    pub installable: bool,
    /// From a repo on skills.sh's official list.
    pub official: bool,
}

pub struct CardList {
    pub rows: Vec<SkillCard>,
    pub status: String,
}

// ----------------------------------------------------------------- search

/// Searches skills.sh. The UI debounces and drops stale responses.
pub async fn search(state: &AppState, query: String) -> Result<CardList, String> {
    let query = query.trim().to_owned();
    if query.chars().count() < MIN_QUERY_LEN {
        return Ok(CardList {
            rows: Vec::new(),
            status: String::new(),
        });
    }
    let client = state
        .search
        .clone()
        .ok_or(t!("Online features are unavailable."))?;
    let (hits, ()) = tokio::join!(client.search(&query, None), official_for_search(state));
    let hits = hits.map_err(|e| t!("Search failed: {}", e))?;
    Ok(results(&state.lock(), &query, hits))
}

/// Gets the official list for the first search, so official skills can go
/// first. A search doesn't fail or wait long for it.
async fn official_for_search(state: &AppState) {
    {
        let st = state.lock();
        if st.explore.official.is_some() || st.explore.official_tried {
            return;
        }
    }
    let _ = tokio::time::timeout(OFFICIAL_WAIT, fetch_official(state, false)).await;
    // Only now: a search typed meanwhile has to wait for the list too.
    state.lock().explore.official_tried = true;
}

/// Whether a repo is on the official list, once that is loaded.
fn is_official(st: &State, source: &str) -> bool {
    st.explore
        .official
        .as_ref()
        .is_some_and(|o| o.has_repo(source))
}

/// Search results: official skills first, then as skills.sh ranks them, by
/// an install count anyone can inflate.
fn results(st: &State, query: &str, hits: Vec<SearchHit>) -> CardList {
    let installed = &st.library.installed;
    let mut rows: Vec<SkillCard> = hits
        .iter()
        .map(|h| SkillCard {
            name: h.name.clone(),
            description: String::new(),
            source: h.source.clone(),
            // The id is `{source}/{slug}`.
            slug: h
                .slug
                .strip_prefix(&format!("{}/", h.source))
                .unwrap_or(&h.name)
                .to_owned(),
            installs: format_installs(h.installs),
            url: h.page_url(SITE_BASE),
            installed: is_installed(installed, &h.source, &h.name),
            installable: installable(&h.source),
            official: is_official(st, &h.source),
        })
        .collect();
    rows.sort_by_key(|r| !r.official);
    let status = if rows.is_empty() {
        t!("No skills match \"{}\".", query)
    } else {
        let found = plural(rows.len(), "result", "results");
        if rows.iter().any(|r| r.official) {
            t!(
                "{}, official first · install counts are reported to skills.sh and not verified",
                found
            )
        } else {
            t!(
                "{} · install counts are reported to skills.sh and not verified",
                found
            )
        }
    };
    CardList { rows, status }
}

// --------------------------------------------------------------- official

pub struct OfficialRow {
    pub owner: String,
    pub stats: String,
    /// Most installed skills, for the row's second line.
    pub top: Vec<String>,
    /// "3 installed", or "".
    pub installed: String,
    pub url: String,
}

pub struct OfficialView {
    pub rows: Vec<OfficialRow>,
    pub status: String,
}

/// Fetches the official list unless the session already has it.
async fn fetch_official(state: &AppState, force: bool) -> Result<(), String> {
    if force || state.lock().explore.official.is_none() {
        let client = state.directory()?;
        let official = client
            .official()
            .await
            .map_err(|e| t!("Couldn't load the official list: {}", e))?;
        state.lock().explore.official = Some(official);
    }
    Ok(())
}

/// Popular official skills, one per company, for the welcome on an empty
/// Overview.
pub async fn starters(state: &AppState) -> Result<CardList, String> {
    fetch_official(state, false).await?;
    let st = state.lock();
    let Some(official) = &st.explore.official else {
        return Err(t!("Couldn't load the official list.").into());
    };
    let installed = &st.library.installed;
    let rows: Vec<SkillCard> = official
        .starters(MAX_STARTERS, 1)
        .into_iter()
        .map(|(repo, skill)| {
            let slug = to_skill_slug(&skill.name);
            SkillCard {
                name: skill.name.clone(),
                description: String::new(),
                source: repo.to_owned(),
                url: format!("{SITE_BASE}/{repo}/{slug}"),
                slug,
                installs: format_installs(skill.installs),
                installed: is_installed(installed, repo, &skill.name),
                installable: installable(repo),
                official: true,
            }
        })
        .collect();
    Ok(CardList {
        status: plural(rows.len(), "skill", "skills"),
        rows,
    })
}

/// Companies that publish first-party skills, filtered by company, repo or
/// skill name.
pub async fn official(
    state: &AppState,
    force: bool,
    filter: String,
) -> Result<OfficialView, String> {
    fetch_official(state, force).await?;
    let st = state.lock();
    let Some(official) = &st.explore.official else {
        return Err(t!("Couldn't load the official list.").into());
    };
    let needle = filter.trim().to_lowercase();
    let installed = &st.library.installed;
    let rows = official
        .owners
        .iter()
        .filter(|o| {
            needle.is_empty()
                || o.owner.to_lowercase().contains(&needle)
                || o.repos.iter().any(|r| {
                    r.repo.to_lowercase().contains(&needle)
                        || r.skills
                            .iter()
                            .any(|s| s.name.to_lowercase().contains(&needle))
                })
        })
        .map(|o| {
            let prefix = format!("{}/", o.owner);
            // Installed skills are recorded under both their frontmatter
            // name and folder name; normalising collapses the pair.
            let mine = installed
                .iter()
                .filter(|(src, _)| src.starts_with(&prefix) || *src == o.owner)
                .map(|(src, name)| (src, sanitize_name(name)))
                .collect::<HashSet<_>>()
                .len();
            let installs = format_installs(o.total_installs);
            let mut stats = format!(
                "{} · {}",
                plural(o.repos.len(), "repo", "repos"),
                plural(o.skill_count(), "skill", "skills")
            );
            if !installs.is_empty() {
                stats.push_str(&format!(" · {installs}"));
            }
            OfficialRow {
                owner: o.owner.clone(),
                stats,
                top: o.top_skills(4).into_iter().map(str::to_owned).collect(),
                installed: if mine == 0 {
                    String::new()
                } else {
                    t!("{} installed", mine)
                },
                url: format!("{SITE_BASE}/{}", o.owner),
            }
        })
        .collect();
    let total_skills: usize = official.owners.iter().map(|o| o.skill_count()).sum();
    Ok(OfficialView {
        rows,
        status: t!(
            "{} from {} companies that build the technology",
            plural(total_skills, "skill", "skills"),
            official.owners.len()
        ),
    })
}

// ----------------------------------------------------------------- topics

pub struct TopicRow {
    pub slug: String,
    pub title: String,
    pub description: String,
    /// "24 skills", or "".
    pub count: String,
}

pub async fn topics(state: &AppState, force: bool) -> Result<Vec<TopicRow>, String> {
    if force || state.lock().explore.topics.is_none() {
        let client = state.directory()?;
        let topics = client
            .topics()
            .await
            .map_err(|e| t!("Couldn't load topics: {}", e))?;
        let mut st = state.lock();
        if force {
            st.explore.topic_cache.clear();
        }
        st.explore.topics = Some(topics);
    }
    let st = state.lock();
    Ok(st
        .explore
        .topics
        .iter()
        .flatten()
        .map(|t| TopicRow {
            slug: t.slug.clone(),
            title: t.title.clone(),
            description: t.description.clone(),
            count: t
                .skill_count
                .map(|n| plural(n as usize, "skill", "skills"))
                .unwrap_or_default(),
        })
        .collect())
}

pub struct TopicView {
    pub title: String,
    pub description: String,
    pub status: String,
    pub rows: Vec<SkillCard>,
}

/// The skills in one topic.
pub async fn topic(state: &AppState, slug: String) -> Result<TopicView, String> {
    let cached = state.lock().explore.topic_cache.get(&slug).cloned();
    let detail = match cached {
        Some(detail) => detail,
        None => {
            let client = state.directory()?;
            let detail = client
                .topic(&slug)
                .await
                .map_err(|e| t!("Couldn't load this topic: {}", e))?;
            state
                .lock()
                .explore
                .topic_cache
                .insert(slug, detail.clone());
            detail
        }
    };
    let st = state.lock();
    let installed = &st.library.installed;
    let rows: Vec<SkillCard> = detail
        .skills
        .iter()
        .map(|s| SkillCard {
            name: s.name.clone(),
            description: s.description.clone(),
            source: s.source.clone(),
            slug: s.id.rsplit('/').next().unwrap_or(&s.name).to_owned(),
            installs: String::new(),
            url: s.url(),
            installed: is_installed(installed, &s.source, &s.name),
            installable: installable(&s.source),
            official: is_official(&st, &s.source),
        })
        .collect();
    let mine = rows.iter().filter(|r| r.installed).count();
    let mut status = plural(rows.len(), "skill", "skills");
    if mine > 0 {
        status.push_str(&t!(" · {} installed", mine));
    }
    Ok(TopicView {
        title: detail.title,
        description: detail.description,
        status,
        rows,
    })
}

// -------------------------------------------------------- recommendations

/// Suggestions from the topics and repos the user already uses, and popular
/// official skills. With `fetch`, first downloads whatever that needs and
/// isn't cached yet; without, recomputes from what's cached (after an
/// install, say).
pub async fn recommendations(state: &AppState, fetch: bool) -> Result<CardList, String> {
    if fetch {
        if let Some(client) = state.directory.clone() {
            let (need_official, cached_topics, cached_slugs) = {
                let st = state.lock();
                let ex = &st.explore;
                (
                    ex.official.is_none(),
                    ex.topics.clone(),
                    ex.topic_cache.keys().cloned().collect::<HashSet<_>>(),
                )
            };
            let official = if need_official {
                client.official().await.ok()
            } else {
                None
            };
            let fetched_topics = if cached_topics.is_none() {
                client.topics().await.ok()
            } else {
                None
            };
            let mut details = Vec::new();
            for t in fetched_topics
                .as_ref()
                .or(cached_topics.as_ref())
                .into_iter()
                .flatten()
            {
                if !cached_slugs.contains(&t.slug) {
                    if let Ok(d) = client.topic(&t.slug).await {
                        details.push((t.slug.clone(), d));
                    }
                }
            }
            let mut st = state.lock();
            let ex = &mut st.explore;
            if official.is_some() {
                ex.official = official;
            }
            if fetched_topics.is_some() {
                ex.topics = fetched_topics;
            }
            ex.topic_cache.extend(details);
        }
    }
    Ok(recommend_from_cache(&state.lock()))
}

fn recommend_from_cache(st: &State) -> CardList {
    let ex = &st.explore;
    let topics: Vec<(Topic, TopicDetail)> = ex
        .topics
        .iter()
        .flatten()
        .filter_map(|t| Some((t.clone(), ex.topic_cache.get(&t.slug)?.clone())))
        .collect();
    let recs = recommend(
        &Installed {
            pairs: &st.library.installed,
        },
        ex.official.as_ref(),
        &topics,
        MAX_RECOMMENDATIONS,
    );
    let status = if recs.is_empty() && ex.official.is_none() {
        t!("Couldn't reach skills.sh")
    } else if st.library.installed.is_empty() {
        t!("Popular official skills to start with")
    } else {
        t!("Based on the skills you already use")
    };
    CardList {
        rows: recs
            .into_iter()
            .map(|r| SkillCard {
                name: r.name,
                description: r.reason,
                installs: String::new(),
                url: r.url,
                installed: false,
                installable: installable(&r.source),
                official: is_official(st, &r.source),
                source: r.source,
                slug: r.slug,
            })
            .collect(),
        status: status.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use skills_core::directory::{OfficialOwner, OfficialRepo};

    fn hit(source: &str, installs: u64) -> SearchHit {
        SearchHit {
            name: "pdf".into(),
            slug: format!("{source}/pdf"),
            source: source.into(),
            installs,
        }
    }

    fn sources(list: &CardList) -> Vec<(&str, bool)> {
        list.rows
            .iter()
            .map(|r| (r.source.as_str(), r.official))
            .collect()
    }

    #[test]
    fn official_results_come_before_inflated_ones() {
        let mut st = State::default();
        let hits = || vec![hit("someone/pdf-kit", 8_000_000), hit("acme/skills", 12)];

        // Without the official list, skills.sh's order stays.
        let plain = results(&st, "pdf", hits());
        assert_eq!(
            sources(&plain),
            [("someone/pdf-kit", false), ("acme/skills", false)]
        );

        st.explore.official = Some(Official {
            owners: vec![OfficialOwner {
                owner: "acme".into(),
                total_installs: 12,
                repos: vec![OfficialRepo {
                    repo: "Acme/skills".into(),
                    total_installs: 12,
                    skills: vec![],
                }],
            }],
        });
        let ranked = results(&st, "pdf", hits());
        assert_eq!(
            sources(&ranked),
            [("acme/skills", true), ("someone/pdf-kit", false)]
        );
    }
}
