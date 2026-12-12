//! Talks to GitHub's REST API (v3) and its GraphQL API at api.github.com, with the user's token.
use crate::util::sentence;
use taskproxy_plugin_sdk::{Error, Host, HttpRequest, HttpResponse, Result, Value, json};

pub const TOKEN: &str = "github_token";
pub const API: &str = "https://api.github.com";
const USER_AGENT: &str = "TaskProxy-GitHub-Plugin";
pub const API_VERSION: &str = "2022-11-28";

/// The start of every error that means the token is wrong or lacks access, so a page shows the settings button.
pub const TOKEN_REFUSED: &str = "GitHub did not accept the token.";
pub const NO_ACCESS: &str = "GitHub says the token may not do this.";
pub const NOT_FOUND: &str = "GitHub could not find that.";
pub const RATE_LIMITED: &str = "GitHub is limiting requests right now.";

pub struct GitHub<'a> {
    pub host: &'a dyn Host,
    token: String,
}

/// What went wrong with a request, as a page shows it.
#[derive(Debug, PartialEq)]
pub enum Problem {
    /// The token is missing, wrong, or can't reach this: offer the settings.
    Settings,
    /// Too many requests: wait.
    RateLimit,
    /// Anything else, shown as the error it is.
    Other,
}

pub fn problem(error: &Error) -> Problem {
    if error.0.starts_with(RATE_LIMITED) {
        Problem::RateLimit
    } else if error.0.starts_with(TOKEN_REFUSED)
        || error.0.starts_with(NO_ACCESS)
        || error.0.starts_with(NOT_FOUND)
    {
        Problem::Settings
    } else {
        Problem::Other
    }
}

/// GitHub's message and its validation errors, as one sentence or a few.
pub fn error_text(body: &Value) -> String {
    let mut parts = Vec::new();
    if let Some(message) = body.get("message").and_then(Value::as_str) {
        parts.push(sentence(message));
    }
    for error in body
        .get("errors")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
    {
        let text = match error {
            Value::String(text) => text.clone(),
            _ => error
                .get("message")
                .and_then(Value::as_str)
                .map(String::from)
                .or_else(|| {
                    let field = error.get("field").and_then(Value::as_str)?;
                    let code = error.get("code").and_then(Value::as_str)?;
                    Some(format!("{} is {}", field, code.replace('_', " ")))
                })
                .unwrap_or_default(),
        };
        if !text.is_empty() {
            parts.push(sentence(&text));
        }
    }
    parts.join(" ")
}

/// Turns a response that is not a success into an error the user can act on.
pub fn refusal(response: &HttpResponse) -> Error {
    let body = response.json().unwrap_or(Value::Null);
    let detail = error_text(&body);
    let limited = detail.to_lowercase().contains("rate limit");
    Error(match response.status {
        401 => format!(
            "{} Check the token in the plugin's settings, or create a new one if it expired.",
            TOKEN_REFUSED
        ),
        403 | 429 if limited || response.status == 429 => {
            format!("{} Wait a few minutes and try again.", RATE_LIMITED)
        }
        403 => format!(
            "{} {} Check the token's permissions in the plugin's settings.",
            NO_ACCESS, detail
        )
        .replace("  ", " "),
        404 => format!(
            "{} If the repository is private, check that the token can read it.",
            NOT_FOUND
        ),
        405 | 409 | 422 if !detail.is_empty() => format!("GitHub refused this: {}", detail),
        status if detail.is_empty() => format!("GitHub answered with an error ({}).", status),
        _ => format!("GitHub answered with an error: {}", detail),
    })
}

/// The token set for this project, or `None` until there is one.
fn token(host: &dyn Host) -> Result<Option<String>> {
    Ok(host
        .var(TOKEN)?
        .map(|token| token.trim().to_string())
        .filter(|token| !token.is_empty()))
}

/// The fingerprint of the token set for this project, as [`GitHub::account_key`] gives it, for reading what was kept
/// for it without connecting. `None` until a token is set.
pub fn account_key(host: &dyn Host) -> Option<String> {
    token(host)
        .ok()
        .flatten()
        .map(|token| crate::util::fingerprint(&token))
}

impl<'a> GitHub<'a> {
    /// `None` until the token is set.
    pub fn connect(host: &'a dyn Host) -> Result<Option<Self>> {
        Ok(token(host)?.map(|token| GitHub { host, token }))
    }

    /// The token's fingerprint, so what is kept per sign-in, such as who you are, is kept apart per token.
    pub fn account_key(&self) -> String {
        crate::util::fingerprint(&self.token)
    }

    fn signed(&self, request: HttpRequest) -> HttpRequest {
        let accept = request
            .headers
            .get("Accept")
            .cloned()
            .unwrap_or_else(|| "application/vnd.github+json".into());
        request
            .header("Authorization", format!("Bearer {}", self.token))
            .header("Accept", accept)
            .header("X-GitHub-Api-Version", API_VERSION)
            .header("User-Agent", USER_AGENT)
    }

    fn send(&self, request: HttpRequest) -> Result<Value> {
        let response = self.host.http(&self.signed(request))?;
        if response.is_success() {
            return response.json();
        }
        Err(refusal(&response))
    }

    fn url(path: &str) -> String {
        format!("{}/{}", API, path.trim_start_matches('/'))
    }

    pub fn get(&self, path: &str) -> Result<Value> {
        self.send(HttpRequest::new("GET", Self::url(path)))
    }

    pub fn post(&self, path: &str, body: &Value) -> Result<Value> {
        self.send(HttpRequest::new("POST", Self::url(path)).json(body))
    }

    pub fn patch(&self, path: &str, body: &Value) -> Result<Value> {
        self.send(HttpRequest::new("PATCH", Self::url(path)).json(body))
    }

    pub fn put(&self, path: &str, body: &Value) -> Result<Value> {
        self.send(HttpRequest::new("PUT", Self::url(path)).json(body))
    }

    pub fn delete(&self, path: &str, body: Option<&Value>) -> Result<Value> {
        let request = HttpRequest::new("DELETE", Self::url(path));
        self.send(match body {
            Some(body) => request.json(body),
            None => request,
        })
    }

    /// A file's text from the repo, such as a workflow's, or `None` when there is no such file.
    pub fn file_text(&self, path: &str) -> Result<Option<String>> {
        let response = self.host.http(
            &self.signed(
                HttpRequest::new("GET", Self::url(path))
                    .header("Accept", "application/vnd.github.raw+json"),
            ),
        )?;
        match response.status {
            200 => Ok(Some(response.body)),
            404 => Ok(None),
            _ => Err(refusal(&response)),
        }
    }

    /// Text GitHub answers with a redirect to where it is stored, such as a job's log.
    pub fn redirected_text(&self, path: &str) -> Result<String> {
        let response = self.host.http(
            &self
                .signed(HttpRequest::new("GET", Self::url(path)))
                .follow_redirects(),
        )?;
        if response.is_success() {
            return Ok(response.body);
        }
        if (300..400).contains(&response.status) {
            return Err(Error::new(
                "This version of Task Proxy can't follow GitHub to where logs are kept. Update Task Proxy.",
            ));
        }
        if response.status == 410 {
            return Err(Error::new(
                "GitHub no longer keeps this log. Logs are deleted after the repository's retention period.",
            ));
        }
        Err(refusal(&response))
    }

    /// A GraphQL query's `data`, or its errors as an error.
    pub fn graphql(&self, query: &str, variables: Value) -> Result<Value> {
        let answer = self.post(
            "graphql",
            &json!({ "query": query, "variables": variables }),
        )?;
        if let Some(errors) = answer.get("errors").and_then(Value::as_array)
            && !errors.is_empty()
        {
            let messages: Vec<String> = errors
                .iter()
                .filter_map(|error| error.get("message").and_then(Value::as_str))
                .map(sentence)
                .collect();
            let text = messages.join(" ");
            if text.to_lowercase().contains("rate limit") {
                return Err(Error(format!(
                    "{} Wait a few minutes and try again.",
                    RATE_LIMITED
                )));
            }
            if errors
                .iter()
                .any(|error| error.get("type").and_then(Value::as_str) == Some("NOT_FOUND"))
            {
                return Err(Error(format!(
                    "{} If the repository is private, check that the token can read it.",
                    NOT_FOUND
                )));
            }
            return Err(Error(format!("GitHub answered with an error: {}", text)));
        }
        Ok(answer.get("data").cloned().unwrap_or(Value::Null))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::FakeHost;

    #[test]
    fn requests_carry_the_token_and_github_headers() {
        let host = FakeHost::connected();
        host.answer("GET", "/user", 200, json!({ "login": "octo-dev" }));
        let github = GitHub::connect(&host).unwrap().unwrap();
        assert_eq!(github.get("user").unwrap()["login"], "octo-dev");
        let sent = host.sent.borrow();
        assert_eq!(sent[0].url, "https://api.github.com/user");
        assert_eq!(sent[0].headers["Authorization"], "Bearer test-token");
        assert_eq!(sent[0].headers["Accept"], "application/vnd.github+json");
        assert_eq!(sent[0].headers["X-GitHub-Api-Version"], "2022-11-28");
        assert!(!sent[0].headers["User-Agent"].is_empty());
        assert!(!sent[0].url.contains("test-token"));
    }

    #[test]
    fn errors_are_sentences_that_say_what_to_do() {
        let host = FakeHost::connected();
        host.answer("GET", "/a", 401, json!({ "message": "Bad credentials" }));
        host.answer(
            "GET",
            "/b",
            403,
            json!({ "message": "API rate limit exceeded for user ID 1." }),
        );
        host.answer(
            "GET",
            "/c",
            403,
            json!({ "message": "Resource not accessible by personal access token" }),
        );
        host.answer("GET", "/d", 404, json!({ "message": "Not Found" }));
        host.answer("POST", "/e", 422, json!({ "message": "Validation Failed",
            "errors": [{ "resource": "PullRequest", "code": "custom", "message": "A pull request already exists for acme:12-login." }] }));
        host.answer("GET", "/f", 500, json!({}));
        let github = GitHub::connect(&host).unwrap().unwrap();
        let a = github.get("a").unwrap_err();
        assert!(a.0.starts_with(TOKEN_REFUSED));
        assert_eq!(problem(&a), Problem::Settings);
        let b = github.get("b").unwrap_err();
        assert_eq!(problem(&b), Problem::RateLimit);
        let c = github.get("c").unwrap_err();
        assert!(
            c.0.contains("Resource not accessible by personal access token."),
            "{}",
            c.0
        );
        assert_eq!(problem(&c), Problem::Settings);
        assert_eq!(problem(&github.get("d").unwrap_err()), Problem::Settings);
        assert_eq!(
            github.post("e", &json!({})).unwrap_err().0,
            "GitHub refused this: Validation Failed. A pull request already exists for acme:12-login."
        );
        assert_eq!(
            github.get("f").unwrap_err().0,
            "GitHub answered with an error (500)."
        );
    }

    #[test]
    fn graphql_errors_become_sentences() {
        let host = FakeHost::connected();
        host.answer(
            "POST",
            "/graphql",
            200,
            json!({ "data": null,
            "errors": [{ "type": "NOT_FOUND", "message": "Could not resolve to a Repository" }] }),
        );
        let github = GitHub::connect(&host).unwrap().unwrap();
        let error = github
            .graphql("query { viewer { login } }", json!({}))
            .unwrap_err();
        assert_eq!(problem(&error), Problem::Settings);
        let sent: Value =
            serde_json::from_str(host.sent.borrow()[0].body.as_deref().unwrap()).unwrap();
        assert_eq!(sent["query"], "query { viewer { login } }");
    }

    #[test]
    fn logs_follow_redirects_and_files_come_raw() {
        let host = FakeHost::connected();
        host.answer_text(
            "GET",
            "/repos/acme/app/actions/jobs/5/logs",
            200,
            "line one",
        );
        host.answer_text(
            "GET",
            "/repos/acme/app/contents/.github/workflows/ci.yml",
            200,
            "on: push",
        );
        host.answer(
            "GET",
            "/repos/acme/app/contents/missing.yml",
            404,
            json!({ "message": "Not Found" }),
        );
        host.answer(
            "GET",
            "/repos/acme/app/actions/jobs/6/logs",
            302,
            Value::Null,
        );
        let github = GitHub::connect(&host).unwrap().unwrap();
        assert_eq!(
            github
                .redirected_text("repos/acme/app/actions/jobs/5/logs")
                .unwrap(),
            "line one"
        );
        assert_eq!(host.sent.borrow()[0].redirect.as_deref(), Some("follow"));
        assert_eq!(
            github
                .file_text("repos/acme/app/contents/.github/workflows/ci.yml")
                .unwrap()
                .as_deref(),
            Some("on: push")
        );
        assert_eq!(
            host.sent.borrow()[1].headers["Accept"],
            "application/vnd.github.raw+json"
        );
        assert_eq!(
            github
                .file_text("repos/acme/app/contents/missing.yml")
                .unwrap(),
            None
        );
        assert!(
            github
                .redirected_text("repos/acme/app/actions/jobs/6/logs")
                .unwrap_err()
                .0
                .contains("Update Task Proxy")
        );
    }

    #[test]
    fn no_token_means_no_connection() {
        assert!(GitHub::connect(&FakeHost::default()).unwrap().is_none());
    }
}
