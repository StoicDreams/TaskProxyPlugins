//! What Task Proxy does for a plugin. Each call is one JSON request through the `taskproxy_host` import,
//! answered with `{"ok": ...}` or `{"error": "..."}`, so new calls never need a new import.
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// An HTTPS request. Task Proxy only sends it to a host the manifest lists in `permissions.hosts`.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HttpRequest {
    pub method: String,
    pub url: String,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    /// The body as text, usually JSON.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    /// `base64` answers with the body's bytes as base64, for images and other files that are not text. Since
    /// spec 0.1.3: older hosts answer with text, which corrupts them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoding: Option<String>,
    /// `follow` follows a `GET`'s redirects, sending the headers only to the host named here. Since spec 0.1.4:
    /// older hosts answer with the redirect itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redirect: Option<String>,
}

impl HttpRequest {
    pub fn new(method: &str, url: impl Into<String>) -> Self {
        HttpRequest {
            method: method.to_string(),
            url: url.into(),
            ..Default::default()
        }
    }

    pub fn header(mut self, name: &str, value: impl Into<String>) -> Self {
        self.headers.insert(name.to_string(), value.into());
        self
    }

    /// Asks for the response body as base64, for a file that is not text.
    pub fn base64(mut self) -> Self {
        self.encoding = Some("base64".into());
        self
    }

    /// Follows the redirects of a `GET`, as to a download's stored address. Since spec 0.1.4.
    pub fn follow_redirects(mut self) -> Self {
        self.redirect = Some("follow".into());
        self
    }

    /// Sends a JSON body, with its content type.
    pub fn json(mut self, body: &Value) -> Self {
        self.headers
            .insert("Content-Type".into(), "application/json".into());
        self.body = Some(body.to_string());
        self
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HttpResponse {
    pub status: u16,
    #[serde(default)]
    pub body: String,
}

impl HttpResponse {
    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }

    pub fn json(&self) -> Result<Value> {
        if self.body.trim().is_empty() {
            return Ok(Value::Null);
        }
        Ok(serde_json::from_str(&self.body)?)
    }
}

/// What `Host::host_info` reports. Since spec 0.1.1.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HostInfo {
    /// Task Proxy's version, such as `0.1.122`.
    pub app: String,
    /// The plugin spec version Task Proxy runs this plugin with: the newest both support.
    pub spec: String,
    /// The operating system: `linux`, `macos`, or `windows`.
    pub platform: String,
}

impl HostInfo {
    /// Whether the host runs at least this spec version on the same line, as `0.1.2`.
    pub fn supports(&self, version: &str) -> bool {
        spec_at_least(&self.spec, version)
    }
}

fn spec_parts(version: &str) -> Option<(u32, u32, u32)> {
    let mut parts = version
        .trim()
        .split('.')
        .map(|part| part.parse::<u32>().ok());
    let found = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(found)
}

/// Whether `have` is `want` or a later patch of the same spec line.
pub(crate) fn spec_at_least(have: &str, want: &str) -> bool {
    match (spec_parts(have), spec_parts(want)) {
        (Some(have), Some(want)) => have.0 == want.0 && have.1 == want.1 && have.2 >= want.2,
        _ => false,
    }
}

/// Whether the host supports this spec version, for drawing a newer node only where it is known. A host that
/// cannot say, such as Task Proxy 0.1.121 and earlier, runs spec 0.1.0.
pub fn host_supports(host: &dyn Host, version: &str) -> bool {
    match host.host_info() {
        Ok(info) => info.supports(version),
        Err(_) => spec_at_least("0.1.0", version),
    }
}

/// One of the open project's repos, as `Host::git_remotes` lists them. Since spec 0.1.4.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GitRepo {
    /// The repo's folder relative to the project, `""` for the project's own.
    pub repo: String,
    /// It is the repo selected in the Git Controller.
    #[serde(default)]
    pub selected: bool,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub remotes: Vec<GitRemote>,
}

/// A repo's remote, its URL without a user name or password.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GitRemote {
    pub name: String,
    pub url: String,
}

/// Everything a plugin can ask of Task Proxy.
pub trait Host {
    /// A variable the manifest declares, from the page, then the project, then global scope.
    fn var(&self, key: &str) -> Result<Option<String>>;
    /// A value from the plugin's own storage in the project the call runs in, which Task Proxy keeps encrypted with
    /// the rest of its data. Another project's storage is never seen.
    fn store_get(&self, key: &str) -> Result<Option<Value>>;
    /// Saves a value in the plugin's own storage, or removes it with `None`.
    fn store_set(&self, key: &str, value: Option<Value>) -> Result<()>;
    /// A file under `.taskproxy/plugins/<plugin id>/` in the open project. `None` when it does not exist.
    fn project_file_read(&self, path: &str) -> Result<Option<String>>;
    /// Writes a file under `.taskproxy/plugins/<plugin id>/` in the open project, so it is shared through git.
    fn project_file_write(&self, path: &str, text: &str) -> Result<()>;
    /// The branch checked out in the open project's selected repo.
    fn current_branch(&self) -> Result<Option<String>>;
    /// Milliseconds since the Unix epoch. WebAssembly has no clock of its own.
    fn now_ms(&self) -> Result<u64>;
    /// Sends an HTTPS request to a host the manifest allows.
    fn http(&self, request: &HttpRequest) -> Result<HttpResponse>;
    /// Task Proxy's version, the spec version it runs the plugin with, and the platform. Since spec 0.1.1: Task
    /// Proxy 0.1.121 and earlier answer with an error, which means spec 0.1.0.
    fn host_info(&self) -> Result<HostInfo> {
        Err(Error::new("This host does not report its details."))
    }
    /// The open project's repos and their remotes. Since spec 0.1.4, with the `remotes` git permission.
    fn git_remotes(&self) -> Result<Vec<GitRepo>> {
        Err(Error::new(
            "This version of Task Proxy can't list the project's repos. Update Task Proxy.",
        ))
    }
    /// Asks the AI model the user chose for plugins to follow `instructions` with `text`, and answers what it
    /// wrote, a draft to show the user. Since spec 0.1.4, with the `ai` permission.
    fn ai_write(&self, _instructions: &str, _text: &str) -> Result<String> {
        Err(Error::new(
            "This version of Task Proxy can't write with AI for plugins. Update Task Proxy.",
        ))
    }
}

/// The requests a plugin sends through the `taskproxy_host` import, by `op`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum HostRequest {
    Var {
        key: String,
    },
    StoreGet {
        key: String,
    },
    StoreSet {
        key: String,
        value: Option<Value>,
    },
    ProjectFileRead {
        path: String,
    },
    ProjectFileWrite {
        path: String,
        text: String,
    },
    CurrentBranch,
    Now,
    Http {
        request: HttpRequest,
    },
    /// Since spec 0.1.1.
    HostInfo,
    /// Since spec 0.1.4.
    GitRemotes,
    /// Since spec 0.1.4.
    AiWrite {
        instructions: String,
        text: String,
    },
}

/// Turns a host's `{"ok": ...}` or `{"error": "..."}` answer into a result.
pub fn read_answer<T: serde::de::DeserializeOwned>(answer: &[u8]) -> Result<T> {
    let mut value: Value = serde_json::from_slice(answer)?;
    if let Some(error) = value.get("error") {
        return Err(Error(
            error
                .as_str()
                .unwrap_or("Task Proxy refused the request.")
                .to_string(),
        ));
    }
    Ok(serde_json::from_value(
        value.get_mut("ok").map(Value::take).unwrap_or(Value::Null),
    )?)
}

/// The real host, inside Task Proxy.
#[cfg(target_arch = "wasm32")]
pub struct TaskProxy;

#[cfg(target_arch = "wasm32")]
#[link(wasm_import_module = "extism:host/user")]
unsafe extern "C" {
    fn taskproxy_host(request: u64) -> u64;
}

#[cfg(target_arch = "wasm32")]
impl TaskProxy {
    fn call<T: serde::de::DeserializeOwned>(&self, request: HostRequest) -> Result<T> {
        use extism_pdk::Memory;
        let input = Memory::from_bytes(serde_json::to_vec(&request)?)
            .map_err(|err| Error(err.to_string()))?;
        let offset = unsafe { taskproxy_host(input.offset()) };
        input.free();
        let output =
            Memory::find(offset).ok_or_else(|| Error::new("Task Proxy did not answer."))?;
        let answer = output.to_vec();
        output.free();
        read_answer(&answer)
    }
}

#[cfg(target_arch = "wasm32")]
impl Host for TaskProxy {
    fn var(&self, key: &str) -> Result<Option<String>> {
        self.call(HostRequest::Var { key: key.into() })
    }
    fn store_get(&self, key: &str) -> Result<Option<Value>> {
        self.call(HostRequest::StoreGet { key: key.into() })
    }
    fn store_set(&self, key: &str, value: Option<Value>) -> Result<()> {
        self.call::<Value>(HostRequest::StoreSet {
            key: key.into(),
            value,
        })
        .map(|_| ())
    }
    fn project_file_read(&self, path: &str) -> Result<Option<String>> {
        self.call(HostRequest::ProjectFileRead { path: path.into() })
    }
    fn project_file_write(&self, path: &str, text: &str) -> Result<()> {
        self.call::<Value>(HostRequest::ProjectFileWrite {
            path: path.into(),
            text: text.into(),
        })
        .map(|_| ())
    }
    fn current_branch(&self) -> Result<Option<String>> {
        self.call(HostRequest::CurrentBranch)
    }
    fn now_ms(&self) -> Result<u64> {
        self.call(HostRequest::Now)
    }
    fn http(&self, request: &HttpRequest) -> Result<HttpResponse> {
        self.call(HostRequest::Http {
            request: request.clone(),
        })
    }
    fn host_info(&self) -> Result<HostInfo> {
        self.call(HostRequest::HostInfo)
    }
    fn git_remotes(&self) -> Result<Vec<GitRepo>> {
        self.call(HostRequest::GitRemotes)
    }
    fn ai_write(&self, instructions: &str, text: &str) -> Result<String> {
        self.call(HostRequest::AiWrite {
            instructions: instructions.into(),
            text: text.into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn host_requests_are_tagged_by_op() {
        assert_eq!(
            serde_json::to_value(HostRequest::Var {
                key: "jira_site".into()
            })
            .unwrap(),
            json!({ "op": "var", "key": "jira_site" })
        );
        assert_eq!(
            serde_json::to_value(HostRequest::CurrentBranch).unwrap(),
            json!({ "op": "currentBranch" })
        );
        assert_eq!(
            serde_json::to_value(HostRequest::HostInfo).unwrap(),
            json!({ "op": "hostInfo" })
        );
        assert_eq!(
            serde_json::to_value(HostRequest::GitRemotes).unwrap(),
            json!({ "op": "gitRemotes" })
        );
        assert_eq!(
            serde_json::to_value(HostRequest::AiWrite {
                instructions: "Describe it".into(),
                text: "diff".into()
            })
            .unwrap(),
            json!({ "op": "aiWrite", "instructions": "Describe it", "text": "diff" })
        );
        assert_eq!(
            serde_json::to_value(
                HttpRequest::new("GET", "https://api.github.com/logs").follow_redirects()
            )
            .unwrap()["redirect"],
            "follow"
        );
        let http = HostRequest::Http {
            request: HttpRequest::new("POST", "https://x.atlassian.net/a").json(&json!({ "a": 1 })),
        };
        assert_eq!(
            serde_json::to_value(http).unwrap(),
            json!({ "op": "http", "request": {
                "method": "POST", "url": "https://x.atlassian.net/a",
                "headers": { "Content-Type": "application/json" }, "body": "{\"a\":1}"
            } })
        );
    }

    #[test]
    fn spec_versions_compare_within_a_line() {
        let info = |spec: &str| HostInfo {
            spec: spec.into(),
            ..Default::default()
        };
        assert!(info("0.1.2").supports("0.1.2"));
        assert!(info("0.1.3").supports("0.1.0"));
        assert!(!info("0.1.1").supports("0.1.2"));
        assert!(!info("0.2.5").supports("0.1.0"));
        assert!(!info("0.1").supports("0.1.0"));
    }

    #[test]
    fn answers_become_results() {
        assert_eq!(
            read_answer::<Option<String>>(br#"{"ok":"main"}"#),
            Ok(Some("main".into()))
        );
        assert_eq!(read_answer::<Option<String>>(br#"{"ok":null}"#), Ok(None));
        assert_eq!(
            read_answer::<Option<String>>(br#"{"error":"jira_token is not declared"}"#),
            Err(Error::new("jira_token is not declared"))
        );
    }
}
