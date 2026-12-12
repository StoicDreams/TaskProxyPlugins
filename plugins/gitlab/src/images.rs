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
/// At most this many images are asked for in one call, across a page's description and every comment, so a page
/// with pictures in a hundred comments doesn't wait on a download for each.
pub const CALL_IMAGES: usize = 24;
/// What one call keeps of images in all (as base64), which leaves the page room in the memory a call has.
pub const CALL_BASE64: usize = 12 * 1024 * 1024;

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

/// Where each `![alt](target)` in the markdown names its image: the byte range of `target`, before any title. An
/// image is written on one line, so each line is read on its own, once: text that opens images without end is not
/// read again from each of them.
pub fn targets(markdown: &str) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    let mut line_start = 0;
    for line in markdown.split_inclusive('\n') {
        let mut from = 0;
        while let Some(at) = line[from..].find("![") {
            let start = from + at + 2;
            let Some(close) = line[start..].find("](").map(|i| start + i) else {
                break;
            };
            let target_start = close + 2;
            let Some(end) = line[target_start..].find(')').map(|i| target_start + i) else {
                break;
            };
            let inside = &line[target_start..end];
            let target_end =
                target_start + inside.find(char::is_whitespace).unwrap_or(inside.len());
            if target_end > target_start {
                found.push((line_start + target_start, line_start + target_end));
            }
            from = end;
        }
        line_start += line.len();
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

/// Markdown with its images downloaded as data URIs, named `image-1` and on. Images that can't be read, and those
/// past what one call downloads, are left as they are, so the rest still shows.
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
        let data = (images.len() < MAX_IMAGES && gl.images_left.get() > 0)
            .then(|| Some((image_type(target)?, address(project, target)?)))
            .flatten()
            .and_then(|(kind, url)| {
                // (One that can't be read counts too, so a page naming images without end stops asking)
                gl.images_left.set(gl.images_left.get() - 1);
                gl.get_base64(url).ok().map(|body| (kind, body))
            })
            .filter(|(_, body)| {
                !body.is_empty() && body.len() <= MOST_BASE64.min(gl.image_room.get())
            });
        match data {
            Some((kind, body)) => {
                gl.image_room.set(gl.image_room.get() - body.len());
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

    /// A megabyte that opens an image on every line and closes it only at its end is read once, not once from each
    /// line, and the images in it are still found where they are.
    #[test]
    fn text_that_opens_images_without_end_is_read_once() {
        let mut text = "![\n".repeat(350_000);
        let first = text.len() + "![a](".len();
        text.push_str("![a](/uploads/abc/a.png) ![b](/uploads/abc/b.png \"title\")\n");
        text.push_str(&"![".repeat(350_000));
        text.push_str("](/uploads/abc/c.png)");
        let found: Vec<&str> = targets(&text)
            .into_iter()
            .map(|(s, e)| &text[s..e])
            .collect();
        assert_eq!(
            found,
            [
                "/uploads/abc/a.png",
                "/uploads/abc/b.png",
                "/uploads/abc/c.png"
            ]
        );
        assert_eq!(targets(&text)[0].0, first);
        assert!(targets("![a](b\nc.png)").is_empty());
        assert!(targets("![a]()").is_empty());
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

    /// A page's comments name more images than one call downloads: the first are shown, the rest stay as written,
    /// and GitLab isn't asked for them.
    #[test]
    fn a_page_downloads_a_fixed_number_of_images_in_all() {
        let host = FakeHost::connected();
        host.answer("GET", "uploads/abc/shot.png", 200, json!("iVBORw0K"));
        host.answer("GET", "uploads/abc/gone.png", 404, json!({}));
        let gl = GitLab::connect(&host).unwrap().unwrap();
        let project = gl.project().unwrap();
        let shown = |text: &str| match markdown(&gl, &project, text) {
            Node::Markdown { images, .. } => images.len(),
            _ => panic!("markdown"),
        };
        // (Ones that can't be read count as asked for)
        assert_eq!(
            shown("![a](/uploads/abc/gone.png) ![b](/uploads/abc/gone.png)"),
            0
        );
        let mut drawn = 0;
        for _ in 0..CALL_IMAGES * 2 {
            drawn += shown("Same here ![shot](/uploads/abc/shot.png)");
        }
        assert_eq!(drawn, CALL_IMAGES - 2);
        assert_eq!(host.sent.borrow().len(), CALL_IMAGES);
        // The next call starts with its own.
        let gl = GitLab::connect(&host).unwrap().unwrap();
        assert_eq!(
            match markdown(&gl, &project, "![shot](/uploads/abc/shot.png)") {
                Node::Markdown { images, .. } => images.len(),
                _ => panic!("markdown"),
            },
            1
        );
    }

    /// Images are kept only while one call has room for them in all.
    #[test]
    fn a_page_keeps_images_only_while_it_has_room_for_them() {
        let host = FakeHost::connected();
        host.answer("GET", "uploads/abc/shot.png", 200, json!("iVBORw0K"));
        let gl = GitLab::connect(&host).unwrap().unwrap();
        let project = gl.project().unwrap();
        gl.image_room.set(10);
        let text = "![a](/uploads/abc/shot.png) ![b](/uploads/abc/shot.png)";
        let Node::Markdown {
            text: out, images, ..
        } = markdown(&gl, &project, text)
        else {
            panic!("markdown")
        };
        assert_eq!(images.len(), 1);
        assert_eq!(out, "![a](image-1) ![b](/uploads/abc/shot.png)");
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
