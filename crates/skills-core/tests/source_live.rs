//! Live checks against GitHub. They hit the network, so they're ignored by
//! default. Run them before a release:
//!
//!     cargo test -p skills-core --test source_live -- --ignored

use std::path::Path;

use skills_core::source::{parse, GitHubClient, Source};

#[tokio::test]
#[ignore = "network"]
async fn live_repo_lists_and_downloads_a_skill() {
    let Ok(Source::GitHub(repo)) = parse("vercel-labs/agent-skills", Path::new("/")) else {
        panic!("not a repo");
    };
    let client = GitHubClient::new().expect("client");
    let tree = client.tree(&repo).await.expect("tree");
    let (found, _) = client.skills(&repo, &tree).await.expect("skills");
    assert!(found.len() > 1, "several skills");
    let files = client
        .download(&repo, &tree, &found[0])
        .await
        .expect("files");
    assert!(files.contains_key("SKILL.md"));
    let origin = tree.origin(&repo, &found[0].path);
    assert_eq!(origin.folder_hash.len(), 40, "a git tree SHA");
}

#[tokio::test]
#[ignore = "network"]
async fn live_missing_repo_is_a_clear_message() {
    let Ok(Source::GitHub(repo)) = parse("homielab/skillsmate-no-such-repo", Path::new("/")) else {
        panic!("not a repo");
    };
    let client = GitHubClient::new().expect("client");
    let err = client.tree(&repo).await.expect_err("missing");
    assert!(matches!(err, skills_core::Error::Refused(_)), "{err}");
}
