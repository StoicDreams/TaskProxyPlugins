//! What changes slowly, kept in storage with the time it was read: who you are, a repository's settings, labels,
//! milestones, the people issues can be assigned to, and its workflows. All of it is kept per token, since what
//! GitHub shows of a repository depends on who asks: a project whose token is changed for another account's reads it
//! again rather than show what the first could see.
use crate::client::GitHub;
use crate::repo::Slug;
use crate::util::{list, text};
use taskproxy_plugin_sdk::{Error, Result, Value, json};

const HOUR_MS: u64 = 60 * 60 * 1000;
const DAY_MS: u64 = 24 * HOUR_MS;

/// A value from storage when it was kept less than `max_age` ago, else read again and kept.
fn kept(
    github: &GitHub,
    key: &str,
    max_age: u64,
    read: impl FnOnce() -> Result<Value>,
) -> Result<Value> {
    let now = github.host.now_ms()?;
    if let Some(record) = github.host.store_get(key)?
        && let Some(at) = record.get("at").and_then(Value::as_u64)
        && now.saturating_sub(at) < max_age
        && let Some(value) = record.get("value")
    {
        return Ok(value.clone());
    }
    let value = read()?;
    github
        .host
        .store_set(key, Some(json!({ "at": now, "value": value })))?;
    Ok(value)
}

/// Where something about a repository is kept for the account whose token's fingerprint this is.
fn repo_key(account: &str, what: &str, slug: &Slug) -> String {
    format!("cache:{}:{}@{}", what, slug.text(), account)
}

/// The login of the token's user, kept per token.
pub fn me(github: &GitHub) -> Result<String> {
    let value = kept(
        github,
        &format!("me:{}", github.account_key()),
        DAY_MS,
        || {
            let user = github.get("user")?;
            Ok(json!(text(&user, "/login")))
        },
    )?;
    value
        .as_str()
        .filter(|login| !login.is_empty())
        .map(String::from)
        .ok_or_else(|| Error::new("GitHub did not say who the token belongs to."))
}

/// What the pages need of a repository's settings: its default branch and the merge methods it allows.
#[derive(Clone, Debug, PartialEq)]
pub struct RepoInfo {
    pub default_branch: String,
    /// `merge`, `squash`, and `rebase`, in GitHub's order, those the repository allows.
    pub merge_methods: Vec<String>,
    /// The repository it was forked from, where its pull requests usually go.
    pub parent: Option<Slug>,
}

/// The parent a repository was found to be forked from, as kept by [`repo_info`], however long ago, since a fork's
/// parent doesn't change. Lets a fork's parent be one of the project's repositories once it is known.
pub fn stored_parent(
    host: &dyn taskproxy_plugin_sdk::Host,
    account: &str,
    slug: &Slug,
) -> Option<Slug> {
    let record = host.store_get(&repo_key(account, "repo", slug)).ok()??;
    Slug::parse(record.pointer("/value/parent")?.as_str()?)
}

pub fn repo_info(github: &GitHub, slug: &Slug) -> Result<RepoInfo> {
    let value = kept(
        github,
        &repo_key(&github.account_key(), "repo", slug),
        DAY_MS,
        || {
            let repo = github.get(&slug.api(""))?;
            let mut methods = Vec::new();
            for (field, method) in [
                ("allow_merge_commit", "merge"),
                ("allow_squash_merge", "squash"),
                ("allow_rebase_merge", "rebase"),
            ] {
                // A token that can't see the settings gets none of them, so every method is offered.
                if repo.get(field).and_then(Value::as_bool).unwrap_or(true) {
                    methods.push(method);
                }
            }
            let parent = if repo.get("fork") == Some(&json!(true)) {
                text(&repo, "/parent/full_name")
            } else {
                String::new()
            };
            Ok(
                json!({ "defaultBranch": text(&repo, "/default_branch"), "mergeMethods": methods, "parent": parent }),
            )
        },
    )?;
    Ok(RepoInfo {
        default_branch: Some(text(&value, "/defaultBranch"))
            .filter(|branch| !branch.is_empty())
            .unwrap_or_else(|| "main".into()),
        merge_methods: list(&value, "/mergeMethods")
            .iter()
            .filter_map(Value::as_str)
            .map(String::from)
            .collect(),
        parent: Slug::parse(&text(&value, "/parent")),
    })
}

/// Every page of a list, up to `most` items, 100 at a time.
fn all_pages(github: &GitHub, path: &str, most: usize) -> Result<Vec<Value>> {
    let mut items = Vec::new();
    let joiner = if path.contains('?') { '&' } else { '?' };
    for page in 1.. {
        let found = github.get(&format!("{}{}per_page=100&page={}", path, joiner, page))?;
        let found = found.as_array().cloned().unwrap_or_default();
        let full = found.len() == 100;
        items.extend(found);
        if !full || items.len() >= most {
            break;
        }
    }
    items.truncate(most);
    Ok(items)
}

/// Label names with their colors, kept for an hour.
pub fn labels(github: &GitHub, slug: &Slug) -> Result<Vec<(String, String)>> {
    let value = kept(
        github,
        &repo_key(&github.account_key(), "labels", slug),
        HOUR_MS,
        || {
            let found = all_pages(github, &slug.api("labels"), 500)?;
            Ok(Value::Array(
            found
                .iter()
                .map(|label| json!({ "name": text(label, "/name"), "color": text(label, "/color") }))
                .collect(),
        ))
        },
    )?;
    Ok(list(&value, "")
        .iter()
        .map(|label| (text(label, "/name"), text(label, "/color")))
        .filter(|(name, _)| !name.is_empty())
        .collect())
}

/// Open milestones, as number and title, kept for an hour.
pub fn milestones(github: &GitHub, slug: &Slug) -> Result<Vec<(u64, String)>> {
    let value = kept(
        github,
        &repo_key(&github.account_key(), "milestones", slug),
        HOUR_MS,
        || {
            let found = all_pages(github, &slug.api("milestones?state=open&sort=due_on"), 300)?;
            Ok(Value::Array(
            found
                .iter()
                .map(|milestone| json!({ "number": milestone.get("number"), "title": text(milestone, "/title") }))
                .collect(),
        ))
        },
    )?;
    Ok(list(&value, "")
        .iter()
        .filter_map(|milestone| {
            Some((
                milestone.get("number")?.as_u64()?,
                text(milestone, "/title"),
            ))
        })
        .collect())
}

/// The people issues can be assigned to, and so mentioned, kept for an hour.
pub fn people(github: &GitHub, slug: &Slug) -> Result<Vec<String>> {
    let value = kept(
        github,
        &repo_key(&github.account_key(), "people", slug),
        HOUR_MS,
        || {
            let found = all_pages(github, &slug.api("assignees"), 500)?;
            Ok(Value::Array(
                found
                    .iter()
                    .map(|user| json!(text(user, "/login")))
                    .collect(),
            ))
        },
    )?;
    let mut people: Vec<String> = list(&value, "")
        .iter()
        .filter_map(Value::as_str)
        .filter(|login| !login.is_empty())
        .map(String::from)
        .collect();
    people.sort_by_key(|login| login.to_lowercase());
    Ok(people)
}

/// The repository's workflows, as id, name, and file path, kept for an hour.
pub fn workflows(github: &GitHub, slug: &Slug) -> Result<Vec<(u64, String, String)>> {
    let value = kept(
        github,
        &repo_key(&github.account_key(), "workflows", slug),
        HOUR_MS,
        || {
            let found = github.get(&slug.api("actions/workflows?per_page=100"))?;
            Ok(Value::Array(
            list(&found, "/workflows")
                .iter()
                .filter(|workflow| text(workflow, "/state") != "disabled_manually")
                .map(|workflow| json!({ "id": workflow.get("id"), "name": text(workflow, "/name"), "path": text(workflow, "/path") }))
                .collect(),
        ))
        },
    )?;
    Ok(list(&value, "")
        .iter()
        .filter_map(|workflow| {
            Some((
                workflow.get("id")?.as_u64()?,
                text(workflow, "/name"),
                text(workflow, "/path"),
            ))
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::FakeHost;

    #[test]
    fn slow_changing_lists_are_kept_for_an_hour() {
        let host = FakeHost::connected();
        host.answer(
            "GET",
            "/repos/acme/app/labels",
            200,
            json!([{ "name": "bug", "color": "d73a4a" }, { "name": "docs", "color": "0075ca" }]),
        );
        let github = GitHub::connect(&host).unwrap().unwrap();
        let slug = Slug::parse("acme/app").unwrap();
        assert_eq!(
            labels(&github, &slug).unwrap()[0],
            ("bug".to_string(), "d73a4a".to_string())
        );
        assert_eq!(labels(&github, &slug).unwrap().len(), 2);
        assert_eq!(
            host.sent.borrow().len(),
            1,
            "the second read comes from storage"
        );
        host.now.set(host.now.get() + HOUR_MS + 1);
        labels(&github, &slug).unwrap();
        assert_eq!(
            host.sent.borrow().len(),
            2,
            "an hour later it is read again"
        );
        assert!(
            host.sent.borrow()[0]
                .url
                .ends_with("/labels?per_page=100&page=1")
        );
    }

    #[test]
    fn lists_are_read_a_page_at_a_time() {
        let host = FakeHost::connected();
        let first: Vec<Value> = (0..100)
            .map(|n| json!({ "login": format!("user{}", n) }))
            .collect();
        host.answer(
            "GET",
            "/repos/acme/app/assignees?per_page=100&page=1",
            200,
            Value::Array(first),
        );
        host.answer(
            "GET",
            "/repos/acme/app/assignees?per_page=100&page=2",
            200,
            json!([{ "login": "Zed" }]),
        );
        let github = GitHub::connect(&host).unwrap().unwrap();
        let people = people(&github, &Slug::parse("acme/app").unwrap()).unwrap();
        assert_eq!(people.len(), 101);
        assert_eq!(people.last().unwrap(), "Zed");
    }

    #[test]
    fn repo_settings_name_the_merge_methods_allowed() {
        let host = FakeHost::connected();
        host.answer(
            "GET",
            "/repos/acme/app",
            200,
            json!({ "default_branch": "trunk",
            "allow_merge_commit": false, "allow_squash_merge": true, "allow_rebase_merge": true }),
        );
        let github = GitHub::connect(&host).unwrap().unwrap();
        let info = repo_info(&github, &Slug::parse("acme/app").unwrap()).unwrap();
        assert_eq!(info.default_branch, "trunk");
        assert_eq!(info.merge_methods, vec!["squash", "rebase"]);
    }

    /// What one account's token could see of a repository isn't shown to the next token set in the project.
    #[test]
    fn what_is_kept_of_a_repository_is_kept_per_token() {
        let mut host = FakeHost::connected();
        host.answer(
            "GET",
            "/repos/acme/app/labels",
            200,
            json!([{ "name": "secret-project", "color": "d73a4a" }]),
        );
        host.answer(
            "GET",
            "/repos/acme/app",
            200,
            json!({ "default_branch": "trunk", "fork": true, "parent": { "full_name": "acme/core" } }),
        );
        let slug = Slug::parse("acme/app").unwrap();
        {
            let github = GitHub::connect(&host).unwrap().unwrap();
            assert_eq!(labels(&github, &slug).unwrap().len(), 1);
            assert_eq!(repo_info(&github, &slug).unwrap().default_branch, "trunk");
            let account = crate::client::account_key(&host).unwrap();
            assert_eq!(account, github.account_key());
            assert_eq!(
                stored_parent(&host, &account, &slug),
                Slug::parse("acme/core")
            );
        }
        // Another account's token, which GitHub shows none of this.
        host.vars.insert(
            crate::client::TOKEN.to_string(),
            "another-token".to_string(),
        );
        host.answer(
            "GET",
            "/repos/acme/app/labels",
            404,
            json!({ "message": "Not Found" }),
        );
        let github = GitHub::connect(&host).unwrap().unwrap();
        assert!(labels(&github, &slug).is_err(), "asked again, and refused");
        let account = crate::client::account_key(&host).unwrap();
        assert_eq!(stored_parent(&host, &account, &slug), None);
        // Neither token is in a key.
        let keys: Vec<String> = host.store.borrow().keys().cloned().collect();
        assert!(keys.iter().all(|key| !key.contains("token")), "{:?}", keys);
    }

    #[test]
    fn who_you_are_is_kept_per_token() {
        let host = FakeHost::connected();
        host.answer("GET", "/user", 200, json!({ "login": "octo-dev" }));
        let github = GitHub::connect(&host).unwrap().unwrap();
        assert_eq!(me(&github).unwrap(), "octo-dev");
        let keys: Vec<String> = host.store.borrow().keys().cloned().collect();
        assert!(
            keys.iter().all(|key| !key.contains("test-token")),
            "{:?}",
            keys
        );
    }
}
