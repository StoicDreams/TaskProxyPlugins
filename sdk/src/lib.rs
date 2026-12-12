//! Everything a Rust plugin for Task Proxy needs.
//!
//! A plugin implements [`Plugin`] and exports it with [`export_plugin!`]. Task Proxy calls its functions:
//!
//! - `render` draws a page, returning a [`ui::Node`] tree that Task Proxy turns into its own components.
//! - `action` answers a button, link, or form the plugin drew.
//! - `branch_info` returns a small card about a git branch for the Git Controller, when the plugin's manifest
//!   contributes `gitBranchInfo`.
//! - The others, such as `notifications`, `open_pull`, and `tickets`, are each for a contribution the manifest
//!   names, and have defaults in [`Plugin`] for a plugin that doesn't make it.
//!
//! A plugin reaches nothing on its own. Variables, its own storage, project files, the current branch, the clock,
//! and HTTP all go through [`Host`], and Task Proxy refuses anything the plugin's `plugin.json` did not declare.
//! Every call is JSON, so the protocol in [`protocol`] is the whole contract, and plugins can be written in any
//! language with an Extism PDK.
//!
//! Unit tests build natively and pass their own [`Host`], so plugin logic can be tested without WebAssembly.

pub mod host;
pub mod protocol;
pub mod ui;

pub use host::{GitRemote, GitRepo, Host, HostInfo, HttpRequest, HttpResponse, host_supports};
pub use protocol::{
    ActionRequest, ActionResult, BranchInfoRequest, CreateReleaseRequest, CreatedRelease, Dialog,
    FileNotesRequest, HostAction, LogLines, LogLinesRequest, LogSourceInfo, Message, Navigate,
    Notification, NotificationLink, NotificationReadRequest, NotificationsRequest, OpenPullRequest,
    OpenedPull, RenderRequest, Ticket, TicketCommentRequest, TicketCommitRequest, TicketMove,
    TicketMovesRequest, TicketTimeRequest, TicketsRequest,
};
pub use serde_json::{self, Map, Value, json};

/// The newest plugin spec version this SDK speaks. A manifest lists the spec versions a plugin supports as `spec`,
/// each the lowest patch of its line the plugin needs, which is often lower than this. See `spec/` in this repo.
pub const SPEC_VERSION: &str = "0.1.7";

/// What a manifest names as `apiVersion` while it supports spec line 0.1, for Task Proxy 0.1.121 and earlier,
/// which read no `spec`.
pub const API_VERSION: u32 = 1;

/// An error a plugin returns. Task Proxy shows the message to the user.
#[derive(Debug, Clone, PartialEq)]
pub struct Error(pub String);

impl Error {
    pub fn new(message: impl Into<String>) -> Self {
        Error(message.into())
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

impl From<serde_json::Error> for Error {
    fn from(err: serde_json::Error) -> Self {
        Error(format!("Invalid JSON: {}", err))
    }
}

impl From<String> for Error {
    fn from(message: String) -> Self {
        Error(message)
    }
}

impl From<&str> for Error {
    fn from(message: &str) -> Self {
        Error(message.to_string())
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// A Task Proxy plugin.
pub trait Plugin {
    /// Draws one of the pages the manifest lists.
    fn render(&self, host: &dyn Host, request: RenderRequest) -> Result<ui::Node>;

    /// Answers an action from something the plugin drew.
    fn action(&self, host: &dyn Host, request: ActionRequest) -> Result<ActionResult>;

    /// A card about a git branch, for the Git Controller. `None` when the plugin has nothing to say about it.
    fn branch_info(
        &self,
        _host: &dyn Host,
        _request: BranchInfoRequest,
    ) -> Result<Option<ui::Node>> {
        Ok(None)
    }

    /// The notifications to show in Task Proxy's Alerts panel, when the manifest contributes `notifications`.
    /// Task Proxy asks every few minutes, and removes those no longer listed.
    fn notifications(
        &self,
        _host: &dyn Host,
        _request: NotificationsRequest,
    ) -> Result<Vec<Notification>> {
        Ok(Vec::new())
    }

    /// Notes about a file beside its diff in the Git Controller, when the manifest contributes `gitFileNotes`
    /// (since spec 0.1.4). `None` when the plugin has nothing to say about it. Actions from them come to
    /// [`Plugin::action`] with the page `gitFileNotes`.
    fn file_notes(&self, _host: &dyn Host, _request: FileNotesRequest) -> Result<Option<ui::Node>> {
        Ok(None)
    }

    /// Opens a pull request from a repo's branch, when the manifest contributes `pullRequests` (since spec 0.1.5).
    /// Answers the one already open for the branch, with `existing`, rather than opening another. An error is a
    /// sentence the user can act on, such as that the branch isn't pushed yet.
    fn open_pull(&self, _host: &dyn Host, _request: OpenPullRequest) -> Result<OpenedPull> {
        Err(Error::new("This plugin doesn't open pull requests."))
    }

    /// Makes a release of a repo with its notes, when the manifest contributes `releases` (since spec 0.1.7). An error
    /// is a sentence the user can act on, such as that the tag is taken.
    fn create_release(
        &self,
        _host: &dyn Host,
        _request: CreateReleaseRequest,
    ) -> Result<CreatedRelease> {
        Err(Error::new("This plugin doesn't make releases."))
    }

    /// The user's open tickets matching a search, for linking a commit to, when the manifest contributes `tickets`
    /// (since spec 0.1.6). Up to 50.
    fn tickets(&self, _host: &dyn Host, _request: TicketsRequest) -> Result<Vec<Ticket>> {
        Ok(Vec::new())
    }

    /// Notes a pushed commit made for a ticket on it, when the manifest contributes `tickets` (since spec 0.1.6).
    fn ticket_commit(&self, _host: &dyn Host, _request: TicketCommitRequest) -> Result<()> {
        Err(Error::new("This plugin doesn't link commits to tickets."))
    }

    /// Where a ticket can be moved now, for moving it once a commit made for it is pushed, when the manifest
    /// contributes `tickets` (since spec 0.1.6). None by default.
    fn ticket_moves(
        &self,
        _host: &dyn Host,
        _request: TicketMovesRequest,
    ) -> Result<Vec<TicketMove>> {
        Ok(Vec::new())
    }

    /// Logs time spent on a ticket, when the manifest contributes `tickets` (since spec 0.1.6).
    fn ticket_time(&self, _host: &dyn Host, _request: TicketTimeRequest) -> Result<()> {
        Err(Error::new("This plugin doesn't log time to tickets."))
    }

    /// Adds a comment to a ticket, as one of Task Proxy's agents asks with the user's leave, when the manifest
    /// contributes `tickets` (since spec 0.1.7).
    fn ticket_comment(&self, _host: &dyn Host, _request: TicketCommentRequest) -> Result<()> {
        Err(Error::new("This plugin doesn't comment on tickets."))
    }

    /// The logs the plugin reads from its service, for the Logs page, when the manifest contributes `logSources` (since
    /// spec 0.1.7).
    fn log_sources(&self, _host: &dyn Host) -> Result<Vec<LogSourceInfo>> {
        Ok(Vec::new())
    }

    /// A log's new lines since the cursor (its recent ones for `""`), when the manifest contributes `logSources`.
    fn log_lines(&self, _host: &dyn Host, _request: LogLinesRequest) -> Result<LogLines> {
        Err(Error::new("This plugin doesn't read logs."))
    }

    /// The user closed a notification in the Alerts panel, so it should be marked read.
    fn notification_read(&self, _host: &dyn Host, _request: NotificationReadRequest) -> Result<()> {
        Ok(())
    }
}

/// A result as an export answers it, written straight from the value: a page with a long log or pictures in it is
/// large, and a call has only so much memory, so it is not copied into a JSON value first.
#[derive(serde::Serialize)]
struct Answered<'a, T> {
    ok: &'a T,
}

/// What every export returns: `{"ok": ...}` or `{"error": "..."}`.
pub fn envelope<T: serde::Serialize>(result: Result<T>) -> Vec<u8> {
    let failed = |message: &str| {
        serde_json::to_vec(&json!({ "error": message }))
            .unwrap_or_else(|_| br#"{"error":"Could not encode the result."}"#.to_vec())
    };
    match result {
        Ok(value) => match serde_json::to_vec(&Answered { ok: &value }) {
            Ok(answer) => answer,
            Err(err) => failed(&Error::from(err).0),
        },
        Err(err) => failed(&err.0),
    }
}

/// Reads an export's JSON input, runs it, and wraps the answer in an [`envelope`].
pub fn run_export<I, O>(input: &[u8], call: impl FnOnce(I) -> Result<O>) -> Vec<u8>
where
    I: serde::de::DeserializeOwned,
    O: serde::Serialize,
{
    envelope(
        serde_json::from_slice::<I>(input)
            .map_err(Error::from)
            .and_then(call),
    )
}

#[doc(hidden)]
#[cfg(target_arch = "wasm32")]
pub use extism_pdk as __pdk;

/// Exports a [`Plugin`] for Task Proxy. Pass an expression that builds it, as in `export_plugin!(Jira)`.
#[macro_export]
macro_rules! export_plugin {
    ($plugin:expr) => {
        #[cfg(target_arch = "wasm32")]
        mod __taskproxy_exports {
            use super::*;
            use $crate::Plugin as _;

            fn respond(output: Vec<u8>) -> i32 {
                match $crate::__pdk::Memory::from_bytes(output) {
                    Ok(memory) => {
                        memory.set_output();
                        0
                    }
                    Err(_) => 1,
                }
            }

            #[unsafe(no_mangle)]
            pub extern "C" fn render() -> i32 {
                let input = $crate::__pdk::input_bytes();
                respond($crate::run_export(&input, |request| {
                    ($plugin).render(&$crate::host::TaskProxy, request)
                }))
            }

            #[unsafe(no_mangle)]
            pub extern "C" fn action() -> i32 {
                let input = $crate::__pdk::input_bytes();
                respond($crate::run_export(&input, |request| {
                    ($plugin).action(&$crate::host::TaskProxy, request)
                }))
            }

            #[unsafe(no_mangle)]
            pub extern "C" fn branch_info() -> i32 {
                let input = $crate::__pdk::input_bytes();
                respond($crate::run_export(&input, |request| {
                    ($plugin).branch_info(&$crate::host::TaskProxy, request)
                }))
            }

            #[unsafe(no_mangle)]
            pub extern "C" fn notifications() -> i32 {
                let input = $crate::__pdk::input_bytes();
                respond($crate::run_export(&input, |request| {
                    ($plugin).notifications(&$crate::host::TaskProxy, request)
                }))
            }

            #[unsafe(no_mangle)]
            pub extern "C" fn file_notes() -> i32 {
                let input = $crate::__pdk::input_bytes();
                respond($crate::run_export(&input, |request| {
                    ($plugin).file_notes(&$crate::host::TaskProxy, request)
                }))
            }

            #[unsafe(no_mangle)]
            pub extern "C" fn open_pull() -> i32 {
                let input = $crate::__pdk::input_bytes();
                respond($crate::run_export(&input, |request| {
                    ($plugin).open_pull(&$crate::host::TaskProxy, request)
                }))
            }

            #[unsafe(no_mangle)]
            pub extern "C" fn create_release() -> i32 {
                let input = $crate::__pdk::input_bytes();
                respond($crate::run_export(&input, |request| {
                    ($plugin).create_release(&$crate::host::TaskProxy, request)
                }))
            }

            #[unsafe(no_mangle)]
            pub extern "C" fn tickets() -> i32 {
                let input = $crate::__pdk::input_bytes();
                respond($crate::run_export(&input, |request| {
                    ($plugin).tickets(&$crate::host::TaskProxy, request)
                }))
            }

            #[unsafe(no_mangle)]
            pub extern "C" fn ticket_commit() -> i32 {
                let input = $crate::__pdk::input_bytes();
                respond($crate::run_export(&input, |request| {
                    ($plugin).ticket_commit(&$crate::host::TaskProxy, request)
                }))
            }

            #[unsafe(no_mangle)]
            pub extern "C" fn ticket_moves() -> i32 {
                let input = $crate::__pdk::input_bytes();
                respond($crate::run_export(&input, |request| {
                    ($plugin).ticket_moves(&$crate::host::TaskProxy, request)
                }))
            }

            #[unsafe(no_mangle)]
            pub extern "C" fn ticket_time() -> i32 {
                let input = $crate::__pdk::input_bytes();
                respond($crate::run_export(&input, |request| {
                    ($plugin).ticket_time(&$crate::host::TaskProxy, request)
                }))
            }

            #[unsafe(no_mangle)]
            pub extern "C" fn ticket_comment() -> i32 {
                let input = $crate::__pdk::input_bytes();
                respond($crate::run_export(&input, |request| {
                    ($plugin).ticket_comment(&$crate::host::TaskProxy, request)
                }))
            }

            #[unsafe(no_mangle)]
            pub extern "C" fn log_sources() -> i32 {
                respond($crate::envelope(
                    ($plugin).log_sources(&$crate::host::TaskProxy),
                ))
            }

            #[unsafe(no_mangle)]
            pub extern "C" fn log_lines() -> i32 {
                let input = $crate::__pdk::input_bytes();
                respond($crate::run_export(&input, |request| {
                    ($plugin).log_lines(&$crate::host::TaskProxy, request)
                }))
            }

            #[unsafe(no_mangle)]
            pub extern "C" fn notification_read() -> i32 {
                let input = $crate::__pdk::input_bytes();
                respond($crate::run_export(&input, |request| {
                    ($plugin).notification_read(&$crate::host::TaskProxy, request)
                }))
            }
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The SDK speaks the newest patch the spec's own list of changes names.
    #[test]
    fn the_sdk_speaks_the_specs_newest_patch() {
        let spec = include_str!("../../spec/0.1.md");
        let changes = spec
            .split("## Changes in line")
            .nth(1)
            .expect("the spec lists its changes");
        let newest = changes
            .lines()
            .find_map(|line| line.strip_prefix("- **"))
            .and_then(|line| line.split([' ', ':', '*']).next())
            .expect("the newest patch comes first");
        assert_eq!(newest, SPEC_VERSION);
    }

    /// A value that can't be written as JSON is answered as an error, not as half an answer.
    #[test]
    fn a_result_that_cant_be_encoded_is_an_error() {
        let keyed: std::collections::BTreeMap<(u8, u8), u8> = [((1, 2), 3)].into();
        let answer: Value = serde_json::from_slice(&envelope(Ok(keyed))).unwrap();
        assert!(
            answer["error"].as_str().is_some() && answer.get("ok").is_none(),
            "{}",
            answer
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&envelope(Ok(()))).unwrap(),
            json!({ "ok": null })
        );
    }

    #[test]
    fn exports_answer_with_an_envelope() {
        let ok = run_export(
            br#"{"page":"home","params":{}}"#,
            |request: RenderRequest| Ok(ui::text(request.page)),
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&ok).unwrap(),
            json!({ "ok": { "type": "text", "text": "home" } })
        );
        let failed = run_export(b"{}", |_: RenderRequest| Ok(ui::text("unreachable")));
        let failed: Value = serde_json::from_slice(&failed).unwrap();
        assert!(
            failed["error"].as_str().unwrap().contains("Invalid JSON"),
            "{}",
            failed
        );
        let refused = run_export(br#"{"page":"x"}"#, |_: RenderRequest| -> Result<ui::Node> {
            Err(Error::new("No such page"))
        });
        assert_eq!(
            serde_json::from_slice::<Value>(&refused).unwrap(),
            json!({ "error": "No such page" })
        );
    }
}
