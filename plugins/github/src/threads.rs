//! A pull request's review threads: read through GraphQL, which says whether each is resolved, shown beside the
//! lines they are on in each file's diff, answered, resolved, and shown beside a file's diff in the Git Controller.
use crate::client::GitHub;
use crate::go_to;
use crate::issues::comment_field;
use crate::repo::{self, Slug};
use crate::util::{form_raw, list, number, param, text, when};
use taskproxy_plugin_sdk::ui::{self, Action, Node};
use taskproxy_plugin_sdk::{
    ActionRequest, ActionResult, Error, FileNotesRequest, Result, Value, json,
};

/// What is read of each thread: its first 50 comments, and where to read more.
const THREAD_NODE: &str = "id isResolved isOutdated path line originalLine diffSide \
    comments(first: 50) { pageInfo { hasNextPage endCursor } nodes { databaseId body createdAt author { login } } }";
const COMMENT_NODE: &str = "databaseId body createdAt author { login }";
/// Threads read of a pull request at most, 100 a page.
const MOST_THREAD_PAGES: usize = 20;
/// Comments read of a thread at most, 100 a page after its first 50.
const MOST_COMMENT_PAGES: usize = 10;

#[derive(Clone, Debug, PartialEq)]
pub struct Comment {
    pub id: u64,
    pub author: String,
    pub body: String,
    pub created: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Thread {
    /// GraphQL's id, to resolve it.
    pub id: String,
    pub resolved: bool,
    pub outdated: bool,
    pub path: String,
    /// Its line in the diff as it is now, or `None` when the code it was on changed.
    pub line: Option<u64>,
    pub original_line: Option<u64>,
    /// `RIGHT` for the new file's lines, `LEFT` for the old one's.
    pub side: String,
    pub comments: Vec<Comment>,
}

impl Thread {
    fn read(node: &Value) -> Thread {
        Thread {
            id: text(node, "/id"),
            resolved: node
                .get("isResolved")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            outdated: node
                .get("isOutdated")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            path: text(node, "/path"),
            line: node.get("line").and_then(Value::as_u64),
            original_line: node.get("originalLine").and_then(Value::as_u64),
            side: Some(text(node, "/diffSide"))
                .filter(|side| !side.is_empty())
                .unwrap_or_else(|| "RIGHT".into()),
            comments: list(node, "/comments/nodes")
                .iter()
                .map(|comment| Comment {
                    id: comment
                        .get("databaseId")
                        .and_then(Value::as_u64)
                        .unwrap_or(0),
                    author: Some(text(comment, "/author/login"))
                        .filter(|a| !a.is_empty())
                        .unwrap_or_else(|| "ghost".into()),
                    body: text(comment, "/body"),
                    created: text(comment, "/createdAt"),
                })
                .collect(),
        }
    }

    /// The comment replies go to: the first one.
    fn root(&self) -> u64 {
        self.comments.first().map(|comment| comment.id).unwrap_or(0)
    }
}

/// A pull request's review threads, every page of them, each with every page of its comments.
pub fn for_pull(github: &GitHub, slug: &Slug, n: u64) -> Result<Vec<Thread>> {
    let query = format!(
        "query PullRequestThreads($owner: String!, $name: String!, $number: Int!, $after: String) {{ repository(owner: $owner, name: $name) \
         {{ pullRequest(number: $number) {{ reviewThreads(first: 100, after: $after) {{ pageInfo {{ hasNextPage endCursor }} nodes {{ {} }} }} }} }} }}",
        THREAD_NODE
    );
    let mut nodes = Vec::new();
    let mut after = Value::Null;
    for _ in 0..MOST_THREAD_PAGES {
        let data = github.graphql(
            &query,
            json!({ "owner": slug.owner, "name": slug.name, "number": n, "after": after }),
        )?;
        let page = data
            .pointer("/repository/pullRequest/reviewThreads")
            .cloned()
            .unwrap_or(Value::Null);
        nodes.extend(list(&page, "/nodes").iter().cloned());
        match next_cursor(&page) {
            Some(cursor) => after = json!(cursor),
            None => break,
        }
    }
    for node in nodes.iter_mut() {
        more_comments(github, node)?;
    }
    Ok(nodes.iter().map(Thread::read).collect())
}

/// The cursor of the next page of a GraphQL connection, when there is one.
fn next_cursor(connection: &Value) -> Option<String> {
    (connection.pointer("/pageInfo/hasNextPage") == Some(&json!(true)))
        .then(|| text(connection, "/pageInfo/endCursor"))
        .filter(|cursor| !cursor.is_empty())
}

/// Reads the rest of a thread's comments, after the first page, into it.
fn more_comments(github: &GitHub, thread: &mut Value) -> Result<()> {
    let query = format!(
        "query ThreadComments($id: ID!, $after: String) {{ node(id: $id) {{ ... on PullRequestReviewThread \
         {{ comments(first: 100, after: $after) {{ pageInfo {{ hasNextPage endCursor }} nodes {{ {} }} }} }} }} }}",
        COMMENT_NODE
    );
    let id = text(thread, "/id");
    let mut after = next_cursor(thread.get("comments").unwrap_or(&Value::Null));
    for _ in 0..MOST_COMMENT_PAGES {
        let Some(cursor) = after.take() else {
            break;
        };
        let data = github.graphql(&query, json!({ "id": id, "after": cursor }))?;
        let page = data
            .pointer("/node/comments")
            .cloned()
            .unwrap_or(Value::Null);
        if let Some(Value::Array(comments)) = thread.pointer_mut("/comments/nodes") {
            comments.extend(list(&page, "/nodes").iter().cloned());
        }
        after = next_cursor(&page);
    }
    Ok(())
}

/// A piece of a file's diff: lines of it, or the threads after the line above them.
#[derive(Clone, Debug, PartialEq)]
pub enum Part {
    Code(String),
    Threads(Vec<usize>),
}

/// Splits a file's patch after each line a thread is on, so the threads show beside their lines. Returns the parts
/// and the threads whose lines are not in the patch, such as outdated ones.
pub fn interleave(patch: &str, threads: &[&Thread]) -> (Vec<Part>, Vec<usize>) {
    let mut parts = Vec::new();
    let mut placed = vec![false; threads.len()];
    let mut code = String::new();
    let (mut old, mut new) = (0u64, 0u64);
    for line in patch.lines() {
        code.push_str(line);
        code.push('\n');
        let (on_left, on_right) = if let Some(header) = line.strip_prefix("@@") {
            // @@ -12,7 +12,9 @@: the next lines start at 12 in both.
            let mut numbers = header.split_whitespace();
            let start = |part: Option<&str>, sign: char| {
                part.and_then(|p| p.strip_prefix(sign))
                    .and_then(|p| p.split(',').next())
                    .and_then(|p| p.parse::<u64>().ok())
                    .unwrap_or(1)
            };
            old = start(numbers.next(), '-').saturating_sub(1);
            new = start(numbers.next(), '+').saturating_sub(1);
            (None, None)
        } else if line.starts_with('+') {
            new += 1;
            (None, Some(new))
        } else if line.starts_with('-') {
            old += 1;
            (Some(old), None)
        } else if line.starts_with('\\') {
            (None, None)
        } else {
            old += 1;
            new += 1;
            (Some(old), Some(new))
        };
        let here: Vec<usize> = threads
            .iter()
            .enumerate()
            .filter(|(index, thread)| {
                !placed[*index]
                    && thread.line.is_some()
                    && match thread.side.as_str() {
                        "LEFT" => thread.line == on_left,
                        _ => thread.line == on_right,
                    }
            })
            .map(|(index, _)| index)
            .collect();
        if !here.is_empty() {
            for index in &here {
                placed[*index] = true;
            }
            parts.push(Part::Code(std::mem::take(&mut code)));
            parts.push(Part::Threads(here));
        }
    }
    if !code.is_empty() {
        parts.push(Part::Code(code));
    }
    let unplaced = (0..threads.len()).filter(|index| !placed[*index]).collect();
    (parts, unplaced)
}

fn line_text(thread: &Thread) -> String {
    match (thread.line, thread.original_line) {
        (Some(line), _) if thread.side == "LEFT" => format!("Removed line {}", line),
        (Some(line), _) => format!("Line {}", line),
        (None, Some(line)) => format!("Was line {}", line),
        _ => "On the file".into(),
    }
}

/// One review thread: its comments, a reply box, and Resolve or Unresolve.
pub fn thread_node(thread: &Thread, slug: &Slug, n: u64, now: u64) -> Node {
    let mut subtitle = vec![format!(
        "{} {}",
        thread.comments.len(),
        if thread.comments.len() == 1 {
            "comment"
        } else {
            "comments"
        }
    )];
    if thread.outdated {
        subtitle.push("outdated".into());
    }
    if thread.resolved {
        subtitle.push("resolved".into());
    }
    let mut children = Vec::new();
    for comment in &thread.comments {
        children.push(ui::row(vec![
            ui::strong(comment.author.clone()),
            ui::muted(when(&comment.created, now)),
        ]));
        children.push(ui::markdown(comment.body.clone()));
    }
    let (resolve_id, resolve_label) = if thread.resolved {
        ("thread.unresolve", "Unresolve")
    } else {
        ("thread.resolve", "Resolve")
    };
    let mut buttons = Vec::new();
    if !thread.id.is_empty() {
        buttons.push(ui::button(
            Action::new(resolve_id, resolve_label)
                .icon(if thread.resolved { "undo" } else { "check" })
                .param("repo", slug.text())
                .param("thread", thread.id.clone()),
            "secondary",
        ));
    }
    if thread.root() > 0 {
        children.push(Node::Form {
            fields: vec![comment_field(slug, "Reply", "")],
            submit: Action::new("thread.reply", "Reply")
                .icon("reply")
                .param("repo", slug.text())
                .param("number", n.to_string())
                .param("comment", thread.root().to_string()),
            cancel: None,
            buttons,
            children: Vec::new(),
            inline: false,
            changed: None,
        });
    } else if !buttons.is_empty() {
        children.push(ui::toolbar(buttons));
    }
    Node::Section {
        key: format!("thread:{}", thread.id),
        title: format!(
            "{} · {}",
            line_text(thread),
            thread
                .comments
                .first()
                .map(|c| c.author.as_str())
                .unwrap_or("")
        ),
        subtitle: Some(subtitle.join(", ")),
        open: !thread.resolved,
        children,
    }
}

/// A file's diff with its threads beside their lines, and those no longer on a line after it.
pub fn file_diff(
    patch: Option<&str>,
    threads: &[&Thread],
    slug: &Slug,
    n: u64,
    now: u64,
    too_large: &str,
) -> Vec<Node> {
    let mut children = Vec::new();
    let unplaced: Vec<usize> = match patch {
        Some(patch) if !patch.is_empty() => {
            let (parts, unplaced) = interleave(patch, threads);
            for part in parts {
                match part {
                    Part::Code(code) => {
                        children.push(ui::markdown(crate::util::fence(&code, "diff")))
                    }
                    Part::Threads(indexes) => children.extend(
                        indexes
                            .iter()
                            .map(|index| thread_node(threads[*index], slug, n, now)),
                    ),
                }
            }
            unplaced
        }
        _ => {
            children.push(ui::muted(too_large.to_string()));
            (0..threads.len()).collect()
        }
    };
    for index in unplaced {
        children.push(thread_node(threads[index], slug, n, now));
    }
    children
}

/// The review threads on a file in the Git Controller, from the branch's open pull request.
pub fn file_notes(github: &GitHub, request: &FileNotesRequest) -> Result<Option<Node>> {
    let Some(branch) = request
        .branch
        .as_deref()
        .filter(|branch| !branch.is_empty())
    else {
        return Ok(None);
    };
    let found = match repo::found(github.host) {
        Ok(found) => found,
        Err(_) => return Ok(None),
    };
    let Some(repo) = found
        .iter()
        .find(|found| found.folder == request.repo && found.parent_of.is_none())
    else {
        return Ok(None);
    };
    let Some((target, pull)) = crate::pulls::branch_pull(
        github,
        &repo.slug,
        branch,
        "BranchThreads",
        "states: [OPEN], ",
        "number title",
    )?
    else {
        return Ok(None);
    };
    let slug = &target;
    let n = pull.get("number").and_then(Value::as_u64).unwrap_or(0);
    let threads: Vec<Thread> = if n == 0 {
        Vec::new()
    } else {
        for_pull(github, slug, n)?
            .into_iter()
            .filter(|thread| thread.path == request.path)
            .collect()
    };
    if threads.is_empty() || n == 0 {
        return Ok(None);
    }
    let now = github.host.now_ms()?;
    let open = threads.iter().filter(|thread| !thread.resolved).count();
    let mut children = vec![ui::row(vec![
        ui::link(
            format!("#{} {}", n, text(&pull, "/title")),
            go_to(
                format!("Open #{}", n),
                "pull",
                &[("repo", &slug.text()), ("number", &n.to_string())],
            ),
        ),
        ui::muted(format!(
            "{} review {} on this file, {} open",
            threads.len(),
            if threads.len() == 1 {
                "thread"
            } else {
                "threads"
            },
            open
        )),
    ])];
    let mut sorted: Vec<&Thread> = threads.iter().collect();
    sorted.sort_by_key(|thread| {
        (
            thread.resolved,
            thread.line.or(thread.original_line).unwrap_or(0),
        )
    });
    children.extend(
        sorted
            .iter()
            .map(|thread| thread_node(thread, slug, n, now)),
    );
    Ok(Some(ui::stack(children)))
}

/// A thread's GraphQL id: letters, digits, `_`, `-`, and `=`.
fn thread_id(text: &str) -> Result<String> {
    let ok = (1..=200).contains(&text.len())
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'=');
    if ok {
        Ok(text.to_string())
    } else {
        Err(Error::new("That is not a review thread."))
    }
}

/// Answers replies and resolving, from a pull request's page or a file's notes.
pub fn action(github: &GitHub, request: &ActionRequest) -> Result<Option<ActionResult>> {
    let p = &request.params;
    let result = match request.action.as_str() {
        "thread.reply" => {
            let slug = repo::context(github.host, p)?.slug().clone();
            let n = number(&param(p, "number"))
                .ok_or_else(|| Error::new("That is not a pull request."))?;
            let comment = number(&param(p, "comment"))
                .ok_or_else(|| Error::new("That is not a review comment."))?;
            let body = form_raw(request, "body");
            if body.trim().is_empty() {
                return Ok(Some(
                    ActionResult::default().with_message("Write a reply first.", "warning"),
                ));
            }
            github.post(
                &slug.api(&format!("pulls/{}/comments/{}/replies", n, comment)),
                &json!({ "body": body }),
            )?;
            ActionResult::refresh().with_message("Reply added.", "success")
        }
        "thread.resolve" | "thread.unresolve" => {
            repo::context(github.host, p)?;
            let id = thread_id(&param(p, "thread"))?;
            let resolve = request.action == "thread.resolve";
            let mutation = if resolve {
                "mutation ResolveThread($id: ID!) { resolveReviewThread(input: { threadId: $id }) { thread { isResolved } } }"
            } else {
                "mutation UnresolveThread($id: ID!) { unresolveReviewThread(input: { threadId: $id }) { thread { isResolved } } }"
            };
            github.graphql(mutation, json!({ "id": id }))?;
            ActionResult::refresh().with_message(
                if resolve {
                    "Thread resolved."
                } else {
                    "Thread reopened."
                },
                "success",
            )
        }
        _ => return Ok(None),
    };
    Ok(Some(result))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::GitHubPlugin;
    use crate::tests::{FakeHost, act, action_named, shown};
    use taskproxy_plugin_sdk::Plugin;

    pub fn thread(
        id: &str,
        path: &str,
        line: Option<u64>,
        side: &str,
        resolved: bool,
        comments: &[(u64, &str, &str)],
    ) -> Value {
        json!({
            "id": id, "isResolved": resolved, "isOutdated": line.is_none(), "path": path, "line": line,
            "originalLine": line.unwrap_or(9), "diffSide": side,
            "comments": { "nodes": comments.iter().map(|(id, author, body)| json!({
                "databaseId": id, "body": body, "createdAt": "2026-11-11T12:00:00Z", "author": { "login": author }
            })).collect::<Vec<_>>() }
        })
    }

    const PATCH: &str = "@@ -10,4 +10,5 @@ fn login() {\n     let a = 1;\n-    let b = 2;\n+    let b = 3;\n+    let c = 4;\n     done();\n";

    #[test]
    fn threads_sit_after_the_lines_they_are_on() {
        let threads: Vec<Thread> = [
            thread(
                "T1",
                "src/login.rs",
                Some(12),
                "RIGHT",
                false,
                &[(1, "priya", "Why 4?")],
            ),
            thread(
                "T2",
                "src/login.rs",
                Some(11),
                "LEFT",
                false,
                &[(2, "sam", "Keep 2")],
            ),
            thread(
                "T3",
                "src/login.rs",
                None,
                "RIGHT",
                false,
                &[(3, "sam", "Old")],
            ),
        ]
        .iter()
        .map(Thread::read)
        .collect();
        let refs: Vec<&Thread> = threads.iter().collect();
        let (parts, unplaced) = interleave(PATCH, &refs);
        assert_eq!(
            parts,
            vec![
                Part::Code(
                    "@@ -10,4 +10,5 @@ fn login() {\n     let a = 1;\n-    let b = 2;\n".into()
                ),
                Part::Threads(vec![1]),
                Part::Code("+    let b = 3;\n+    let c = 4;\n".into()),
                Part::Threads(vec![0]),
                Part::Code("     done();\n".into()),
            ]
        );
        assert_eq!(unplaced, vec![2]);
    }

    #[test]
    fn a_thread_offers_a_reply_and_resolving() {
        let read = Thread::read(&thread(
            "PRRT_kw1",
            "a.rs",
            Some(3),
            "RIGHT",
            false,
            &[(77, "priya", "Rename this?"), (78, "octo-dev", "Done")],
        ));
        let slug = Slug::parse("acme/app").unwrap();
        let node = thread_node(
            &read,
            &slug,
            9,
            crate::util::parse_time("2026-11-11T16:42:00Z").unwrap(),
        );
        let text = shown(&node);
        assert!(
            text.contains("Line 3 · priya")
                && text.contains("2 comments")
                && text.contains("Rename this?"),
            "{}",
            text
        );
        let reply = action_named(&node, "thread.reply");
        assert_eq!(
            reply["params"],
            json!({ "repo": "acme/app", "number": "9", "comment": "77" })
        );
        assert_eq!(
            action_named(&node, "thread.resolve")["params"]["thread"],
            "PRRT_kw1"
        );
        let resolved = Thread {
            resolved: true,
            ..read
        };
        let node = thread_node(&resolved, &slug, 9, 0);
        action_named(&node, "thread.unresolve");
        assert!(matches!(node, Node::Section { open: false, .. }));
    }

    #[test]
    fn replies_and_resolving_send_their_requests() {
        let host = FakeHost::connected();
        host.answer(
            "POST",
            "/repos/acme/app/pulls/9/comments/77/replies",
            201,
            json!({ "id": 79 }),
        );
        host.answer_when(
            "POST",
            "/graphql",
            "resolveReviewThread",
            200,
            json!({ "data": { "resolveReviewThread": { "thread": { "isResolved": true } } } }),
        );
        let replied = act(
            &host,
            "pull",
            "thread.reply",
            json!({ "repo": "acme/app", "number": "9", "comment": "77" }),
            json!({ "body": "Fixed in the last commit." }),
        )
        .unwrap();
        assert!(replied.refresh);
        assert_eq!(
            host.sent_body("POST", "/repos/acme/app/pulls/9/comments/77/replies")
                .unwrap(),
            json!({ "body": "Fixed in the last commit." })
        );
        let resolved = act(
            &host,
            "gitFileNotes",
            "thread.resolve",
            json!({ "repo": "acme/app", "thread": "PRRT_kw1" }),
            json!({}),
        )
        .unwrap();
        assert_eq!(resolved.message.unwrap().text, "Thread resolved.");
        let sent = host.sent_body("POST", "/graphql").unwrap();
        assert_eq!(sent["variables"], json!({ "id": "PRRT_kw1" }));
        assert!(
            act(
                &host,
                "pull",
                "thread.resolve",
                json!({ "repo": "acme/app", "thread": "x\"} evil" }),
                json!({})
            )
            .is_err()
        );
    }

    #[test]
    fn file_notes_show_the_branchs_pull_request_threads_on_that_file() {
        let host = FakeHost::connected();
        host.answer(
            "GET",
            "/repos/acme/app",
            200,
            json!({ "default_branch": "main" }),
        );
        host.answer_when(
            "POST",
            "/graphql",
            "BranchThreads",
            200,
            json!({ "data": { "repository": { "pullRequests": { "nodes": [
                { "number": 8, "title": "Someone else's", "headRepositoryOwner": { "login": "stranger" } },
                { "number": 9, "title": "Fix the login timeout", "headRepositoryOwner": { "login": "acme" } }
            ] } } } }),
        );
        host.answer_when(
            "POST",
            "/graphql",
            "PullRequestThreads",
            200,
            json!({ "data": { "repository": { "pullRequest": { "reviewThreads": {
                "pageInfo": { "hasNextPage": false },
                "nodes": [
                    thread("T1", "src/login.rs", Some(12), "RIGHT", false, &[(1, "priya", "Why 4?")]),
                    thread("T2", "src/other.rs", Some(3), "RIGHT", false, &[(2, "sam", "Elsewhere")]),
                ] } } } } }),
        );
        let notes = GitHubPlugin
            .file_notes(
                &host,
                FileNotesRequest {
                    repo: String::new(),
                    branch: Some("12-fix".into()),
                    path: "src/login.rs".into(),
                },
            )
            .unwrap()
            .unwrap();
        let text = shown(&notes);
        assert!(
            text.contains("#9 Fix the login timeout")
                && text.contains("Why 4?")
                && !text.contains("Elsewhere"),
            "{}",
            text
        );
        assert!(
            text.contains("1 review thread on this file, 1 open"),
            "{}",
            text
        );
        let sent = graphql_bodies(&host);
        assert_eq!(
            sent[0]["variables"],
            json!({ "owner": "acme", "name": "app", "branch": "12-fix" })
        );
        assert_eq!(
            sent[1]["variables"]["number"], 9,
            "another fork's pull request of the same branch name is skipped"
        );
        // A file with no threads, a repo that isn't on GitHub, or no branch has nothing to say.
        assert_eq!(
            GitHubPlugin
                .file_notes(
                    &host,
                    FileNotesRequest {
                        repo: String::new(),
                        branch: Some("12-fix".into()),
                        path: "README.md".into()
                    }
                )
                .unwrap(),
            None
        );
        assert_eq!(
            GitHubPlugin
                .file_notes(
                    &host,
                    FileNotesRequest {
                        repo: "vendor/x".into(),
                        branch: Some("12-fix".into()),
                        path: "a".into()
                    }
                )
                .unwrap(),
            None
        );
        assert_eq!(
            GitHubPlugin
                .file_notes(
                    &host,
                    FileNotesRequest {
                        repo: String::new(),
                        branch: None,
                        path: "a".into()
                    }
                )
                .unwrap(),
            None
        );
    }

    #[test]
    fn file_notes_without_a_pull_request_say_nothing() {
        let host = FakeHost::connected();
        host.answer(
            "GET",
            "/repos/acme/app",
            200,
            json!({ "default_branch": "main" }),
        );
        host.answer_when(
            "POST",
            "/graphql",
            "BranchThreads",
            200,
            json!({ "data": { "repository": { "pullRequests": { "nodes": [] } } } }),
        );
        assert_eq!(
            GitHubPlugin
                .file_notes(
                    &host,
                    FileNotesRequest {
                        repo: String::new(),
                        branch: Some("x".into()),
                        path: "a".into()
                    }
                )
                .unwrap(),
            None
        );
    }

    /// The GraphQL requests sent, in order.
    pub fn graphql_bodies(host: &FakeHost) -> Vec<Value> {
        host.sent
            .borrow()
            .iter()
            .filter(|request| request.url.ends_with("/graphql"))
            .filter_map(|request| serde_json::from_str(request.body.as_deref()?).ok())
            .collect()
    }

    #[test]
    fn threads_and_their_comments_are_read_past_the_first_page() {
        let host = FakeHost::connected();
        let mut long = thread(
            "T1",
            "a.rs",
            Some(1),
            "RIGHT",
            false,
            &[(1, "priya", "First")],
        );
        long["comments"]["pageInfo"] = json!({ "hasNextPage": true, "endCursor": "C50" });
        // The second page of threads, asked for with the first page's cursor, is answered before the first.
        host.answer_when(
            "POST",
            "/graphql",
            "\"after\":\"T100\"",
            200,
            json!({ "data": { "repository": { "pullRequest": {
            "reviewThreads": { "pageInfo": { "hasNextPage": false }, "nodes": [
                thread("T101", "b.rs", Some(2), "RIGHT", true, &[(5, "sam", "Later page")])
            ] } } } } }),
        );
        host.answer_when("POST", "/graphql", "PullRequestThreads", 200, json!({ "data": { "repository": { "pullRequest": {
            "reviewThreads": { "pageInfo": { "hasNextPage": true, "endCursor": "T100" }, "nodes": [long] } } } } }));
        host.answer_when("POST", "/graphql", "\"after\":\"C150\"", 200, json!({ "data": { "node": { "comments": {
            "pageInfo": { "hasNextPage": false }, "nodes": [{ "databaseId": 3, "body": "Third", "author": { "login": "sam" } }] } } } }));
        host.answer_when("POST", "/graphql", "ThreadComments", 200, json!({ "data": { "node": { "comments": {
            "pageInfo": { "hasNextPage": true, "endCursor": "C150" },
            "nodes": [{ "databaseId": 2, "body": "Second", "author": { "login": "octo-dev" } }] } } } }));
        let github = crate::client::GitHub::connect(&host).unwrap().unwrap();
        let threads = for_pull(&github, &Slug::parse("acme/app").unwrap(), 9).unwrap();
        assert_eq!(threads.len(), 2);
        let bodies: Vec<&str> = threads[0]
            .comments
            .iter()
            .map(|c| c.body.as_str())
            .collect();
        assert_eq!(bodies, vec!["First", "Second", "Third"]);
        assert_eq!(threads[1].comments[0].body, "Later page");
        let sent = graphql_bodies(&host);
        assert_eq!(sent.len(), 4);
        assert_eq!(sent[0]["variables"]["after"], Value::Null);
        assert_eq!(sent[1]["variables"]["after"], "T100");
        assert_eq!(sent[2]["variables"], json!({ "id": "T1", "after": "C50" }));
        assert_eq!(sent[3]["variables"], json!({ "id": "T1", "after": "C150" }));
    }
}
