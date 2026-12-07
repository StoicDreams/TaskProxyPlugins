//! The GitHub plugin's pages drawn from made-up GitHub data, for the TaskProxy.com loops. The UI comes from the
//! plugin's own code, so the loops show what it really draws. The repository, Lumen Labs' Beacon, is fictional.
//!
//! Run with: cargo run -p taskproxy-github --example demo -- <folder>
use crate::GitHubPlugin;
use crate::testing::FakeHost;
use taskproxy_plugin_sdk::*;

const REPO: &str = "lumen-labs/beacon";
const SHA: &str = "4f2a9c1d8e7b6a5f4e3d2c1b0a9f8e7d6c5b4a39";

fn api(path: &str) -> String {
    if path.is_empty() {
        format!("/repos/{}", REPO)
    } else {
        format!("/repos/{}/{}", REPO, path)
    }
}

fn user(login: &str) -> Value {
    json!({ "login": login })
}

fn label(name: &str) -> Value {
    json!({ "name": name })
}

fn issue(
    n: u64,
    title: &str,
    labels: &[&str],
    assignees: &[&str],
    milestone: Option<&str>,
    comments: u64,
    updated: &str,
) -> Value {
    json!({
        "number": n, "title": title, "state": "open", "html_url": format!("https://github.com/{}/issues/{}", REPO, n),
        "user": user("priya-shah"), "labels": labels.iter().map(|l| label(l)).collect::<Vec<_>>(),
        "assignees": assignees.iter().map(|a| user(a)).collect::<Vec<_>>(),
        "milestone": milestone.map(|title| json!({ "number": 3, "title": title })), "comments": comments,
        "created_at": "2026-11-09T10:15:00Z", "updated_at": updated, "body": ""
    })
}

/// A pull request as the list asks for it. `states` is its checks, review decision, and whether it can merge.
fn listed_pull(
    n: u64,
    title: &str,
    author: &str,
    states: (&str, &str, &str),
    reviews: &[(&str, &str)],
    asked: &[&str],
) -> Value {
    let (checks, decision, mergeable) = states;
    json!({
        "number": n, "title": title, "isDraft": false, "state": "OPEN", "updatedAt": "2026-11-11T15:58:00Z",
        "headRefName": "x", "baseRefName": "main", "mergeable": mergeable, "reviewDecision": decision, "author": user(author),
        "reviewRequests": { "nodes": asked.iter().map(|a| json!({ "requestedReviewer": { "__typename": "User", "login": a } })).collect::<Vec<_>>() },
        "latestReviews": { "nodes": reviews.iter().map(|(a, s)| json!({ "author": user(a), "state": s })).collect::<Vec<_>>() },
        "commits": { "nodes": [{ "commit": { "statusCheckRollup": { "state": checks } } }] }
    })
}

fn review_thread(
    id: &str,
    path: &str,
    line: u64,
    resolved: bool,
    comments: &[(u64, &str, &str, &str)],
) -> Value {
    json!({
        "id": id, "isResolved": resolved, "isOutdated": false, "path": path, "line": line, "originalLine": line, "diffSide": "RIGHT",
        "comments": { "nodes": comments.iter().map(|(id, author, body, at)| json!({
            "databaseId": id, "body": body, "createdAt": at, "author": user(author)
        })).collect::<Vec<_>>() }
    })
}

/// A workflow run: its id, workflow, title and number, branch and event, status and conclusion, and start and end.
fn run(
    id: u64,
    workflow: &str,
    title: (&str, u64),
    on: (&str, &str),
    result: (&str, &str),
    times: (&str, &str),
) -> Value {
    let ((title, number), (branch, event), (status, conclusion), (started, updated)) =
        (title, on, result, times);
    json!({
        "id": id, "name": workflow, "display_title": title, "run_number": number, "head_branch": branch, "event": event,
        "status": status, "conclusion": conclusion, "run_started_at": started, "updated_at": updated,
        "html_url": format!("https://github.com/{}/actions/runs/{}", REPO, id)
    })
}

fn step(number: u64, name: &str, conclusion: &str, started: &str, completed: &str) -> Value {
    json!({ "number": number, "name": name, "status": "completed", "conclusion": conclusion, "started_at": started, "completed_at": completed })
}

const LOG: &str = "2026-11-11T15:40:02.0000000Z Current runner version: '2.321.0'\n\
2026-11-11T15:40:02.1000000Z Runner image: ubuntu-24.04\n\
2026-11-11T15:40:03.0000000Z ##[group]Run actions/checkout@v4\n\
2026-11-11T15:40:03.1000000Z with:\n\
2026-11-11T15:40:03.1000000Z   repository: lumen-labs/beacon\n\
2026-11-11T15:40:03.2000000Z ##[endgroup]\n\
2026-11-11T15:40:04.0000000Z Syncing repository: lumen-labs/beacon\n\
2026-11-11T15:40:05.0000000Z ##[group]Run cargo test --workspace\n\
2026-11-11T15:40:05.1000000Z cargo test --workspace\n\
2026-11-11T15:40:05.2000000Z ##[endgroup]\n\
2026-11-11T15:42:40.0000000Z    Compiling beacon-auth v2.4.0\n\
2026-11-11T15:43:10.0000000Z running 48 tests\n\
2026-11-11T15:43:11.0000000Z test session::refreshes_before_expiry ... ok\n\
2026-11-11T15:43:12.0000000Z test login::times_out_on_slow_networks ... FAILED\n\
2026-11-11T15:43:12.1000000Z \n\
2026-11-11T15:43:12.2000000Z ---- login::times_out_on_slow_networks stdout ----\n\
2026-11-11T15:43:12.3000000Z thread 'login::times_out_on_slow_networks' panicked at crates/auth/src/login.rs:88:9:\n\
2026-11-11T15:43:12.4000000Z assertion `left == right` failed: the login gave up after 10s\n\
2026-11-11T15:43:12.5000000Z test result: FAILED. 47 passed; 1 failed\n\
2026-11-11T15:43:13.0000000Z ##[error]Process completed with exit code 101.\n\
2026-11-11T15:43:14.0000000Z Post job cleanup.\n\
2026-11-11T15:43:14.1000000Z Cleaning up orphan processes\n";

const RELEASE_WORKFLOW: &str = "name: Release\n\non:\n  workflow_dispatch:\n    inputs:\n      version:\n        description: The version to release, such as 2.4.0\n        required: true\n      channel:\n        description: Where the build goes\n        type: choice\n        options: [stable, beta]\n        default: beta\n      dry-run:\n        description: Build everything but publish nothing\n        type: boolean\n        default: false\n\njobs:\n  release:\n    runs-on: ubuntu-latest\n    steps:\n      - uses: actions/checkout@v4\n";

/// A host answering like GitHub for the made-up Beacon repository, checked out on `12-fix-login-timeout`.
pub fn host() -> FakeHost {
    let host = FakeHost::connected();
    *host.remotes.borrow_mut() = Some(vec![GitRepo {
        repo: String::new(),
        selected: true,
        branch: Some("12-fix-login-timeout".into()),
        remotes: vec![GitRemote {
            name: "origin".into(),
            url: format!("https://github.com/{}.git", REPO),
        }],
    }]);
    *host.branch.borrow_mut() = Some("12-fix-login-timeout".into());
    host.answer("GET", "/user", 200, user("sam-lee"));
    host.answer("GET", &api(""), 200, json!({ "default_branch": "main", "allow_merge_commit": true, "allow_squash_merge": true, "allow_rebase_merge": false }));
    host.answer("GET", &api("labels"), 200, json!([
        { "name": "bug", "color": "d73a4a" }, { "name": "enhancement", "color": "a2eeef" }, { "name": "docs", "color": "0075ca" },
        { "name": "good first issue", "color": "7057ff" }, { "name": "performance", "color": "fbca04" }
    ]));
    host.answer(
        "GET",
        &api("milestones"),
        200,
        json!([{ "number": 3, "title": "2.4" }, { "number": 4, "title": "2.5" }]),
    );
    host.answer(
        "GET",
        &api("assignees"),
        200,
        json!([
            user("sam-lee"),
            user("priya-shah"),
            user("morgan-diaz"),
            user("pat-quinn")
        ]),
    );

    // Issues
    let mine = json!([
        issue(
            12,
            "Login times out on slow networks",
            &["bug"],
            &["sam-lee"],
            Some("2.4"),
            3,
            "2026-11-11T16:05:00Z"
        ),
        issue(
            18,
            "Show the build number in the About page",
            &["enhancement", "good first issue"],
            &["sam-lee"],
            None,
            0,
            "2026-11-11T09:30:00Z"
        ),
        issue(
            21,
            "Cache avatars between sessions",
            &["performance"],
            &["sam-lee", "pat-quinn"],
            Some("2.5"),
            1,
            "2026-11-10T17:12:00Z"
        ),
    ]);
    host.answer(
        "GET",
        &api("issues?state=open&assignee=sam-lee&sort=updated&direction=desc&per_page=30&page=1"),
        200,
        mine.clone(),
    );
    let mut all = mine.as_array().cloned().unwrap_or_default();
    all.insert(
        1,
        issue(
            24,
            "Dark theme loses contrast in the settings dialog",
            &["bug"],
            &["priya-shah"],
            Some("2.4"),
            5,
            "2026-11-11T13:40:00Z",
        ),
    );
    all.push(issue(
        25,
        "Document the plugin settings",
        &["docs"],
        &[],
        None,
        0,
        "2026-11-10T11:00:00Z",
    ));
    all.push(issue(
        27,
        "Retry webhook deliveries with backoff",
        &["enhancement"],
        &["morgan-diaz"],
        Some("2.5"),
        2,
        "2026-11-09T15:20:00Z",
    ));
    host.answer("GET", &api("issues"), 200, Value::Array(all));
    let mut twelve = issue(
        12,
        "Login times out on slow networks",
        &["bug"],
        &["sam-lee"],
        Some("2.4"),
        3,
        "2026-11-11T16:05:00Z",
    );
    twelve["body"] = json!(
        "Signing in over a slow connection gives up after 10 seconds, so people on trains or in the field can't log in.\n\n**Steps**\n1. Throttle the network to 3G\n2. Sign in\n\n**Expected:** the login waits up to 30 seconds and shows progress."
    );
    host.answer("GET", &api("issues/12"), 200, twelve);
    host.answer("GET", &api("issues/12/comments"), 200, json!([
        { "id": 9001, "user": user("priya-shah"), "body": "Seen it on the train every morning. The spinner just stops.", "created_at": "2026-11-10T08:12:00Z" },
        { "id": 9002, "user": user("morgan-diaz"), "body": "The timeout is hard-coded in `login.rs`. Should it follow the request timeout setting?", "created_at": "2026-11-10T14:30:00Z" },
        { "id": 9003, "user": user("sam-lee"), "body": "Yes. I'll make it 30 seconds by default and read the setting.", "created_at": "2026-11-11T16:05:00Z" }
    ]));

    // Pull requests
    host.answer_when("POST", "/graphql", "PullRequestList", 200, json!({ "data": { "search": {
        "issueCount": 3, "pageInfo": { "hasNextPage": false, "endCursor": null },
        "nodes": [
            listed_pull(31, "Wait up to 30 seconds for a login", "sam-lee", ("FAILURE", "CHANGES_REQUESTED", "MERGEABLE"), &[("priya-shah", "CHANGES_REQUESTED")], &["morgan-diaz"]),
            listed_pull(29, "Raise contrast of dialog text in the dark theme", "priya-shah", ("SUCCESS", "APPROVED", "MERGEABLE"), &[("sam-lee", "APPROVED")], &[]),
            listed_pull(28, "Retry webhook deliveries", "morgan-diaz", ("PENDING", "REVIEW_REQUIRED", "CONFLICTING"), &[], &["sam-lee"])
        ] } } }));
    let patch = "@@ -80,12 +80,14 @@ impl Login {\n     pub fn start(&self, account: &Account) -> Result<Session> {\n-        let timeout = Duration::from_secs(10);\n+        let timeout = self.settings.request_timeout().unwrap_or(DEFAULT_TIMEOUT);\n         let started = Instant::now();\n         loop {\n             match self.client.poll(account) {\n                 Ok(session) => return Ok(session),\n                 Err(Error::Pending) if started.elapsed() < timeout => {\n+                    self.progress.tick();\n                     std::thread::sleep(POLL_INTERVAL);\n                 }\n                 Err(error) => return Err(error),\n             }";
    host.answer("GET", &api("pulls/31"), 200, json!({
        "number": 31, "title": "Wait up to 30 seconds for a login", "state": "open", "merged": false, "draft": false,
        "mergeable": true, "mergeable_state": "blocked", "user": user("sam-lee"), "created_at": "2026-11-11T10:20:00Z",
        "html_url": format!("https://github.com/{}/pull/31", REPO), "head": { "ref": "12-fix-login-timeout", "sha": SHA },
        "base": { "ref": "main" }, "requested_reviewers": [user("morgan-diaz")], "requested_teams": [], "changed_files": 2, "comments": 1,
        "body": "Logins now wait for the request timeout setting, 30 seconds by default, and show progress while they wait.\n\nFixes #12"
    }));
    host.answer("GET", &format!("{}?per_page=100", api(&format!("commits/{}/check-runs", SHA))), 200, json!({ "check_runs": [
        { "name": "test (ubuntu-latest)", "status": "completed", "conclusion": "failure", "started_at": "2026-11-11T15:40:00Z", "completed_at": "2026-11-11T15:43:14Z" },
        { "name": "test (windows-latest)", "status": "completed", "conclusion": "success", "started_at": "2026-11-11T15:40:00Z", "completed_at": "2026-11-11T15:46:02Z" },
        { "name": "lint", "status": "completed", "conclusion": "success", "started_at": "2026-11-11T15:40:00Z", "completed_at": "2026-11-11T15:41:20Z" }
    ] }));
    host.answer("GET", &api("pulls/31/reviews"), 200, json!([
        { "user": user("priya-shah"), "state": "CHANGES_REQUESTED", "submitted_at": "2026-11-11T14:02:00Z",
          "body": "Nice. One thing: the test still expects the old 10 second limit." }
    ]));
    host.answer("GET", &api("pulls/31/commits"), 200, json!([
        { "sha": "a1b2c3d4e5", "author": user("sam-lee"), "commit": { "message": "Read the login timeout from the settings", "author": { "name": "Sam Lee", "date": "2026-11-11T10:02:00Z" } } },
        { "sha": "f6e5d4c3b2", "author": user("sam-lee"), "commit": { "message": "Show progress while a login waits", "author": { "name": "Sam Lee", "date": "2026-11-11T10:18:00Z" } } }
    ]));
    host.answer("GET", &api("pulls/31/files"), 200, json!([
        { "filename": "crates/auth/src/login.rs", "status": "modified", "additions": 2, "deletions": 1, "patch": patch },
        { "filename": "crates/auth/src/settings.rs", "status": "modified", "additions": 6, "deletions": 0,
          "patch": "@@ -12,6 +12,12 @@ pub struct Settings {\n+pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);\n+\n+impl Settings {\n+    pub fn request_timeout(&self) -> Option<Duration> {\n+        self.request_timeout_secs.map(Duration::from_secs)\n+    }" }
    ]));
    host.answer("GET", &api("issues/31/comments"), 200, json!([
        { "id": 9101, "user": user("morgan-diaz"), "body": "I'll look at it after lunch.", "created_at": "2026-11-11T12:10:00Z" }
    ]));
    let threads = json!([
        review_thread(
            "PRRT_demo1",
            "crates/auth/src/login.rs",
            81,
            false,
            &[
                (
                    7001,
                    "priya-shah",
                    "Should a timeout of 0 mean wait forever? Today it would fail at once.",
                    "2026-11-11T14:00:00Z"
                ),
                (
                    7002,
                    "sam-lee",
                    "Good catch. I'll treat 0 as the default.",
                    "2026-11-11T14:20:00Z"
                )
            ]
        ),
        review_thread(
            "PRRT_demo2",
            "crates/auth/src/login.rs",
            87,
            true,
            &[(
                7003,
                "morgan-diaz",
                "Nice touch with the progress tick.",
                "2026-11-11T13:00:00Z"
            )]
        )
    ]);
    host.answer_when("POST", "/graphql", "PullRequestThreads", 200, json!({ "data": { "repository": { "pullRequest": { "reviewThreads": { "nodes": threads } } } } }));
    host.answer_when("POST", "/graphql", "BranchThreads", 200, json!({ "data": { "repository": { "pullRequests": { "nodes": [
        { "number": 31, "title": "Wait up to 30 seconds for a login", "reviewThreads": { "nodes": threads } }
    ] } } } }));
    let mut card_pull = listed_pull(
        31,
        "Wait up to 30 seconds for a login",
        "sam-lee",
        ("FAILURE", "CHANGES_REQUESTED", "MERGEABLE"),
        &[],
        &[],
    );
    card_pull["state"] = json!("OPEN");
    host.answer_when(
        "POST",
        "/graphql",
        "BranchPullRequest",
        200,
        json!({ "data": { "repository": { "pullRequests": { "nodes": [card_pull] } } } }),
    );

    // New pull request, from a branch with no pull request yet.
    host.answer(
        "GET",
        &api("pulls?head=lumen-labs%3A18-build-number&state=open&per_page=1"),
        200,
        json!([]),
    );
    host.answer("GET", &api("compare/main...18-build-number"), 200, json!({
        "commits": [
            { "sha": "c0ffee1234", "author": user("sam-lee"), "commit": { "message": "Read the build number at compile time", "author": { "date": "2026-11-11T15:10:00Z" } } },
            { "sha": "decade5678", "author": user("sam-lee"), "commit": { "message": "Show the build number on the About page", "author": { "date": "2026-11-11T15:30:00Z" } } }
        ],
        "files": [
            { "filename": "build.rs", "status": "added", "additions": 9, "deletions": 0, "patch": "@@ -0,0 +1,9 @@\n+fn main() {\n+    println!(\"cargo:rustc-env=BUILD_NUMBER={}\", build_number());\n+}" },
            { "filename": "src/about.rs", "status": "modified", "additions": 3, "deletions": 1, "patch": "@@ -20,3 +20,5 @@\n-    ui.label(VERSION);\n+    ui.label(format!(\"{} (build {})\", VERSION, env!(\"BUILD_NUMBER\")));" }
        ]
    }));
    *host.ai.borrow_mut() = Some("Show the build number on the About page\n\nThe About page now shows the build number beside the version, such as **2.4.0 (build 1187)**, so a bug report says exactly which build it came from.\n\n- `build.rs` reads the build number from CI, or `dev` for local builds\n- The About page shows it after the version\n\nFixes #18".into());

    // Actions
    host.answer("GET", &api("actions/workflows"), 200, json!({ "workflows": [
        { "id": 101, "name": "CI", "path": ".github/workflows/ci.yml", "state": "active" },
        { "id": 102, "name": "Release", "path": ".github/workflows/release.yml", "state": "active" },
        { "id": 103, "name": "Docs", "path": ".github/workflows/docs.yml", "state": "active" }
    ] }));
    host.answer("GET", &api("actions/runs"), 200, json!({ "total_count": 5, "workflow_runs": [
        run(8801, "CI", ("Wait up to 30 seconds for a login", 412), ("12-fix-login-timeout", "pull_request"), ("completed", "failure"), ("2026-11-11T15:40:00Z", "2026-11-11T15:46:02Z")),
        run(8800, "CI", ("Raise contrast of dialog text in the dark theme", 411), ("24-dark-contrast", "pull_request"), ("completed", "success"), ("2026-11-11T14:10:00Z", "2026-11-11T14:15:40Z")),
        run(8799, "Docs", ("Document the plugin settings", 97), ("main", "push"), ("in_progress", ""), ("2026-11-11T16:38:00Z", "2026-11-11T16:40:00Z")),
        run(8790, "Release", ("Release 2.3.1", 23), ("main", "workflow_dispatch"), ("completed", "success"), ("2026-11-08T09:00:00Z", "2026-11-08T09:12:30Z")),
        run(8788, "CI", ("Retry webhook deliveries", 409), ("28-webhook-retry", "pull_request"), ("completed", "cancelled"), ("2026-11-08T08:40:00Z", "2026-11-08T08:41:10Z"))
    ] }));
    host.answer(
        "GET",
        &api("actions/runs/8801"),
        200,
        run(
            8801,
            "CI",
            ("Wait up to 30 seconds for a login", 412),
            ("12-fix-login-timeout", "pull_request"),
            ("completed", "failure"),
            ("2026-11-11T15:40:00Z", "2026-11-11T15:46:02Z"),
        ),
    );
    host.answer("GET", &api("actions/runs/8801/jobs"), 200, json!({ "jobs": [
        { "id": 66001, "name": "test (ubuntu-latest)", "status": "completed", "conclusion": "failure", "started_at": "2026-11-11T15:40:00Z", "completed_at": "2026-11-11T15:43:14Z",
          "steps": [
            step(1, "Set up job", "success", "2026-11-11T15:40:00Z", "2026-11-11T15:40:02Z"),
            step(2, "Run actions/checkout@v4", "success", "2026-11-11T15:40:03Z", "2026-11-11T15:40:04Z"),
            step(3, "Test", "failure", "2026-11-11T15:40:05Z", "2026-11-11T15:43:13Z"),
            step(4, "Post Run actions/checkout@v4", "success", "2026-11-11T15:43:14Z", "2026-11-11T15:43:14Z")
          ] },
        { "id": 66002, "name": "test (windows-latest)", "status": "completed", "conclusion": "success", "started_at": "2026-11-11T15:40:00Z", "completed_at": "2026-11-11T15:46:02Z",
          "steps": [step(1, "Set up job", "success", "2026-11-11T15:40:00Z", "2026-11-11T15:40:05Z"), step(2, "Test", "success", "2026-11-11T15:40:06Z", "2026-11-11T15:46:00Z")] },
        { "id": 66003, "name": "lint", "status": "completed", "conclusion": "success", "started_at": "2026-11-11T15:40:00Z", "completed_at": "2026-11-11T15:41:20Z",
          "steps": [step(1, "Clippy", "success", "2026-11-11T15:40:10Z", "2026-11-11T15:41:18Z")] }
    ] }));
    host.answer("GET", &api("actions/jobs/66001"), 200, json!({ "id": 66001, "name": "test (ubuntu-latest)", "status": "completed", "run_id": 8801 }));
    host.answer_text("GET", &api("actions/jobs/66001/logs"), 200, LOG);
    host.answer_text(
        "GET",
        &api("contents/.github/workflows/release.yml"),
        200,
        RELEASE_WORKFLOW,
    );

    // Releases
    let release = |id: u64, tag: &str, draft: bool, published: Option<&str>, body: &str| {
        json!({
            "id": id, "name": format!("Beacon {}", tag.trim_start_matches('v')), "tag_name": tag, "draft": draft, "prerelease": false,
            "target_commitish": "main", "author": user("priya-shah"), "created_at": "2026-11-11T11:00:00Z", "published_at": published,
            "body": body, "html_url": format!("https://github.com/{}/releases/tag/{}", REPO, tag)
        })
    };
    let draft_notes = "## Fixed\n- Logins wait up to 30 seconds on slow networks, and show progress (#31)\n- Dialog text keeps its contrast in the dark theme (#29)\n\n## New\n- The About page shows the build number (#33)";
    host.answer(
        "GET",
        &api("releases"),
        200,
        json!([
            release(501, "v2.4.0", true, None, draft_notes),
            release(
                498,
                "v2.3.1",
                false,
                Some("2026-11-08T09:12:00Z"),
                "## Fixed\n- Crash when a webhook URL has a trailing space (#22)"
            ),
            release(
                490,
                "v2.3.0",
                false,
                Some("2026-10-27T15:00:00Z"),
                "## New\n- Webhooks for deploys (#15)"
            )
        ]),
    );
    host.answer(
        "GET",
        &api("releases/501"),
        200,
        release(501, "v2.4.0", true, None, draft_notes),
    );
    host.answer(
        "GET",
        &api("releases/latest"),
        200,
        json!({ "tag_name": "v2.3.1" }),
    );
    host.store.borrow_mut().insert("releaseDraft:lumen-labs/beacon".into(), json!({
        "tag": "v2.4.0", "target": "main", "previous": "v2.3.1", "name": "v2.4.0",
        "body": "## What's Changed\n* Wait up to 30 seconds for a login by @sam-lee in https://github.com/lumen-labs/beacon/pull/31\n* Raise contrast of dialog text in the dark theme by @priya-shah in https://github.com/lumen-labs/beacon/pull/29\n\n**Full Changelog**: https://github.com/lumen-labs/beacon/compare/v2.3.1...v2.4.0"
    }));

    // Notifications
    host.answer("GET", "/notifications", 200, json!([
        { "id": "5001", "reason": "review_requested", "updated_at": "2026-11-11T16:20:00Z", "repository": { "full_name": REPO },
          "subject": { "title": "Retry webhook deliveries", "type": "PullRequest", "url": format!("https://api.github.com/repos/{}/pulls/28", REPO) } },
        { "id": "5002", "reason": "ci_activity", "updated_at": "2026-11-11T15:46:00Z", "repository": { "full_name": REPO },
          "subject": { "title": "CI workflow run failed for 12-fix-login-timeout branch", "type": "CheckSuite", "url": "" } },
        { "id": "5003", "reason": "mention", "updated_at": "2026-11-11T14:02:00Z", "repository": { "full_name": REPO },
          "subject": { "title": "Dark theme loses contrast in the settings dialog", "type": "Issue", "url": format!("https://api.github.com/repos/{}/issues/24", REPO) } }
    ]));
    host
}

fn params(pairs: &[(&str, &str)]) -> Map<String, Value> {
    pairs
        .iter()
        .map(|(key, value)| (key.to_string(), json!(value)))
        .collect()
}

/// Each screen, by name.
pub fn screens() -> Result<Vec<(&'static str, Value)>> {
    let host = host();
    let render = |page: &str, pairs: &[(&str, &str)]| -> Result<Value> {
        let node = GitHubPlugin.render(
            &host,
            RenderRequest {
                page: page.into(),
                params: params(pairs),
            },
        )?;
        Ok(serde_json::to_value(node)?)
    };
    let ask = |page: &str, action: &str, pairs: Value, form: Value| -> Result<Value> {
        let result = GitHubPlugin.action(
            &host,
            ActionRequest {
                page: page.into(),
                action: action.into(),
                params: pairs.as_object().cloned().unwrap_or_default(),
                form: form.as_object().cloned().unwrap_or_default(),
                ..Default::default()
            },
        )?;
        Ok(serde_json::to_value(result)?)
    };
    let mut screens = vec![
        ("issues", render("issues", &[])?),
        ("all-issues", render("all-issues", &[])?),
        (
            "issue",
            render("issue", &[("repo", REPO), ("number", "12")])?,
        ),
        (
            "labels-options",
            ask(
                "issues",
                "issue.labels.options",
                json!({ "repo": REPO, "number": "12", "current": ["bug"] }),
                json!({}),
            )?,
        ),
        (
            "mentions",
            ask(
                "issue",
                "people.suggest",
                json!({ "repo": REPO, "query": "p" }),
                json!({}),
            )?,
        ),
        (
            "new-issue",
            render(
                "new-issue",
                &[(
                    "text",
                    "test login::times_out_on_slow_networks ... FAILED\nthread 'login::times_out_on_slow_networks' panicked at crates/auth/src/login.rs:88:9:\nassertion `left == right` failed: the login gave up after 10s",
                )],
            )?,
        ),
        ("pulls", render("pulls", &[])?),
        ("pull", render("pull", &[("repo", REPO), ("number", "31")])?),
        (
            "branch-card",
            serde_json::to_value(GitHubPlugin.branch_info(
                &host,
                BranchInfoRequest {
                    branch: "12-fix-login-timeout".into(),
                },
            )?)?,
        ),
        (
            "file-notes",
            serde_json::to_value(GitHubPlugin.file_notes(
                &host,
                FileNotesRequest {
                    repo: String::new(),
                    branch: Some("12-fix-login-timeout".into()),
                    path: "crates/auth/src/login.rs".into(),
                },
            )?)?,
        ),
    ];
    // New pull request, before and after Write with AI, from a branch without one.
    *host.branch.borrow_mut() = Some("18-build-number".into());
    if let Some(repos) = host.remotes.borrow_mut().as_mut() {
        repos[0].branch = Some("18-build-number".into());
    }
    screens.push(("new-pull", render("new-pull", &[])?));
    ask(
        "new-pull",
        "pr.ai",
        json!({ "repo": REPO, "branch": "18-build-number", "base": "main" }),
        json!({ "guide": "" }),
    )?;
    screens.push(("new-pull-drafted", render("new-pull", &[])?));
    screens.push(("actions", render("actions", &[])?));
    screens.push(("run", render("run", &[("repo", REPO), ("run", "8801")])?));
    screens.push(("log", render("log", &[("repo", REPO), ("job", "66001")])?));
    screens.push((
        "log-search",
        render("log", &[("repo", REPO), ("job", "66001"), ("q", "login")])?,
    ));
    screens.push((
        "dispatch",
        render(
            "dispatch",
            &[("repo", REPO), ("workflow", "102"), ("ref", "main")],
        )?,
    ));
    screens.push(("releases", render("releases", &[])?));
    screens.push((
        "release",
        render("release", &[("repo", REPO), ("id", "501")])?,
    ));
    screens.push(("new-release", render("new-release", &[])?));
    screens.push((
        "notifications",
        serde_json::to_value(GitHubPlugin.notifications(&host, NotificationsRequest {})?)?,
    ));
    Ok(screens)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_demo_screen_renders() {
        let screens = screens().unwrap();
        assert_eq!(screens.len(), 21);
        for (name, screen) in &screens {
            assert!(!screen.is_null(), "{}", name);
            let text = serde_json::to_string(screen).unwrap();
            assert!(
                !text.contains("GitHub needs a token") && !text.contains("GitHub could not"),
                "{}: {}",
                name,
                text
            );
        }
        let named = |name: &str| {
            serde_json::to_string(&screens.iter().find(|(found, _)| *found == name).unwrap().1)
                .unwrap()
        };
        for (name, expected) in [
            ("issues", "Login times out on slow networks"),
            ("all-issues", "Dark theme loses contrast"),
            ("issue", "I'll make it 30 seconds by default"),
            ("labels-options", "✓ bug"),
            ("mentions", "priya-shah"),
            ("new-issue", "the login gave up after 10s"),
            ("pulls", "Changes requested"),
            ("pull", "Should a timeout of 0 mean wait forever?"),
            ("branch-card", "Fixes #12"),
            ("file-notes", "#31 Wait up to 30 seconds for a login"),
            (
                "new-pull",
                "From 18-build-number into main: 2 commits, 2 files changed.",
            ),
            (
                "new-pull-drafted",
                "so a bug report says exactly which build it came from",
            ),
            ("actions", "Wait up to 30 seconds for a login #412"),
            ("run", "Re-run failed jobs"),
            ("log", "Error: Process completed with exit code 101."),
            ("log-search", "lines contain 'login'"),
            ("dispatch", "The version to release, such as 2.4.0"),
            ("releases", "Beacon 2.4.0"),
            ("release", "Publish release"),
            ("new-release", "Rewrite with AI"),
            ("notifications", "Workflow run failed"),
        ] {
            assert!(
                named(name).contains(expected),
                "{} in {}: {}",
                expected,
                name,
                named(name)
            );
        }
    }
}
