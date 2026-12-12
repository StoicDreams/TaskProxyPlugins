//! GitHub's notifications for the project's repositories, in Task Proxy's Alerts panel: reviews asked of you,
//! mentions, assignments, and failed workflow runs. Closing one marks its thread read on GitHub.
use crate::client::{GitHub, NO_ACCESS, TOKEN_REFUSED};
use crate::repo::{self, Slug};
use crate::util::{list, number, text, when};
use taskproxy_plugin_sdk::{Error, Map, Notification, NotificationLink, Result, Value, json};

const PREFIX: &str = "thread:";

/// What a notification's reason says, its theme, and whether it is listed.
fn reason(reason: &str, title: &str) -> Option<(&'static str, &'static str)> {
    Some(match reason {
        "review_requested" => ("Review requested", "info"),
        "mention" | "team_mention" => ("You were mentioned", "info"),
        "assign" => ("Assigned to you", "info"),
        "ci_activity" if title.to_lowercase().contains("fail") => ("Workflow run failed", "danger"),
        "ci_activity" => ("Workflow run", "info"),
        _ => return None,
    })
}

/// The page and number a subject's API address leads to, such as `pull` and 9 for `.../pulls/9`.
fn subject_page(url: &str) -> Option<(&'static str, u64)> {
    let mut parts = url.rsplit('/');
    let n = number(parts.next()?)?;
    match parts.next()? {
        "pulls" => Some(("pull", n)),
        "issues" => Some(("issue", n)),
        _ => None,
    }
}

pub fn list_of(github: &GitHub, slugs: &[Slug]) -> Result<Vec<Notification>> {
    let found = match github.get("notifications?per_page=50") {
        Ok(found) => found,
        // Fine-grained tokens can't read notifications, and a token that stops working shows on the pages.
        Err(error) if error.0.starts_with(NO_ACCESS) || error.0.starts_with(TOKEN_REFUSED) => {
            return Ok(Vec::new());
        }
        Err(error) => return Err(error),
    };
    let now = github.host.now_ms()?;
    let mut notifications = Vec::new();
    for thread in list(&found, "") {
        let repo_name = text(thread, "/repository/full_name");
        // GitHub names a repository as its owner wrote it, and a remote may spell it in another case.
        let Some(slug) = slugs
            .iter()
            .find(|slug| slug.text().eq_ignore_ascii_case(&repo_name))
        else {
            continue;
        };
        let title = text(thread, "/subject/title");
        let Some((said, theme)) = reason(&text(thread, "/reason"), &title) else {
            continue;
        };
        let id = text(thread, "/id");
        if number(&id).is_none() {
            continue;
        }
        let mut links = Vec::new();
        let mut body = slug.text();
        match subject_page(&text(thread, "/subject/url")) {
            Some((page, n)) => {
                let link = format!("#{}", n);
                body = format!("{} {}", slug.text(), link);
                links.push(NotificationLink {
                    text: link,
                    page: page.into(),
                    params: [("repo", slug.text()), ("number", n.to_string())]
                        .into_iter()
                        .map(|(k, v)| (k.to_string(), json!(v)))
                        .collect::<Map<String, Value>>(),
                });
            }
            None if text(thread, "/subject/type") == "CheckSuite" => {
                body = format!("{}: see Actions", slug.text());
                links.push(NotificationLink {
                    text: "Actions".into(),
                    page: "actions".into(),
                    params: [("repo".to_string(), json!(slug.text()))]
                        .into_iter()
                        .collect(),
                });
            }
            None => {}
        }
        notifications.push(Notification {
            id: format!("{}{}", PREFIX, id),
            title: format!("{}: {}", said, title),
            text: body,
            theme: theme.into(),
            time: when(&text(thread, "/updated_at"), now),
            links,
        });
    }
    Ok(notifications)
}

pub fn list_for_project(github: &GitHub) -> Result<Vec<Notification>> {
    let slugs: Vec<Slug> = match repo::found(github.host) {
        Ok(found) => found.into_iter().map(|found| found.slug).collect(),
        Err(_) => return Ok(Vec::new()),
    };
    if slugs.is_empty() {
        return Ok(Vec::new());
    }
    list_of(github, &slugs)
}

pub fn mark_read(github: &GitHub, id: &str) -> Result<()> {
    let Some(thread) = id.strip_prefix(PREFIX).and_then(number) else {
        return Err(Error::new("That is not a GitHub notification."));
    };
    github.patch(&format!("notifications/threads/{}", thread), &json!({}))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::GitHubPlugin;
    use crate::tests::FakeHost;
    use taskproxy_plugin_sdk::{
        NotificationReadRequest, NotificationsRequest, Plugin, Value, json,
    };

    fn thread(id: &str, repo: &str, reason: &str, kind: &str, title: &str, url: &str) -> Value {
        json!({ "id": id, "reason": reason, "updated_at": "2026-11-11T16:30:00Z", "repository": { "full_name": repo },
            "subject": { "title": title, "type": kind, "url": url } })
    }

    #[test]
    fn notifications_for_the_projects_repositories_link_to_their_pages() {
        let host = FakeHost::connected();
        host.answer(
            "GET",
            "/notifications",
            200,
            json!([
                thread(
                    "101",
                    "acme/app",
                    "review_requested",
                    "PullRequest",
                    "Fix the login timeout",
                    "https://api.github.com/repos/acme/app/pulls/9"
                ),
                thread(
                    "102",
                    "acme/app",
                    "mention",
                    "Issue",
                    "Login times out",
                    "https://api.github.com/repos/acme/app/issues/12"
                ),
                thread(
                    "103",
                    "acme/app",
                    "ci_activity",
                    "CheckSuite",
                    "CI workflow run failed for 12-fix-login branch",
                    ""
                ),
                thread(
                    "104",
                    "other/repo",
                    "mention",
                    "Issue",
                    "Elsewhere",
                    "https://api.github.com/repos/other/repo/issues/1"
                ),
                thread(
                    "105",
                    "acme/app",
                    "subscribed",
                    "Issue",
                    "Just watching",
                    "https://api.github.com/repos/acme/app/issues/2"
                ),
            ]),
        );
        let listed = GitHubPlugin
            .notifications(&host, NotificationsRequest {})
            .unwrap();
        let ids: Vec<&str> = listed.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(ids, vec!["thread:101", "thread:102", "thread:103"]);
        assert_eq!(listed[0].title, "Review requested: Fix the login timeout");
        assert_eq!(listed[0].text, "acme/app #9");
        assert_eq!(listed[0].time, "12 minutes ago");
        assert_eq!(listed[0].links[0].page, "pull");
        assert_eq!(listed[0].links[0].params["number"], "9");
        assert_eq!(listed[1].links[0].page, "issue");
        assert_eq!(listed[2].theme, "danger");
        assert_eq!(listed[2].links[0].page, "actions");
        // The same ids each time, so they don't pop up again.
        assert_eq!(
            GitHubPlugin
                .notifications(&host, NotificationsRequest {})
                .unwrap(),
            listed
        );
    }

    /// GitHub names the repository as its owner wrote it, whatever case the project's remote spells it in.
    #[test]
    fn a_repository_is_matched_whatever_case_its_remote_is_in() {
        let host = FakeHost::connected();
        host.answer(
            "GET",
            "/notifications",
            200,
            json!([thread(
                "101",
                "Acme/App",
                "mention",
                "Issue",
                "Login times out",
                "https://api.github.com/repos/Acme/App/issues/12"
            )]),
        );
        let listed = GitHubPlugin
            .notifications(&host, NotificationsRequest {})
            .unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].links[0].params["repo"], "acme/app");
    }

    #[test]
    fn a_token_that_cant_read_notifications_lists_none() {
        let host = FakeHost::connected();
        host.answer(
            "GET",
            "/notifications",
            403,
            json!({ "message": "Resource not accessible by personal access token" }),
        );
        assert!(
            GitHubPlugin
                .notifications(&host, NotificationsRequest {})
                .unwrap()
                .is_empty()
        );
        *host.remotes.borrow_mut() = None;
        assert!(
            GitHubPlugin
                .notifications(&host, NotificationsRequest {})
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn closing_one_marks_its_thread_read() {
        let host = FakeHost::connected();
        host.answer("PATCH", "/notifications/threads/101", 205, Value::Null);
        GitHubPlugin
            .notification_read(
                &host,
                NotificationReadRequest {
                    id: "thread:101".into(),
                },
            )
            .unwrap();
        assert_eq!(host.sent_paths(), vec!["PATCH /notifications/threads/101"]);
        assert!(
            GitHubPlugin
                .notification_read(
                    &host,
                    NotificationReadRequest {
                        id: "thread:1/../x".into()
                    }
                )
                .is_err()
        );
    }
}
