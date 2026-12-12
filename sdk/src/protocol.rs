//! What Task Proxy sends to a plugin's exports, and what an action returns.
use crate::ui::{Choice, Node};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Asks for a page. `params` come from the page's address, as in `/plugin/jira/issue?key=PROJ-1`.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RenderRequest {
    pub page: String,
    #[serde(default)]
    pub params: Map<String, Value>,
}

/// An action from something the plugin drew: the action's id and params, the page it was on, and the values of
/// the form it submitted, if any.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ActionRequest {
    pub page: String,
    #[serde(default)]
    pub page_params: Map<String, Value>,
    pub action: String,
    #[serde(default)]
    pub params: Map<String, Value>,
    #[serde(default)]
    pub form: Map<String, Value>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BranchInfoRequest {
    pub branch: String,
}

/// Asks for notes about a file shown in the Git Controller (the `gitFileNotes` contribution, since spec 0.1.4).
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FileNotesRequest {
    /// The repo's folder relative to the project, `""` for the project's own.
    #[serde(default)]
    pub repo: String,
    #[serde(default)]
    pub branch: Option<String>,
    /// The file's path in the repo, with `/` between folders.
    pub path: String,
}

/// Asks a plugin to open a pull request from a repo's branch, as Git Across Repos does in each project it was given
/// (the `pullRequests` contribution, since spec 0.1.5). The call runs in that project, which may not be the one open:
/// `gitRemotes` and `currentBranch` answer for it, and `currentBranch` for the repo named here.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct OpenPullRequest {
    /// The repo's folder relative to the project, `""` for the project's own, as `gitRemotes` names it.
    #[serde(default)]
    pub repo: String,
    /// Its checked-out branch, the pull request's head.
    pub branch: String,
    /// The branch to merge into, or `None` for the repository's default.
    #[serde(default)]
    pub base: Option<String>,
    /// The title, or `""` for the plugin to choose one, as from a single commit's message.
    #[serde(default)]
    pub title: String,
    /// The description, markdown.
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub draft: bool,
}

/// The pull request [`OpenPullRequest`] opened, or the one already open for the branch.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct OpenedPull {
    /// Its number, such as `12`, or another id the service shows.
    pub number: String,
    pub title: String,
    /// Its web address, which Task Proxy offers to open in the browser.
    pub url: String,
    /// One was already open for the branch, so nothing was opened.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub existing: bool,
}

/// What [`crate::Plugin::create_release`] is asked (since spec 0.1.7): a release of a repo, with its tag and notes.
/// Host calls made for it answer for the project it's for.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CreateReleaseRequest {
    /// The repo's folder relative to the project, `""` for the project's own, as `gitRemotes` names it.
    #[serde(default)]
    pub repo: String,
    /// The tag, made by the service at `target` when the repository doesn't have it yet.
    pub tag: String,
    /// The release's name, or `""` for the tag.
    #[serde(default)]
    pub name: String,
    /// The notes, markdown.
    #[serde(default)]
    pub body: String,
    /// The branch or commit a new tag is made at, or `None` for the repository's default branch.
    #[serde(default)]
    pub target: Option<String>,
    /// Made as a draft, published on the service once checked, where it has drafts.
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub prerelease: bool,
}

/// The release [`CreateReleaseRequest`] made.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CreatedRelease {
    pub name: String,
    pub tag: String,
    /// Its web address, which Task Proxy offers to open in the browser.
    pub url: String,
    /// It was made as a draft.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub draft: bool,
}

/// What [`crate::Plugin::tickets`] is asked: the user's search, `""` for all of their open tickets.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TicketsRequest {
    #[serde(default)]
    pub search: String,
    /// Everyone's open tickets matching the search, not only the user's (a part's open tickets, say).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub everyone: bool,
}

/// A ticket a commit can be for (since spec 0.1.6).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Ticket {
    /// Its key, such as `PROJ-12`.
    pub key: String,
    pub title: String,
    /// Its web address.
    #[serde(default)]
    pub url: String,
    /// How a commit message names it, such as `PROJ-12` or `AB#12` (its key when empty).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reference: String,
}

/// A log the plugin reads from its service, for Task Proxy's Logs page (since spec 0.1.7): its id and name.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LogSourceInfo {
    pub id: String,
    pub name: String,
}

/// New lines of a log asked for (since spec 0.1.7): the log's id, and where the last answer left off (`""` the first
/// time, for its recent lines).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LogLinesRequest {
    pub source: String,
    #[serde(default)]
    pub cursor: String,
}

/// A log's lines since the cursor, oldest first, and the cursor to ask from next.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LogLines {
    pub lines: Vec<String>,
    pub cursor: String,
}

/// A comment for a ticket, which [`crate::Plugin::ticket_comment`] adds (since spec 0.1.7): markdown text.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TicketCommentRequest {
    pub key: String,
    pub text: String,
}

/// Time spent on a ticket, which [`crate::Plugin::ticket_time`] logs to it (since spec 0.1.6).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TicketTimeRequest {
    pub key: String,
    /// How long, in seconds (at least 60).
    pub seconds: u64,
    /// When the work started, in milliseconds since 1970.
    pub started: u64,
    /// What was done, or `""`.
    #[serde(default)]
    pub comment: String,
    /// Whether the time lowers the ticket's remaining estimate (spec 0.1.7; true when Task Proxy doesn't say).
    #[serde(default = "lowered", rename = "lowerRemaining")]
    pub lower_remaining: bool,
}

fn lowered() -> bool {
    true
}

/// A pushed commit made for a ticket, which [`crate::Plugin::ticket_commit`] notes on it (since spec 0.1.6).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TicketCommitRequest {
    /// The ticket's key.
    pub key: String,
    /// The repo's folder relative to the project, `""` for the project's own.
    #[serde(default)]
    pub repo: String,
    #[serde(default)]
    pub branch: String,
    /// The commit's id.
    pub commit: String,
    #[serde(default)]
    pub message: String,
    /// The commit's web address, when Task Proxy knows it from the repo's remote.
    #[serde(default)]
    pub url: Option<String>,
    /// Where to move the ticket once the commit is noted: one of [`crate::Plugin::ticket_moves`]' ids, if any.
    #[serde(default, rename = "moveTo", skip_serializing_if = "Option::is_none")]
    pub move_to: Option<String>,
}

/// What [`crate::Plugin::ticket_moves`] is asked: the ticket's key (since spec 0.1.6).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TicketMovesRequest {
    pub key: String,
}

/// A place a ticket can be moved now, such as a Jira transition or an Azure Boards state (since spec 0.1.6).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TicketMove {
    /// What [`TicketCommitRequest::move_to`] names it by.
    pub id: String,
    /// As people say it, such as `In Review`.
    pub name: String,
}

/// What an action does next. Leave everything empty to change nothing.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ActionResult {
    /// Replaces the page's content.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ui: Option<Node>,
    /// Opens another of the plugin's pages, or the same page with other params.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub navigate: Option<Navigate>,
    /// Draws the current page again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub refresh: bool,
    /// Shown briefly to the user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<Message>,
    /// Opens a dialog. Actions from inside it answer with `ui` to change what it shows, `refresh` to draw the page
    /// behind it again, and `close_dialog` to close it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dialog: Option<Dialog>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub close_dialog: bool,
    /// The choices for a `Select` node or a field's `suggest`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<Choice>>,
    /// Changes whether the page shown beside this one covers it, keeping the page that shows there. Since spec
    /// 0.1.4.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover: Option<bool>,
}

impl ActionResult {
    pub fn ui(node: Node) -> Self {
        ActionResult {
            ui: Some(node),
            ..Default::default()
        }
    }

    pub fn navigate(page: impl Into<String>, params: Map<String, Value>) -> Self {
        ActionResult {
            navigate: Some(Navigate {
                page: page.into(),
                params,
                side: false,
                cover: false,
            }),
            ..Default::default()
        }
    }

    pub fn refresh() -> Self {
        ActionResult {
            refresh: true,
            ..Default::default()
        }
    }

    pub fn dialog(title: impl Into<String>, ui: Node) -> Self {
        ActionResult {
            dialog: Some(Dialog {
                title: title.into(),
                ui,
            }),
            ..Default::default()
        }
    }

    pub fn options(options: Vec<Choice>) -> Self {
        ActionResult {
            options: Some(options),
            ..Default::default()
        }
    }

    /// Also draws the page behind a dialog again.
    pub fn and_refresh(mut self) -> Self {
        self.refresh = true;
        self
    }

    /// Also closes the dialog the action came from.
    pub fn and_close(mut self) -> Self {
        self.close_dialog = true;
        self
    }

    /// Opens the page navigated to beside the current one, in a split the user resizes. Since spec 0.1.4: older
    /// hosts open it in place of the current page.
    pub fn beside(mut self) -> Self {
        if let Some(navigate) = self.navigate.as_mut() {
            navigate.side = true;
        }
        self
    }

    /// Whether a page beside another covers it at any width, with a button on each to switch between them, as in a
    /// narrow window. On a result that navigates beside, it is how that page opens. On any other result, it changes
    /// the page already beside. Since spec 0.1.4: hosts that support `side` but not this show both side by side.
    pub fn cover(mut self, cover: bool) -> Self {
        match self.navigate.as_mut() {
            Some(navigate) => navigate.cover = cover,
            None => self.cover = Some(cover),
        }
        self
    }

    pub fn with_message(mut self, text: impl Into<String>, theme: &str) -> Self {
        self.message = Some(Message {
            text: text.into(),
            theme: theme.to_string(),
        });
        self
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Dialog {
    pub title: String,
    pub ui: Node,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Navigate {
    pub page: String,
    #[serde(default)]
    pub params: Map<String, Value>,
    /// Opens the page beside the current one. Since spec 0.1.4.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub side: bool,
    /// With `side`, the page covers the current one at any width, with a button on each to switch between them.
    /// Since spec 0.1.4.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cover: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    pub text: String,
    /// info, success, warning, or danger.
    pub theme: String,
}

/// Asks for the plugin's notifications, which Task Proxy shows in its Alerts panel.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct NotificationsRequest {}

/// One notification. Task Proxy keeps it in the Alerts panel until the plugin stops listing it, or the user closes
/// it, which calls the plugin's `notification_read` with its `id`.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Notification {
    /// Unique among the plugin's notifications, and the same each time it is listed.
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// info, success, warning, or danger.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub theme: String,
    /// When it happened, as Jira or the plugin writes it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub time: String,
    /// Each place in `title` or `text` where this text appears becomes a link to one of the plugin's pages.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<NotificationLink>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct NotificationLink {
    pub text: String,
    pub page: String,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub params: Map<String, Value>,
}

/// The user closed a notification.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct NotificationReadRequest {
    pub id: String,
}

/// Something Task Proxy does itself when the user clicks a button that names it. A plugin cannot run these on
/// its own, so it cannot change the user's repo or open pages without a click that says so.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "type")]
pub enum HostAction {
    /// Creates a branch from the current one in the open project's selected repo and switches to it. Needs the
    /// `createBranch` git permission.
    #[serde(rename = "git.createBranch")]
    GitCreateBranch { name: String },
    /// Opens an https address in the user's browser.
    #[serde(rename = "openUrl")]
    OpenUrl { url: String },
    /// Copies text to the clipboard.
    #[serde(rename = "copy")]
    Copy { text: String },
    /// Opens the plugin's settings in Task Proxy, where the user enters the variables it declares.
    #[serde(rename = "openSettings")]
    OpenSettings,
    /// Shows or hides the `Panel` with this key, on the page or in its dialog.
    #[serde(rename = "toggle")]
    Toggle { key: String },
    /// Adds a line to the commit message being written for the selected repo, such as `Fixes #12`, unless it is
    /// already there. Since spec 0.1.4, with the `commitMessage` git permission.
    #[serde(rename = "git.commitMessage")]
    GitCommitMessage { text: String },
    /// Starts the timer in Task Proxy's header on one of the plugin's tickets, logged to it through `ticket_time` when
    /// stopped. Since spec 0.1.7, for a plugin contributing `tickets`.
    #[serde(rename = "timer.start")]
    TimerStart { key: String, title: String },
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn requests_read_what_task_proxy_sends() {
        let request: ActionRequest = serde_json::from_value(json!({
            "page": "issue", "pageParams": { "key": "P-1" }, "action": "comment",
            "params": { "key": "P-1" }, "form": { "body": "Looks good" }
        }))
        .unwrap();
        assert_eq!(request.page_params["key"], "P-1");
        assert_eq!(request.form["body"], "Looks good");
        let request: RenderRequest = serde_json::from_value(json!({ "page": "issues" })).unwrap();
        assert!(request.params.is_empty());
    }

    #[test]
    fn empty_results_send_nothing_extra() {
        assert_eq!(
            serde_json::to_value(ActionResult::default()).unwrap(),
            json!({})
        );
        assert_eq!(
            serde_json::to_value(ActionResult::refresh().with_message("Saved", "success")).unwrap(),
            json!({ "refresh": true, "message": { "text": "Saved", "theme": "success" } })
        );
    }

    #[test]
    fn host_actions_are_tagged_by_type() {
        assert_eq!(
            serde_json::to_value(HostAction::GitCreateBranch {
                name: "P-1-fix".into()
            })
            .unwrap(),
            json!({ "type": "git.createBranch", "name": "P-1-fix" })
        );
        assert_eq!(
            serde_json::to_value(HostAction::GitCommitMessage {
                text: "Fixes #12".into()
            })
            .unwrap(),
            json!({ "type": "git.commitMessage", "text": "Fixes #12" })
        );
    }
}
