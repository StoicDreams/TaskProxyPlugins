//! Images in markdown, such as a screenshot pasted into an issue. GitLab keeps them as the project's uploads, which a
//! private project shows only to a signed-in request, so the plugin downloads them through Task Proxy and sends them
//! as data URIs, which are all Task Proxy will show.
use crate::client::{GitLab, Project, on_server, server};
use std::collections::BTreeMap;
use taskproxy_plugin_sdk::host_supports;
use taskproxy_plugin_sdk::ui::Node;

/// At most this many images are downloaded for one piece of markdown.
const MAX_IMAGES: usize = 8;
/// Larger images are left out (as base64, about 3 MB of picture).
const MOST_BASE64: usize = 4 * 1024 * 1024;

/// The type Task Proxy draws for an image's file name, by its extension. `None` for one it doesn't draw, such as SVG.
fn image_type(target: &str) -> Option<&'static str> {
    let name = target
        .split(['?', '#'])
        .next()
        .unwrap_or(target)
        .to_lowercase();
    let extension = name.rsplit_once('.')?.1.to_string();
    Some(match extension.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "avif" => "image/avif",
        _ => return None,
    })
}

/// Where each `![alt](target)` in the markdown names its image: the byte range of `target`, before any title.
pub fn targets(markdown: &str) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(at) = markdown[from..].find("![") {
        let start = from + at + 2;
        let Some(close) = markdown[start..].find("](").map(|i| start + i) else {
            break;
        };
        if markdown[start..close].contains('\n') {
            from = start;
            continue;
        }
        let target_start = close + 2;
        let Some(end) = markdown[target_start..].find(')').map(|i| target_start + i) else {
            break;
        };
        let inside = &markdown[target_start..end];
        let target_end = target_start + inside.find(char::is_whitespace).unwrap_or(inside.len());
        if target_end > target_start && !inside.contains('\n') {
            found.push((target_start, target_end));
        }
        from = end;
    }
    found
}

/// The address an image is downloaded from: the project's uploads through the API (`/uploads/<secret>/<file>`, or a
/// gitlab.com address of one), another gitlab.com address as it is, and `None` for any other host, which the token
/// is never sent to.
pub fn address(project: &Project, target: &str) -> Option<String> {
    let upload = if target.starts_with("/uploads/") {
        target.strip_prefix("/uploads/")
    } else if on_server(target) {
        target.split_once("/uploads/").map(|(_, rest)| rest)
    } else {
        None
    };
    match upload {
        Some(rest) if rest.contains('/') => Some(project.api(&format!("uploads/{rest}"))),
        Some(_) => None,
        None if on_server(target) => Some(target.to_string()),
        None if target.starts_with('/') && !target.starts_with("//") => {
            Some(format!("{}{target}", server()))
        }
        None => None,
    }
}

/// Markdown with its images downloaded as data URIs, named `image-1` and on. Images that can't be read are left as
/// they are, so the rest still shows.
pub fn markdown(gl: &GitLab, project: &Project, text: &str) -> Node {
    let mut images = BTreeMap::new();
    let found = targets(text);
    // (Task Proxy before spec 0.1.3 sends files as text, which would break them)
    if found.is_empty() || !host_supports(gl.host, "0.1.3") {
        return taskproxy_plugin_sdk::ui::markdown(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for (start, end) in found {
        out.push_str(&text[last..start]);
        last = end;
        let target = &text[start..end];
        let data = (images.len() < MAX_IMAGES)
            .then(|| Some((image_type(target)?, address(project, target)?)))
            .flatten()
            .and_then(|(kind, url)| gl.get_base64(url).ok().map(|body| (kind, body)))
            .filter(|(_, body)| !body.is_empty() && body.len() <= MOST_BASE64);
        match data {
            Some((kind, body)) => {
                let name = format!("image-{}", images.len() + 1);
                images.insert(name.clone(), format!("data:{kind};base64,{}", body.trim()));
                out.push_str(&name);
            }
            None => out.push_str(target),
        }
    }
    out.push_str(&text[last..]);
    Node::Markdown {
        text: out,
        images,
        toggle: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::FakeHost;
    use taskproxy_plugin_sdk::json;

    #[test]
    fn image_targets_are_found_without_their_titles() {
        let text = "See ![shot](/uploads/abc/shot.png \"title\") and [a link](x) and ![b](https://gitlab.com/x.gif)";
        let found: Vec<&str> = targets(text)
            .into_iter()
            .map(|(s, e)| &text[s..e])
            .collect();
        assert_eq!(found, ["/uploads/abc/shot.png", "https://gitlab.com/x.gif"]);
        assert!(targets("![broken\nalt](x.png)").is_empty());
    }

    #[test]
    fn images_come_from_the_projects_uploads_and_never_another_host() {
        let project = Project {
            path: String::from("acme/shop"),
        };
        assert_eq!(
            address(&project, "/uploads/abc123/shot.png").as_deref(),
            Some("https://gitlab.com/api/v4/projects/acme%2Fshop/uploads/abc123/shot.png")
        );
        assert_eq!(
            address(
                &project,
                "https://gitlab.com/acme/shop/uploads/abc123/shot.png"
            )
            .as_deref(),
            Some("https://gitlab.com/api/v4/projects/acme%2Fshop/uploads/abc123/shot.png")
        );
        assert_eq!(
            address(&project, "https://gitlab.com/acme/shop/-/raw/main/logo.png").as_deref(),
            Some("https://gitlab.com/acme/shop/-/raw/main/logo.png")
        );
        assert_eq!(address(&project, "https://example.com/shot.png"), None);
        assert_eq!(address(&project, "//example.com/shot.png"), None);
        assert_eq!(image_type("/uploads/a/Shot.PNG?x=1"), Some("image/png"));
        assert_eq!(image_type("/uploads/a/drawing.svg"), None);
    }

    /// An issue's screenshot shows as a data URI fetched as base64; one from another host stays as written, unasked.
    #[test]
    fn images_are_downloaded_as_data_uris() {
        let host = FakeHost::connected();
        host.answer("GET", "uploads/abc/shot.png", 200, json!("iVBORw0K"));
        let gl = GitLab::connect(&host).unwrap().unwrap();
        let project = gl.project().unwrap();
        let node = markdown(
            &gl,
            &project,
            "Broken:\n\n![shot](/uploads/abc/shot.png)\n![far](https://example.com/far.png)",
        );
        let Node::Markdown { text, images, .. } = node else {
            panic!("markdown")
        };
        assert_eq!(
            text,
            "Broken:\n\n![shot](image-1)\n![far](https://example.com/far.png)"
        );
        assert_eq!(images["image-1"], "data:image/png;base64,iVBORw0K");
        let sent = host.sent.borrow();
        assert_eq!(sent.len(), 1, "only GitLab's image was asked for");
        assert_eq!(sent[0].encoding.as_deref(), Some("base64"));
    }

    /// A Task Proxy that would send the file as text gets the markdown without asking for images.
    #[test]
    fn older_hosts_get_no_images() {
        let mut host = FakeHost::connected();
        host.spec = None;
        let gl = GitLab::connect(&host).unwrap().unwrap();
        let project = gl.project().unwrap();
        assert!(
            matches!(markdown(&gl, &project, "![shot](/uploads/abc/shot.png)"), Node::Markdown { ref images, .. } if images.is_empty())
        );
        assert!(host.sent.borrow().is_empty());
    }
}
