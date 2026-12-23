//! Pictures in a GitLab merge request's description: the project's own
//! uploads load by themselves, a private one through the provider's own
//! read, and every other host asks, GitHub included.

use super::*;
use prmarmot_core::github::{GhError, GithubTransport, Headers, TextBody};
use prmarmot_core::gitlab::GitlabProvider;

const HOST: &str = "gitlab.example";
const PUBLIC: &str = "0123456789abcdef0123456789abcdef";
const PRIVATE: &str = "fedcba9876543210fedcba9876543210";
const GONE: &str = "00000000000000000000000000000404";
const GITHUB: &str = "https://github.com/demo-labs/atlas/raw/main/docs/legend.png";

fn address(project: u64, secret: &str, name: &str) -> String {
    format!("https://{HOST}/-/project/{project}/uploads/{secret}/{name}")
}

/// One merge request, and one private file its API gives.
struct Project {
    body: String,
    file: Vec<u8>,
    reads: Mutex<Vec<String>>,
}

impl GithubTransport for Project {
    fn graphql(&self, _: &str, _: &[(&str, &str)]) -> Result<serde_json::Value, GhError> {
        Err(GhError::Network("offline".into()))
    }

    /// Nobody wrote anything yet: this scene is about the description.
    fn graphql_bounded(
        &self,
        query: &str,
        _: &[(&str, &str)],
        _: usize,
    ) -> Result<Option<serde_json::Value>, GhError> {
        assert!(query.contains("GitlabConversation"), "{query}");
        let none = serde_json::json!({"pageInfo": {"hasPreviousPage": false}, "edges": []});
        Ok(Some(serde_json::json!({"data": {"project": {
            "id": "gid://gitlab/Project/42",
            "fullPath": "demo-labs/atlas",
            "mergeRequest": {
                "webUrl": format!("https://{HOST}/demo-labs/atlas/-/merge_requests/284"),
                "approvedBy": {"nodes": []},
                "comments": none,
                "events": none,
            },
        }}})))
    }

    fn rest_text(
        &self,
        path: &str,
        _: &[(&str, &str)],
        _: &str,
        _: usize,
    ) -> Result<(TextBody, Headers), GhError> {
        assert!(path.ends_with("/merge_requests/284"), "{path}");
        let request = serde_json::json!({
            "iid": 284,
            "project_id": 42,
            "web_url": format!("https://{HOST}/demo-labs/atlas/-/merge_requests/284"),
            "references": {"full": "demo-labs/atlas!284"},
            "description": self.body,
        });
        Ok((TextBody::Complete(request.to_string()), Vec::new()))
    }

    fn rest_bytes(
        &self,
        path: &str,
        _: &str,
        _: usize,
        _: Duration,
    ) -> Result<Option<Vec<u8>>, GhError> {
        self.reads.lock().unwrap().push(path.to_owned());
        if path.contains(PRIVATE) {
            return Ok(Some(self.file.clone()));
        }
        Err(GhError::Http {
            status: 404,
            message: "not found".into(),
        })
    }
}

#[test]
fn a_gitlab_description_draws_its_own_uploads_and_asks_for_the_rest() {
    let body = format!(
        "## Offline maps\n\nThe library opens with no network.\n\n\
         ![Library after restart](/uploads/{PUBLIC}/library.png)\n\n\
         ![Trail map](/uploads/{PRIVATE}/trail%20map.png)\n\n\
         ![Legend]({GITHUB})\n\n\
         ![Route from another project](/-/project/7/uploads/{PUBLIC}/route.png)\n\n\
         ![Deleted capture](/uploads/{GONE}/old.png)\n\n\
         ![Offline run](/uploads/{PUBLIC}/run.mp4)\n"
    );
    let (library, trail) = (
        address(42, PUBLIC, "library.png"),
        address(42, PRIVATE, "trail%20map.png"),
    );
    let gone = address(42, GONE, "old.png");
    let Fetched::Loaded { bytes: file, .. } = picture(640, 260, [90, 170, 110]) else {
        unreachable!()
    };
    let project = Arc::new(Project {
        body,
        file,
        reads: Mutex::default(),
    });
    // Every address not named here answers 404, as a private project does.
    let mock = Mock::new(vec![
        (library.clone(), picture(800, 300, [72, 120, 200])),
        (GITHUB.to_owned(), picture(320, 120, [200, 110, 90])),
    ]);
    let mut board = open(Setup {
        theme: "light",
        width: 1120.,
        height: 1240.,
        fetcher: Some(mock.clone()),
        ..Setup::default()
    });
    board.cx.update(|cx| {
        board.state.update(cx, |state, _| {
            state.transport = Arc::new(GitlabProvider::new(project.clone()));
            let key = prmarmot_local::config::ProviderKind::Gitlab.state_host(HOST);
            state.reading = Some(prmarmot_local::reading_state::ReadingState::load(
                prmarmot_core::attention::SnapshotNamespace::new(key, "demo-user"),
                chrono::Utc::now(),
            ));
        })
    });
    board.select(284);
    let root = board.root.clone();
    board
        .cx
        .update_window(board.any, |_, window, cx| {
            root.update(cx, |app, cx| app.shots_open_overview(window, cx))
        })
        .expect("overview");
    let start = std::time::Instant::now();
    while !board.ready(&trail) && start.elapsed() < Duration::from_secs(10) {
        board.rest(Duration::from_millis(40));
    }
    board.settle_pictures();
    assert!(board.ready(&library) && board.ready(&trail));
    // Only the project's own files went anywhere, each to its own host.
    let host = Some(HOST.to_owned());
    let mut asked: Vec<String> = mock
        .seen()
        .into_iter()
        .map(|(url, accepted)| {
            assert_eq!(accepted, host, "{url}");
            url
        })
        .collect();
    asked.dedup();
    assert!(asked.contains(&library), "{asked:?}");
    assert!(
        asked
            .iter()
            .all(|url| [&library, &trail, &gone].contains(&url)),
        "{asked:?}"
    );
    let reads = project.reads.lock().unwrap().clone();
    assert!(
        reads.contains(&format!("projects/42/uploads/{PRIVATE}/trail%20map.png")),
        "{reads:?}"
    );
    assert!(!reads.iter().any(|path| path.contains("projects/7/")));
    let talk = board.conversation_settled();
    let empty = prmarmot_core::reader::copy::CONVERSATION_EMPTY;
    assert!(talk.iter().any(|line| line == empty), "{talk:?}");
    board.shoot("overview-pictures-gitlab");

    // Load image from github.com: that picture, by its own address.
    let media = board.media();
    board
        .cx
        .update(|cx| media.update(cx, |m, cx| m.accept(&plain(GITHUB), cx)));
    board.settle_pictures();
    assert!(board.ready(GITHUB));
    assert!(mock
        .seen()
        .contains(&(GITHUB.to_owned(), Some("github.com".to_owned()))));
    // One read for each file the API was asked for, and none for GitHub's.
    assert_eq!(project.reads.lock().unwrap().len(), reads.len());
    board.finish();
}
