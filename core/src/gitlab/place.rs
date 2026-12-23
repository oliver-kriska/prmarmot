//! Where a GitLab body was written. GitLab keeps an upload's address in a
//! body as a path (`/uploads/<secret>/<file>`) and reads it against the
//! project the request belongs to; so does this.
//!
//! FACT (gitlab.com, 2026-12-23): a public project's upload answers without
//! a sign-in at `<site>/-/project/<id>/uploads/<secret>/<file>`, and with
//! 404 at `<site>/<project path>/uploads/…`. So the first is the address
//! kept, whichever form the body has.
//!
//! It also reads what GitLab's own Markdown writes short: `#3`, `!12` and
//! `group/project!12`, `@name`, a link to a file of the repository, and an
//! image's `{width=…}`. GitLab links a name only when it exists; nothing is
//! asked here, so one that does not exist opens GitLab's "not found".

use serde_json::Value;

use super::valid_project_path;
use crate::reader::comment::{safe_link, ImageSize, Place, Placed, Reference};
use crate::reader::media;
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
        let raw = unbracketed(raw).split(['?', '#']).next()?;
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

    /// A file of the repository, on the default branch as GitLab links it:
    /// `HEAD` names that branch without asking for it, and GitLab turns a
    /// folder's `blob` page into its `tree` one. An anchor, a path from the
    /// site's root and one that climbs (`..`) stay words.
    fn link(&self, raw: &str) -> Option<String> {
        let raw = unbracketed(raw);
        let raw = raw.strip_prefix("./").unwrap_or(raw);
        let file = raw.split(['?', '#']).next()?;
        let first = file.split('/').next()?;
        if first.is_empty()
            || first.contains(':')
            || file.contains('\\')
            || file.split('/').any(|part| part == "..")
        {
            return None;
        }
        Some(format!("{}/{}/-/blob/HEAD/{raw}", self.site, self.path))
    }

    fn reference(&self, before: &str, text: &str) -> Option<Reference> {
        let mut chars = text.chars();
        let mark = chars.next()?;
        let rest = chars.as_str();
        if mark == '@' {
            let joined = |c: char| c.is_alphanumeric() || matches!(c, '_' | '/');
            if before.ends_with(joined) {
                return None;
            }
            let name = rest.get(..run(rest.chars()))?;
            let name = name.trim_end_matches(['.', '-', '/']);
            // `@all` is everyone in the project, not an account.
            if name == "all" || !name.split('/').all(path_part) {
                return None;
            }
            return Some(Reference {
                before: 0,
                shown: 1 + name.len(),
                len: 1 + name.len(),
                url: format!("{}/{name}", self.site),
            });
        }
        let kind = match mark {
            '#' => "issues",
            '!' => "merge_requests",
            _ => return None,
        };
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        let (number, after) = rest.split_at_checked(digits)?;
        let number: u32 = number.parse().ok()?;
        if number == 0 || number > MAX_NUMBER || rest.starts_with('0') {
            return None;
        }
        let word = |text: &str| {
            text.chars()
                .next()
                .is_some_and(|c| c.is_alphanumeric() || c == '_')
        };
        // `#3+` and `#3+s` ask GitLab to write the title out.
        let suffix = ["+s", "+"]
            .into_iter()
            .find(|suffix| after.strip_prefix(suffix).is_some_and(|rest| !word(rest)))
            .map_or(0, str::len);
        if suffix == 0 && word(after) {
            return None;
        }
        let start = before.len().checked_sub(run(before.chars().rev()))?;
        let named = before.get(start..)?;
        let path = if named.is_empty() {
            // `&#39;` is a character, and `é#3` a word.
            if before.ends_with(|c: char| c.is_alphanumeric() || c == '&') {
                return None;
            }
            self.path.as_str()
        } else {
            if !valid_project_path(named) || !named.split('/').all(path_part) {
                return None;
            }
            named
        };
        Some(Reference {
            before: named.len(),
            shown: 1 + digits,
            len: 1 + digits + suffix,
            url: format!("{}/{path}/-/{kind}/{number}", self.site),
        })
    }

    /// `{width=375 height=600}`, `{width=60%}`: whole pixels are a size, and
    /// anything else is only not shown.
    fn image_size(&self, text: &str) -> Option<ImageSize> {
        let inner = text.strip_prefix('{')?;
        let end = inner.bytes().take(MAX_SIZE_BYTES).position(|b| b == b'}')?;
        let (mut width, mut height, mut sized) = (None, None, false);
        for part in inner.get(..end)?.split_ascii_whitespace() {
            let (name, value) = part.split_once('=')?;
            let value = media::side(value.trim_matches(['"', '\'']));
            match name {
                "width" => width = value,
                "height" => height = value,
                _ => return None,
            }
            sized = true;
        }
        sized.then_some(ImageSize {
            width,
            height,
            len: end + 2,
        })
    }
}

/// GitLab's largest number of an issue or a merge request.
const MAX_NUMBER: u32 = i32::MAX as u32;
/// The longest path read before a mark or after an `@`, GitLab's own limit.
const MAX_PATH_BYTES: usize = 255;
/// The longest `{…}` read after an image.
const MAX_SIZE_BYTES: usize = 128;

// The iPad links this file, though nothing there calls it: a slice or an
// `unwrap` that can panic would leave the file's path, and the forge's name in
// it, in the app (`scripts/check-ios-strings.sh`). Hence `get` and `?` above.

/// How many of `chars` in a row a path can have, at most
/// [`MAX_PATH_BYTES`]: all of them are one byte.
fn run(chars: impl Iterator<Item = char>) -> usize {
    chars
        .take(MAX_PATH_BYTES)
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '/'))
        .count()
}

/// One part of a group's, a project's or an account's path.
fn path_part(part: &str) -> bool {
    part.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_') && !part.ends_with(['.', '-'])
}

fn unbracketed(raw: &str) -> &str {
    let raw = raw.trim();
    raw.strip_prefix('<')
        .and_then(|raw| raw.strip_suffix('>'))
        .unwrap_or(raw)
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

    /// The links of one paragraph, as "words -> address", and all its words.
    fn read(body: &str) -> (Vec<String>, String) {
        use crate::reader::comment::{parse_at, plain_text, Block, Inline};
        let blocks = parse_at(body, false, &place());
        let [Block::Paragraph(inlines)] = blocks.as_slice() else {
            panic!("{blocks:?}");
        };
        let links = inlines
            .iter()
            .filter_map(|inline| match inline {
                Inline::Link { label, url } => match label.as_slice() {
                    [Inline::Text(words)] => Some(format!(
                        "{words} -> {}",
                        url.strip_prefix("https://gitlab.example/").unwrap_or(url)
                    )),
                    _ => panic!("{label:?}"),
                },
                _ => None,
            })
            .collect();
        (links, plain_text(&blocks))
    }

    #[test]
    fn numbers_and_names_are_links() {
        let (links, words) = read(
            "Closes #3, !12 and (#4+), see other/deep/trail!5+s; thanks @ana, @demo/crew. And @bo.",
        );
        assert_eq!(
            links,
            [
                "#3 -> demo/atlas/-/issues/3",
                "!12 -> demo/atlas/-/merge_requests/12",
                "#4 -> demo/atlas/-/issues/4",
                "other/deep/trail!5 -> other/deep/trail/-/merge_requests/5",
                "@ana -> ana",
                "@demo/crew -> demo/crew",
                "@bo -> bo",
            ]
        );
        assert_eq!(
            words.trim(),
            "Closes #3, !12 and (#4), see other/deep/trail!5; thanks @ana, @demo/crew. And @bo."
        );
    }

    #[test]
    fn what_gitlab_reads_as_words_stays_words() {
        for body in [
            "`#3` and `@ana`",
            "\\#3 and \\@ana",
            "x#3 and é#3 and #3a and #3_b",
            "#0 and #03 and #2147483648 and # 3 and #",
            "ana@example.com and @ and @- and @all",
            "PKCS#12 and /etc/x#3 and a//b#3",
            "Wait! 12 more",
        ] {
            assert_eq!(read(body).0, Vec::<String>::new(), "{body}");
        }
    }

    #[test]
    fn a_links_own_words_hold_no_second_link() {
        assert_eq!(
            read("[see #3 by @ana](https://example.com/a#3)").0,
            ["see #3 by @ana -> https://example.com/a#3"]
        );
        assert_eq!(
            read("https://example.com/a#3").0,
            ["https://example.com/a#3 -> https://example.com/a#3"]
        );
    }

    #[test]
    fn a_relative_link_opens_the_file_on_the_default_branch() {
        assert_eq!(
            read("[Guide](docs/guide.md#start) [Code](./src) [Top](<README.md>)").0,
            [
                "Guide -> demo/atlas/-/blob/HEAD/docs/guide.md#start",
                "Code -> demo/atlas/-/blob/HEAD/src",
                "Top -> demo/atlas/-/blob/HEAD/README.md",
            ]
        );
        for raw in [
            "#start",
            "/demo/other",
            "//evil.example/x",
            "../secret",
            "docs/../../x",
            "javascript:alert(1)",
            "docs\\x",
            "",
        ] {
            assert_eq!(place().link(raw), None, "{raw}");
        }
    }

    #[test]
    fn an_images_size_is_read_and_never_shown() {
        use crate::reader::comment::{parse_at, Block};
        for (size, width, height) in [
            ("{width=375 height=600}", Some(375), Some(600)),
            ("{width=\"200px\"}", Some(200), None),
            ("{width=60%}", None, None),
        ] {
            let body = format!("![Map](/uploads/{SECRET}/map.png){size}");
            let blocks = parse_at(&body, false, &place());
            let [Block::Media { media, .. }] = blocks.as_slice() else {
                panic!("{blocks:?}");
            };
            assert_eq!((media.width, media.height), (width, height), "{size}");
        }
        for text in ["{note}", "{}", "{width=60%", " {width=60%}", "{class=x}"] {
            assert_eq!(place().image_size(text), None, "{text}");
        }
        assert_eq!(
            place().image_size(&format!("{{width={}}}", "9".repeat(200))),
            None
        );
    }
}
