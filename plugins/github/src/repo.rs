//! Which GitHub repository a page is about: the project's repos whose remotes are on github.com, from Task Proxy's
//! `gitRemotes`, the selected repo's `origin` first. A project with several has a picker on each page, and the
//! choice is remembered for that set of repositories.
use crate::util::{encode, param, params};
use taskproxy_plugin_sdk::ui::{Action, Choice, Node};
use taskproxy_plugin_sdk::{ActionRequest, ActionResult, Error, Host, Map, Result, Value, json};

/// A repository on GitHub, as `owner/name`. Both parts are checked, so they are safe in a URL.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Slug {
    pub owner: String,
    pub name: String,
}

impl Slug {
    /// `owner/name`, checked as GitHub names them: an owner of letters, digits, and inner dashes, up to 39, and a
    /// name of letters, digits, `.`, `-`, and `_`, up to 100.
    pub fn parse(text: &str) -> Option<Slug> {
        let (owner, name) = text.trim().split_once('/')?;
        let owner_ok = (1..=39).contains(&owner.len())
            && owner
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && !owner.starts_with('-')
            && !owner.ends_with('-');
        let name_ok = (1..=100).contains(&name.len())
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || b == b'_')
            && name != "."
            && name != "..";
        (owner_ok && name_ok).then(|| Slug {
            owner: owner.to_string(),
            name: name.to_string(),
        })
    }

    pub fn text(&self) -> String {
        format!("{}/{}", self.owner, self.name)
    }

    /// The REST path under the repository, such as `repos/owner/name/issues`.
    pub fn api(&self, rest: &str) -> String {
        let base = format!("repos/{}/{}", encode(&self.owner), encode(&self.name));
        if rest.is_empty() {
            base
        } else {
            format!("{}/{}", base, rest.trim_start_matches('/'))
        }
    }
}

/// The repository a remote's URL names on github.com: `https://github.com/owner/name(.git)`,
/// `git@github.com:owner/name(.git)`, or `ssh://git@github.com/owner/name(.git)`.
pub fn parse_remote(url: &str) -> Option<Slug> {
    let url = url.trim();
    let rest = if let Some(rest) = url.strip_prefix("git@github.com:") {
        rest
    } else {
        let without_scheme = ["https://", "http://", "ssh://", "git://"]
            .iter()
            .find_map(|scheme| url.strip_prefix(scheme))?;
        // Task Proxy removes user names and passwords, but an ssh URL keeps `git@`.
        let without_user = without_scheme
            .split_once('@')
            .filter(|(user, _)| !user.contains('/'))
            .map(|(_, rest)| rest)
            .unwrap_or(without_scheme);
        let (host, path) = without_user.split_once('/')?;
        let host = host.split(':').next().unwrap_or(host).to_ascii_lowercase();
        if host != "github.com" && host != "www.github.com" {
            return None;
        }
        path
    };
    let path = rest.trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let mut parts = path.split('/');
    let (owner, name) = (parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    Slug::parse(&format!("{}/{}", owner, name))
}

/// One of the project's GitHub repositories.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub slug: Slug,
    /// The repo's folder in the project, `""` for the project's own.
    pub folder: String,
    pub remote: String,
    pub branch: Option<String>,
    /// It is the repo selected in the Git Controller.
    pub selected: bool,
    /// Not a remote itself: the repository the named one was forked from, once that is known.
    pub parent_of: Option<Slug>,
}

/// The project's GitHub repositories, the selected repo's first and `origin` before other remotes, each once.
pub fn found(host: &dyn Host) -> Result<Vec<Found>> {
    let mut list = Vec::new();
    let mut repos = host.git_remotes()?;
    repos.sort_by_key(|repo| !repo.selected);
    for repo in repos {
        let mut remotes = repo.remotes.clone();
        remotes.sort_by_key(|remote| remote.name != "origin");
        for remote in remotes {
            let Some(slug) = parse_remote(&remote.url) else {
                continue;
            };
            if list.iter().any(|known: &Found| known.slug == slug) {
                continue;
            }
            list.push(Found {
                slug,
                folder: repo.repo.clone(),
                remote: remote.name.clone(),
                branch: repo.branch.clone(),
                selected: repo.selected,
                parent_of: None,
            });
        }
    }
    // A fork's parent, where its pull requests go, once GitHub said which it is to the token set now.
    let account = crate::client::account_key(host).unwrap_or_default();
    for index in 0..list.len() {
        let fork = list[index].clone();
        if let Some(parent) = crate::cache::stored_parent(host, &account, &fork.slug)
            && !list.iter().any(|known| known.slug == parent)
        {
            list.push(Found {
                slug: parent,
                remote: format!("parent of {}", fork.slug.text()),
                selected: false,
                parent_of: Some(fork.slug.clone()),
                ..fork
            });
        }
    }
    Ok(list)
}

/// Where the choice is kept: by the set of repositories, so it is asked again when the project's remotes change.
fn choice_key(list: &[Found]) -> String {
    let mut slugs: Vec<String> = list
        .iter()
        .filter(|found| found.parent_of.is_none())
        .map(|found| found.slug.text())
        .collect();
    slugs.sort();
    format!("repo:{}", slugs.join(","))
}

/// The repository a page is about, with the project's others for the picker.
pub struct Context {
    pub repo: Found,
    pub all: Vec<Found>,
}

const NO_REMOTE: &str = "This project has no GitHub repository. Add a remote on github.com, such as origin, in the \
                         Git Controller, then come back.";

/// The repository named by the page's `repo` param, one of the project's, or the one chosen last for this set, or
/// the selected repo's `origin`.
pub fn context(host: &dyn Host, page_params: &Map<String, Value>) -> Result<Context> {
    let all = found(host)?;
    if all.is_empty() {
        return Err(Error::new(NO_REMOTE));
    }
    let asked = param(page_params, "repo");
    let chosen = if asked.is_empty() {
        host.store_get(&choice_key(&all))?
            .and_then(|value| value.as_str().map(String::from))
    } else {
        let slug = Slug::parse(&asked).ok_or_else(|| {
            Error(format!(
                "'{}' is not a GitHub repository name, such as owner/name.",
                asked
            ))
        })?;
        if !all.iter().any(|found| found.slug == slug) {
            return Err(Error(format!(
                "{} is not one of this project's GitHub repositories.",
                slug.text()
            )));
        }
        Some(slug.text())
    };
    let repo = chosen
        .and_then(|text| all.iter().find(|found| found.slug.text() == text))
        .unwrap_or(&all[0])
        .clone();
    Ok(Context { repo, all })
}

/// Whether an error is that the project has no GitHub repository.
pub fn is_no_remote(error: &Error) -> bool {
    error.0 == NO_REMOTE
}

/// The repository of the project's repo in `folder` (`""` for the project's own), its `origin` first, for a call
/// about that repo rather than a page.
pub fn context_of_folder(host: &dyn Host, folder: &str) -> Result<Context> {
    let all = found(host)?;
    let repo = all
        .iter()
        .find(|found| found.folder == folder && found.parent_of.is_none())
        .cloned()
        .ok_or_else(|| {
            Error::new(if folder.is_empty() {
                NO_REMOTE.to_string()
            } else {
                format!("The repo {} has no remote on github.com.", folder)
            })
        })?;
    Ok(Context { repo, all })
}

impl Context {
    pub fn slug(&self) -> &Slug {
        &self.repo.slug
    }

    /// The picker, for projects with more than one GitHub repository. It opens the page again for the chosen one.
    pub fn picker(&self, page: &str) -> Option<Node> {
        (self.all.len() > 1).then(|| Node::Select {
            text: self.repo.slug.text(),
            theme: String::new(),
            options: Action::new("repo.options", "Choose a repository"),
            action: Action::new("repo.choose", "Show this repository").param("page", page),
        })
    }
}

/// Answers the repository picker.
pub fn action(host: &dyn Host, request: &ActionRequest) -> Result<Option<ActionResult>> {
    match request.action.as_str() {
        "repo.options" => {
            let all = found(host)?;
            Ok(Some(ActionResult::options(
                all.iter()
                    .map(|found| {
                        let place = if found.folder.is_empty() {
                            found.remote.clone()
                        } else {
                            format!("{}, {}", found.folder, found.remote)
                        };
                        Choice::new(
                            found.slug.text(),
                            format!("{} ({})", found.slug.text(), place),
                        )
                    })
                    .collect(),
            )))
        }
        "repo.choose" => {
            let all = found(host)?;
            let value = crate::util::form(request, "value");
            let Some(slug) = Slug::parse(&value).filter(|slug| all.iter().any(|f| &f.slug == slug))
            else {
                return Ok(Some(ActionResult::default().with_message(
                    "Choose one of the project's repositories.",
                    "warning",
                )));
            };
            host.store_set(&choice_key(&all), Some(json!(slug.text())))?;
            let page = param(&request.params, "page");
            let page = if page.is_empty() {
                request.page.clone()
            } else {
                page
            };
            Ok(Some(ActionResult::navigate(
                page,
                params(&[("repo", &slug.text())]),
            )))
        }
        _ => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::FakeHost;
    use taskproxy_plugin_sdk::{GitRemote, GitRepo};

    #[test]
    fn remotes_on_github_name_their_repository() {
        for url in [
            "https://github.com/acme/app.git",
            "https://github.com/acme/app",
            "https://github.com/acme/app/",
            "git@github.com:acme/app.git",
            "git@github.com:acme/app",
            "ssh://git@github.com/acme/app.git",
            "ssh://git@github.com:22/acme/app.git",
            "https://GitHub.com/acme/app.git",
        ] {
            assert_eq!(
                parse_remote(url),
                Some(Slug {
                    owner: "acme".into(),
                    name: "app".into()
                }),
                "{}",
                url
            );
        }
        for url in [
            "https://gitlab.com/acme/app.git",
            "https://github.com.evil.com/acme/app",
            "git@gitlab.com:acme/app.git",
            "https://github.com/acme",
            "https://github.com/acme/app/tree/main",
            "https://github.com/-acme/app",
            "https://github.com/acme/..",
            "/home/me/app",
        ] {
            assert_eq!(parse_remote(url), None, "{}", url);
        }
    }

    #[test]
    fn slugs_are_checked_before_they_reach_a_url() {
        assert!(Slug::parse("acme/app.web_2").is_some());
        for bad in [
            "acme",
            "acme/app/x",
            "acme/a b",
            "ac me/app",
            "acme/..",
            "../app",
            "acme/app?x=1",
        ] {
            assert!(Slug::parse(bad).is_none(), "{}", bad);
        }
        let slug = Slug::parse("acme/app").unwrap();
        assert_eq!(
            slug.api("issues?state=open"),
            "repos/acme/app/issues?state=open"
        );
    }

    fn two_repos(host: &FakeHost) {
        *host.remotes.borrow_mut() = Some(vec![
            GitRepo {
                repo: "".into(),
                selected: false,
                branch: Some("main".into()),
                remotes: vec![GitRemote {
                    name: "origin".into(),
                    url: "https://github.com/acme/app.git".into(),
                }],
            },
            GitRepo {
                repo: "libs/ui".into(),
                selected: true,
                branch: Some("12-fix".into()),
                remotes: vec![
                    GitRemote {
                        name: "upstream".into(),
                        url: "https://github.com/acme/ui-kit.git".into(),
                    },
                    GitRemote {
                        name: "origin".into(),
                        url: "git@github.com:me/ui-kit.git".into(),
                    },
                    GitRemote {
                        name: "mirror".into(),
                        url: "https://gitlab.com/acme/ui-kit.git".into(),
                    },
                ],
            },
        ]);
    }

    #[test]
    fn the_selected_repos_origin_comes_first_and_a_choice_is_remembered() {
        let host = FakeHost::connected();
        two_repos(&host);
        let context = context(&host, &Map::new()).unwrap();
        assert_eq!(context.slug().text(), "me/ui-kit");
        assert_eq!(context.repo.folder, "libs/ui");
        assert_eq!(context.all.len(), 3);
        assert!(context.picker("issues").is_some());
        let chosen = action(
            &host,
            &ActionRequest {
                page: "issues".into(),
                action: "repo.choose".into(),
                params: params(&[("page", "issues")]),
                form: json!({ "value": "acme/app" }).as_object().cloned().unwrap(),
                ..Default::default()
            },
        )
        .unwrap()
        .unwrap();
        assert_eq!(chosen.navigate.unwrap().params["repo"], "acme/app");
        assert_eq!(context_slug(&host, &Map::new()), "acme/app");
        // A page's address may only name one of the project's repositories.
        assert_eq!(
            context_slug(&host, &params(&[("repo", "acme/ui-kit")])),
            "acme/ui-kit"
        );
        assert!(super::context(&host, &params(&[("repo", "other/repo")])).is_err());
        assert!(super::context(&host, &params(&[("repo", "bad name")])).is_err());
        let options = action(
            &host,
            &ActionRequest {
                action: "repo.options".into(),
                ..Default::default()
            },
        )
        .unwrap()
        .unwrap()
        .options
        .unwrap();
        assert_eq!(options[0].label, "me/ui-kit (libs/ui, origin)");
    }

    fn context_slug(host: &FakeHost, page_params: &Map<String, Value>) -> String {
        context(host, page_params).unwrap().slug().text()
    }

    #[test]
    fn a_project_without_github_says_what_to_do() {
        let host = FakeHost::connected();
        *host.remotes.borrow_mut() = Some(vec![]);
        let error = context(&host, &Map::new()).err().unwrap();
        assert!(is_no_remote(&error));
        // One repository needs no picker.
        let host = FakeHost::connected();
        assert!(
            context(&host, &Map::new())
                .unwrap()
                .picker("issues")
                .is_none()
        );
    }
}
