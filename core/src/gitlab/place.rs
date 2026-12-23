//! Where a GitLab body was written. GitLab keeps an upload's address in a
//! body as a path (`/uploads/<secret>/<file>`) and reads it against the
//! project the request belongs to; so does this.
//!
//! FACT (gitlab.com, 2026-12-23): a public project's upload answers without
//! a sign-in at `<site>/-/project/<id>/uploads/<secret>/<file>`, and with
//! 404 at `<site>/<project path>/uploads/…`. So the first is the address
//! kept, whichever form the body has.

use serde_json::Value;

use super::valid_project_path;
use crate::reader::comment::{safe_link, Place, Placed};
use crate::reader::media::elsewhere::Upload;

/// A merge request's project, from the merge request's own JSON.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectPlace {
    /// Scheme, host and any folder GitLab is served from; no `/` at its end.
    site: String,
    /// `group/project`.
    path: String,
    id: u64,
}

impl ProjectPlace {
    /// `None` when the reply does not say all three: the project's number,
    /// its path, and a page address the two agree on.
    pub fn of(merge_request: &Value) -> Option<Self> {
        let text = |pointer: &str| merge_request.pointer(pointer)?.as_str();
        let id = merge_request.get("project_id")?.as_u64()?;
        let (path, _) = text("/references/full")?.rsplit_once('!')?;
        Self::new(id, path, text("/web_url")?)
    }

    /// The project `id` at `path`, by the page of one of its merge requests.
    pub fn new(id: u64, path: &str, web_url: &str) -> Option<Self> {
        let (page, _) = web_url.split_once("/-/merge_requests/")?;
        let site = page.strip_suffix(path)?.strip_suffix('/')?;
        let whole = safe_link(site).filter(|site| site.starts_with("https://"))?;
        (id > 0 && valid_project_path(path) && whole == site).then(|| ProjectPlace {
            site: whole,
            path: path.to_owned(),
            id,
        })
    }
}

impl Place for ProjectPlace {
    fn upload(&self, raw: &str) -> Option<Placed> {
        let raw = raw.trim();
        let raw = raw
            .strip_prefix('<')
            .and_then(|raw| raw.strip_suffix('>'))
            .unwrap_or(raw);
        let raw = raw.split(['?', '#']).next()?;
        let (below, whole) = match raw.strip_prefix(&self.site) {
            Some(below) => (below, true),
            None => (raw, false),
        };
        let own = |file: &str| {
            let (secret, name) = file.split_once('/')?;
            let upload = Upload::new(self.id, secret, name)?;
            Some(Placed {
                url: upload.address(&self.site),
                upload: Some(upload),
            })
        };
        if let Some(file) = below.strip_prefix("/uploads/").filter(|_| !whole) {
            return own(file);
        }
        if let Some(rest) = below.strip_prefix("/-/project/") {
            let (id, file) = rest.split_once("/uploads/")?;
            let id: u64 = id.parse().ok().filter(|_| !id.starts_with('+'))?;
            if id == self.id {
                return own(file);
            }
            // Another project's: a whole address, and nothing more.
            let (secret, name) = file.split_once('/')?;
            return Some(Placed {
                url: Upload::new(id, secret, name)?.address(&self.site),
                upload: None,
            });
        }
        let file = below
            .strip_prefix('/')?
            .strip_prefix(&self.path)?
            .strip_prefix("/uploads/")?;
        own(file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SECRET: &str = "0123456789abcdef0123456789abcdef";

    fn request(web_url: &str, full: &str) -> Value {
        json!({"iid": 7, "project_id": 42, "web_url": web_url, "references": {"full": full}})
    }

    fn place() -> ProjectPlace {
        ProjectPlace::of(&request(
            "https://gitlab.example/demo/atlas/-/merge_requests/7",
            "demo/atlas!7",
        ))
        .unwrap()
    }

    #[test]
    fn a_place_is_what_the_merge_request_says_of_its_project() {
        let place = place();
        assert_eq!(
            (place.site.as_str(), place.path.as_str(), place.id),
            ("https://gitlab.example", "demo/atlas", 42)
        );
        // Served from a folder.
        let folder = ProjectPlace::of(&request(
            "https://code.example/gitlab/demo/atlas/-/merge_requests/7",
            "demo/atlas!7",
        ));
        assert_eq!(folder.unwrap().site, "https://code.example/gitlab");
        for (web_url, full) in [
            (
                "http://gitlab.example/demo/atlas/-/merge_requests/7",
                "demo/atlas!7",
            ),
            (
                "https://gitlab.example/demo/other/-/merge_requests/7",
                "demo/atlas!7",
            ),
            (
                "https://u@gitlab.example/demo/atlas/-/merge_requests/7",
                "demo/atlas!7",
            ),
            (
                "https://gitlab.example/demo/atlas/-/merge_requests/7",
                "atlas",
            ),
            ("https://gitlab.example/demo/atlas/pull/7", "demo/atlas!7"),
        ] {
            assert_eq!(
                ProjectPlace::of(&request(web_url, full)),
                None,
                "{web_url} {full}"
            );
        }
        assert_eq!(ProjectPlace::of(&json!({"iid": 7})), None);
    }

    #[test]
    fn every_form_of_the_projects_own_upload_is_one_address() {
        let place = place();
        let whole = format!("https://gitlab.example/-/project/42/uploads/{SECRET}/map.png");
        for raw in [
            format!("/uploads/{SECRET}/map.png"),
            format!(" </uploads/{SECRET}/map.png> "),
            format!("/uploads/{SECRET}/map.png?width=200#top"),
            format!("/-/project/42/uploads/{SECRET}/map.png"),
            format!("/demo/atlas/uploads/{SECRET}/map.png"),
            format!("https://gitlab.example/demo/atlas/uploads/{SECRET}/map.png"),
            whole.clone(),
        ] {
            let placed = place.upload(&raw).expect(&raw);
            assert_eq!(placed.url, whole, "{raw}");
            assert_eq!(placed.upload, Upload::new(42, SECRET, "map.png"), "{raw}");
        }
    }

    #[test]
    fn another_projects_upload_is_an_address_and_never_the_projects_own() {
        let place = place();
        let other = format!("https://gitlab.example/-/project/7/uploads/{SECRET}/map.png");
        for raw in [
            format!("/-/project/7/uploads/{SECRET}/map.png"),
            other.clone(),
        ] {
            let placed = place.upload(&raw).unwrap();
            assert_eq!((placed.url, placed.upload), (other.clone(), None));
        }
        for raw in [
            format!("https://gitlab.example/uploads/{SECRET}/map.png"),
            format!("https://gitlab.example.evil/-/project/42/uploads/{SECRET}/map.png"),
            format!("//evil.example/uploads/{SECRET}/map.png"),
            format!("/demo/other/uploads/{SECRET}/map.png"),
            format!("/uploads/{SECRET}/../../../secret"),
            format!("/-/project/+42/uploads/{SECRET}/map.png"),
            "/uploads/0a1b2c/map.png".to_owned(),
            "docs/map.png".to_owned(),
            String::new(),
        ] {
            assert_eq!(place.upload(&raw), None, "{raw}");
        }
    }
}
