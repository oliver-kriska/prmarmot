//! Reader sentences both front ends would share (spec §5, owner C). Each is
//! data the front end places; none names a product or provider.

pub const LOADING: &str = "Loading changes…";
pub const COULD_NOT_LOAD: &str = "Couldn’t load changes.";
pub const TIMED_OUT: &str = "The request timed out. Try again in a moment.";
pub const NO_ACCESS: &str = "This sign-in can’t read changes for this repository.";
/// [`NO_ACCESS`] on GitLab, whose unit is a project.
#[cfg(feature = "providers")]
const NO_ACCESS_PROJECT: &str = "This sign-in can’t read changes for this project.";
/// GitLab has not finished preparing the merge request's changes; the
/// failed body's Try again (or the toolbar's Reload changes) asks again.
#[cfg(feature = "providers")]
pub const GITLAB_PREPARING: &str =
    "GitLab is still preparing these changes. Try again in a moment.";
pub const NO_FILE_CHANGES: &str = "No file changes in this comparison.";
pub const TOO_LARGE_ALL: &str = "These changes are too large to load here.";
pub const TOO_LARGE_REST: &str = "The remaining changes are too large to load here.";
pub const NEXT_PAGE_FAILED: &str =
    "Couldn’t load the next files. The files already loaded are still here.";
pub const PARTIAL_PATCH: &str = "Only part of this file’s changes is available.";
pub const UNSUPPORTED_PATCH: &str = "This file’s changes can’t be displayed here.";
pub const CHANGED_WHILE_LOADING: &str = "The comparison changed while loading.";
/// Not in the spec (§5): files paged by number whose head couldn’t be re-read.
pub const UNVERIFIED_REVISION: &str = "Couldn’t confirm these files are from one revision.";
/// Change stepping wrapped forward past the last change (R16).
pub const FIRST_CHANGE: &str = "First change";
/// Change stepping wrapped back past the first change (R16).
pub const LAST_CHANGE: &str = "Last change";
/// Not in the spec (§5): a change step that could not move, with one
/// change in view or none.
pub const NO_OTHER_CHANGE: &str = "No other change";
pub const NO_MATCHES: &str = "No matches in loaded changes.";
/// Not in the spec (§5): a query past `MAX_FIND_QUERY_BYTES`.
pub const QUERY_TOO_LONG: &str = "This search is too long.";

/// "Match 3 of 41"
pub fn match_of(at: usize, count: usize) -> String {
    format!("Match {at} of {count}")
}

/// "41 matches", before the first step chooses one.
pub fn match_count(count: usize) -> String {
    if count == 1 {
        "1 match".into()
    } else {
        format!("{count} matches")
    }
}

/// "First 1000 matches in loaded changes shown" — the search stopped at its
/// cap; like every Find result it names its scope (R19).
pub fn first_matches_shown(count: usize) -> String {
    format!("First {count} matches in loaded changes shown")
}

/// "This pull request changed. You’re reading 1a2b3c4."
pub fn changed_reading(noun: &str, rev: &str) -> String {
    format!("This {noun} changed. You\u{2019}re reading {rev}.")
}

/// Resume (spec §5, R38-R42).
pub fn resumed_at_line(path: &str, line: u32) -> String {
    format!("Resumed at {path}:{line}.")
}

pub fn resumed_at_file(path: &str) -> String {
    format!("Resumed at {path}.")
}

pub const NEW_SINCE_VISIT: &str = "New since last thread visit";
pub const NEW_REPLY_SINCE_VISIT: &str = "New reply since last thread visit";

pub const RESUMED_AT_THREAD: &str = "Resumed at your thread.";

pub fn changed_since_you_stopped(noun: &str) -> String {
    format!("This {noun} changed since you stopped.")
}

pub fn now_targets(noun: &str, branch: &str) -> String {
    format!("This {noun} now targets {branch}.")
}

pub fn resume_nearby(path: &str) -> String {
    format!("Your line is no longer in the diff. Showing a nearby change in {path}.")
}

pub const RESUME_FILE_CHANGED: &str = "This file changed. Showing the start of its diff.";
pub const RESUME_FILE_GONE: &str = "Your previous file is no longer in this diff.";

pub fn load_to_return_to(line: u32) -> String {
    format!("Load this file to return to line {line}.")
}

pub const RESUME_FILE_NOT_YET: &str = "Your file isn\u{2019}t in the changes loaded so far.";
pub const THREAD_NOT_YET: &str = "Your saved thread isn\u{2019}t in the threads loaded so far.";
pub const THREAD_GONE: &str = "Your saved thread is no longer available here.";

/// "12 files loaded so far." / "1 file loaded so far."
pub fn files_loaded(count: usize) -> String {
    let noun = if count == 1 { "file" } else { "files" };
    format!("{count} {noun} loaded so far.")
}

/// "Only the first 3000 files are available here." `limit` is the count
/// that actually stopped the list.
pub fn source_cap(limit: usize) -> String {
    format!("Only the first {limit} files are available here.")
}

/// "Loading files in batches. 200 of 571 files loaded."
pub fn batches_loaded(loaded: usize, total: usize) -> String {
    format!("Loading files in batches. {loaded} of {total} files loaded.")
}

/// "This pull request couldn’t be found with this sign-in." `noun` is the
/// provider's word for the request.
pub fn not_found(noun: &str) -> String {
    format!("This {noun} couldn’t be found with this sign-in.")
}

/// The sentence for a failed open, from the transport's error.
pub fn failure(error: &crate::github::diff::ReaderError, noun: &str) -> String {
    use crate::github::diff::ReaderError;
    use crate::github::GhError;
    match error {
        ReaderError::TooLarge => TOO_LARGE_ALL.to_owned(),
        ReaderError::Changed => CHANGED_WHILE_LOADING.to_owned(),
        ReaderError::Gh(GhError::Timeout(_)) => TIMED_OUT.to_owned(),
        ReaderError::Gh(GhError::Http { status: 404, .. })
        | ReaderError::Gh(GhError::PullRequestNotFound(_)) => not_found(noun),
        ReaderError::Gh(GhError::Http { status: 403, .. }) => NO_ACCESS.to_owned(),
        _ => COULD_NOT_LOAD.to_owned(),
    }
}

/// [`failure`] in the provider's words: on GitLab a denied read names the
/// project; every other sentence is [`failure`]'s, with the provider's noun.
pub fn failure_for(
    error: &crate::github::diff::ReaderError,
    noun: crate::provider::RequestNoun,
) -> String {
    #[cfg(feature = "providers")]
    if noun == crate::provider::RequestNoun::Merge {
        use crate::github::diff::ReaderError;
        use crate::github::GhError;
        match error {
            ReaderError::Gh(GhError::Http { status: 403, .. }) => {
                return NO_ACCESS_PROJECT.to_owned();
            }
            ReaderError::Gh(GhError::Parse(message))
                if message == crate::gitlab::reader::NOT_READY =>
            {
                return GITLAB_PREPARING.to_owned();
            }
            _ => {}
        }
    }
    failure(error, noun.long())
}

/// Whether a failed open is about what this sign-in may read (spec §5 row
/// C: denied or not found), so the page offers Check sign-in rather than
/// Try again. Never read as "deleted".
pub fn about_sign_in(error: &crate::github::diff::ReaderError) -> bool {
    use crate::github::diff::ReaderError;
    use crate::github::GhError;
    matches!(
        error,
        ReaderError::Gh(
            GhError::NotAuthenticated
                | GhError::GitlabNotAuthenticated
                | GhError::GlabNotAuthenticated(_)
                | GhError::PullRequestNotFound(_)
                | GhError::Http {
                    status: 401 | 403 | 404,
                    ..
                }
        )
    )
}

/// Whether asking again could succeed (R34: retry only when actionable). A
/// refusal for size would be refused again; the browser is the way on
/// (§7, N10).
pub fn retry_helps(error: &crate::github::diff::ReaderError) -> bool {
    !matches!(error, crate::github::diff::ReaderError::TooLarge)
}

/// The Check sign-in action's label (spec §5).
pub const CHECK_SIGN_IN: &str = "Check sign-in";

// Review threads (spec §5, T rows).
pub const LOADING_THREADS: &str = "Loading review threads…";
pub const LOADING_REPLIES: &str = "Loading replies…";
pub const THREADS_FAILED: &str = "Couldn’t load review threads.";
pub const REPLIES_FAILED: &str = "Couldn’t load replies.";
pub const THREADS_DENIED: &str = "This sign-in can’t read review threads.";
pub const NO_UNRESOLVED: &str = "No unresolved review threads.";
pub const NO_THREADS: &str = "No review threads.";
pub const NO_YOUR_TURN: &str = "No threads marked ‘Your turn’.";
pub const NO_YOUR_TURN_SHOWN: &str = "No threads marked ‘Your turn’ in the threads shown.";
pub const NO_MATCHING_THREADS: &str = "No matching threads loaded yet.";
pub const MORE_THREADS: &str = "More threads are available.";
/// GitHub answered the last page only in part: the list is not all of them.
pub const PARTIAL_THREADS: &str = "Some review threads couldn\u{2019}t be loaded.";
pub const MORE_REPLIES: &str = "More replies are available.";
/// The Threads list's and a card's actions (the desktop's labels).
pub const LOAD_MORE_THREADS: &str = "Load more threads";
pub const LOAD_MORE_REPLIES: &str = "Load more replies";
pub const TRY_AGAIN: &str = "Try again";
pub const OPEN_IN_BROWSER: &str = "Open in browser";
pub const PART_OF_COMMENT: &str = "Only part of this comment is shown.";
/// A suggested-change block's label, and its words when it removes lines
/// (spec §5: an empty replacement needs words).
pub const SUGGESTED_CHANGE: &str = "Suggested change";
pub const REMOVE_THESE_LINES: &str = "Remove these lines";
/// A details block's summary when it gives none, as a browser shows it,
/// and its open/close control's tooltip.
pub const DETAILS: &str = "Details";
pub const SHOW_DETAILS: &str = "Show details";
pub const HIDE_DETAILS: &str = "Hide details";
/// Under a table cut at its bounds: how much more it has.
pub fn table_more(rows: usize, columns: usize) -> Option<String> {
    let count =
        |n: usize, one: &str, many: &str| format!("{n} more {}", if n == 1 { one } else { many });
    match (rows, columns) {
        (0, 0) => None,
        (r, 0) => Some(format!("{} not shown", count(r, "row", "rows"))),
        (0, c) => Some(format!("{} not shown", count(c, "column", "columns"))),
        (r, c) => Some(format!(
            "{} and {} not shown",
            count(r, "row", "rows"),
            count(c, "column", "columns")
        )),
    }
}

/// An alert's kind, drawn in bold over its quote (`> [!NOTE]`).
pub const ALERT_NOTE: &str = "Note";
pub const ALERT_TIP: &str = "Tip";
pub const ALERT_IMPORTANT: &str = "Important";
pub const ALERT_WARNING: &str = "Warning";
pub const ALERT_CAUTION: &str = "Caution";

/// A thread card's accessible name: what it is, its state, whose turn,
/// where, and who started it.
pub fn thread_name(status: &str, turn: Option<&str>, location: &str, author: &str) -> String {
    let mut parts = vec!["Review thread", status];
    parts.extend(turn);
    parts.push(location);
    parts.push(author);
    parts.join(". ")
}

/// A comment's accessible name.
pub fn comment_name(author: &str, time: &str) -> String {
    format!("Comment from {author}, {time}")
}

/// Said after a paragraph that holds links, so a listener knows where a
/// click would go before making it.
pub fn links_description(urls: &[&str]) -> String {
    format!("Links open in the browser: {}", urls.join(", "))
}

/// An external image waits to be asked for: loading it shows the reader's
/// address to `host`.
pub fn load_image_from(host: &str) -> String {
    format!("Load image from {host}")
}

/// An image slot while its picture is fetched and decoded.
pub const IMAGE_LOADING: &str = "Loading image…";

/// An image slot whose picture did not load; [`TRY_AGAIN`] beside it when
/// a retry may help, the provider's Open on … when it will not.
pub const IMAGE_FAILED: &str = "Couldn’t load image";

/// An image slot whose picture is past the size the reader decodes; Open
/// on … beside it, never a retry.
pub const IMAGE_TOO_LARGE: &str = "Image too large to preview";

/// Said under "Load image from HOST": what loading it tells that site.
pub const LOAD_IMAGE_DISCLOSURE: &str = "Loading this image shares your IP address with that site.";

/// An SVG image, kept as words: its alt text and why.
pub fn svg_unavailable(alt: &str) -> String {
    let alt = alt.trim();
    if alt.is_empty() {
        "SVG preview unavailable".to_owned()
    } else {
        format!("{alt} (SVG preview unavailable)")
    }
}

pub const VIDEO_LOADING: &str = "Loading video details…";

/// Unknown fields are omitted, including the duration of WebM uploads.
pub fn video_details(video: super::media::video::Video) -> String {
    use super::media::video::Format;
    let mut parts = vec![match video.format {
        Format::Mp4 => "MP4",
        Format::Mov => "MOV",
        Format::WebM => "WebM",
    }
    .to_owned()];
    if let Some(seconds) = video.seconds {
        parts.push(format!("{}:{:02}", seconds / 60, seconds % 60));
    }
    if let Some(bytes) = video.bytes {
        use super::media::video::MAX_VIDEO_BYTES;
        const MIB: u64 = 1024 * 1024;
        parts.push(match bytes {
            0..1024 => format!("{bytes} B"),
            1024..MIB => format!("{} KiB", bytes / 1024),
            // Half a tenth of a MiB either side rounds to the limit.
            MAX_VIDEO_BYTES => "100 MiB".to_owned(),
            n if n.abs_diff(MAX_VIDEO_BYTES) <= MIB / 20 => if n < MAX_VIDEO_BYTES {
                "Just under 100 MiB"
            } else {
                "Just over 100 MiB"
            }
            .to_owned(),
            _ => format!("{:.1} MiB", bytes as f64 / MIB as f64),
        });
    }
    parts.join(" · ")
}

/// A video whose details could not be read.
pub fn video_unavailable(alt: &str) -> String {
    let alt = alt.trim();
    if alt.is_empty() {
        "Video preview unavailable".to_owned()
    } else {
        format!("{alt} (video preview unavailable)")
    }
}

/// A drawn picture inside the author's link: its words, then where the
/// link goes, as a link whose words name another place says it (P9).
pub fn linked_image(alt: &str, host: &str) -> String {
    let alt = alt.trim();
    if alt.is_empty() {
        format!("Link to {host}")
    } else {
        format!("{alt} ({host})")
    }
}

/// The link beside a picture or video that cannot be drawn here.
pub fn open_on(provider: &str) -> String {
    format!("Open on {provider}")
}

/// A drawn picture's name for assistive technology: what a click on it
/// does, "Open on GitHub: ALT", or "Open image on GitHub" without alt.
pub fn open_image_on(provider: &str, alt: &str) -> String {
    let alt = alt.trim();
    if alt.is_empty() {
        format!("Open image on {provider}")
    } else {
        format!("Open on {provider}: {alt}")
    }
}

/// Why an `http://` image with no proxy is not loaded.
pub const MEDIA_INSECURE: &str = "Not loaded: insecure address";

/// Why an image whose address is not a web address is not loaded.
pub const MEDIA_NOT_A_LINK: &str = "Not loaded: not a web address";

/// An image whose picture is not drawn; its alt text stands in.
pub fn image_not_loaded(alt: &str) -> String {
    let alt = alt.trim();
    if alt.is_empty() {
        "Image not loaded".to_owned()
    } else {
        format!("Image not loaded: {alt}")
    }
}
pub const EARLIER_VERSIONS: &str = "Earlier versions";
pub const ON_EARLIER_VERSION: &str = "This thread is on an earlier version.";
pub const UNRESOLVED: &str = "Unresolved";
pub const RESOLVED: &str = "Resolved";
pub const AUTHOR_UNAVAILABLE: &str = "Author unavailable";
pub const TIME_UNAVAILABLE: &str = "Time unavailable";

// The PR overview's conversation.
pub const CONVERSATION_LOADING: &str = "Loading conversation…";
pub const CONVERSATION_EMPTY: &str = "No comments yet.";
pub const CONVERSATION_FAILED: &str = "Couldn’t load the conversation.";
pub const CONVERSATION_EARLIER_FAILED: &str = "Couldn’t load earlier comments.";
pub const LOAD_EARLIER: &str = "Load earlier";
/// Load earlier while its page is read: the button, disabled, says so.
pub const LOADING_EARLIER: &str = "Loading earlier…";
/// View inline thread could not find the review's thread among those the
/// reader read: said where Read threads says what it opened.
pub const INLINE_THREAD_NOT_LOADED: &str =
    "That review’s thread isn’t among the threads loaded here.";
pub const VIEW_INLINE_THREAD: &str = "View inline thread";
pub const EDITED: &str = "edited";
/// An entry whose author GitHub gives as null: a deleted account.
pub const DELETED_USER: &str = "Deleted user";
/// A folded bot entry's mark, before its first line.
pub const BOT: &str = "bot";
/// A comment hidden on GitHub, before GitHub's reason ("hidden as spam").
pub const HIDDEN_AS: &str = "hidden as";
/// A comment hidden on GitHub that GitHub gave no reason for.
pub const HIDDEN_ON_GITHUB: &str = "hidden on GitHub";
/// The field a review's decision is read out under: "Sol Reed. Review
/// status: dismissed."
pub const REVIEW_STATUS: &str = "Review status";
/// The kept pages reached their bound and older entries are known to exist.
pub const EARLIER_NOT_SHOWN: &str = "Earlier entries aren’t shown here.";
/// The kept pages reached their bound and the answer did not say whether
/// older entries exist.
pub const HISTORY_MAY_BE_INCOMPLETE: &str = "Conversation history may be incomplete.";

/// "Showing the first 100 threads. Open the review in your browser for the rest."
pub fn first_threads_shown(count: usize) -> String {
    format!("Showing the first {count} threads. Open the review in your browser for the rest.")
}

/// "Showing 40 comments. Open the thread in your browser for the rest."
pub fn comments_shown(count: usize) -> String {
    format!("Showing {count} comments. Open the thread in your browser for the rest.")
}

/// "src/retry.rs · New 86", "src/retry.rs · Old 12–14" or "src/retry.rs · File".
pub fn thread_location(
    path: &str,
    side: Option<crate::reader::place::Side>,
    start: Option<u32>,
    end: Option<u32>,
) -> String {
    format!("{path} \u{b7} {}", thread_place(side, start, end))
}

/// The place alone, for a Threads row under its file's heading: "New 86",
/// "Old 12–14", "File".
pub fn thread_place(
    side: Option<crate::reader::place::Side>,
    start: Option<u32>,
    end: Option<u32>,
) -> String {
    use crate::reader::place::Side;
    let side = match side {
        Some(Side::Old) => "Old",
        Some(Side::New) => "New",
        None => return "File".to_owned(),
    };
    match (start, end) {
        (Some(start), Some(end)) if start < end => format!("{side} {start}\u{2013}{end}"),
        (_, Some(end)) => format!("{side} {end}"),
        _ => "File".to_owned(),
    }
}

fn side_name(side: crate::reader::place::Side) -> &'static str {
    use crate::reader::place::Side;
    match side {
        Side::Old => "old side",
        Side::New => "new side",
    }
}

/// Where an outdated thread was written (design 1169 #7f): "Earlier
/// version · line 120 (new side)", "lines 12–14 (old side)"; unknown parts
/// are left out.
pub fn earlier_place(
    side: Option<crate::reader::place::Side>,
    start: Option<u32>,
    end: Option<u32>,
) -> String {
    let side = side.map(side_name);
    let line = match (start, end) {
        (Some(start), Some(end)) if start < end => Some(format!("lines {start}\u{2013}{end}")),
        (_, Some(end)) => Some(format!("line {end}")),
        _ => None,
    };
    match (line, side) {
        (Some(line), Some(side)) => format!("Earlier version \u{b7} {line} ({side})"),
        (Some(line), None) => format!("Earlier version \u{b7} {line}"),
        (None, _) => "Earlier version".to_owned(),
    }
}

/// Above a thread's excerpt: GitHub's quoted lines, not the file now.
pub const QUOTED_CONTEXT: &str = "Quoted context";

/// The Threads state sentence for a refused review request: a denial
/// offers Check sign-in, anything else Try again (spec §5).
pub fn review_failure(error: &crate::github::diff::ReaderError) -> (&'static str, bool) {
    use crate::github::diff::ReaderError;
    use crate::github::GhError;
    let denied = match error {
        ReaderError::Gh(GhError::NotAuthenticated)
        | ReaderError::Gh(GhError::Http {
            status: 401 | 403, ..
        }) => true,
        ReaderError::Gh(GhError::GraphqlErrors(messages)) => messages.iter().any(|m| {
            let m = m.to_lowercase();
            m.contains("forbidden")
                || m.contains("not accessible")
                || m.contains("permission")
                || m.contains("saml")
        }),
        _ => false,
    };
    if denied {
        (THREADS_DENIED, true)
    } else {
        (THREADS_FAILED, false)
    }
}

/// What a row with a saved reading place adds to its accessible title (R37).
pub const ROW_MARKER_NAME: &str = "saved reading place";

/// Details' action for a row with a saved place (R37).
pub const CONTINUE_READING: &str = "Continue reading";

/// Recent reads when the reading file can't be written (§6).
pub const SESSION_ONLY: &str = "Places are kept until you quit: they could not be saved";

/// The file header's Viewed checkbox (local marks, never sent anywhere).
pub const VIEWED: &str = "Viewed";
/// A file whose content may have changed since it was marked lost its mark.
pub const VIEWED_CHANGED: &str = "Changed since viewed.";

/// The reader's way out, as its tooltip names it with its key.
pub const BACK_TOOLTIP: &str = "Back to board (Esc)";
/// The same control on the iPad, which never names a desktop key on a
/// control (Amp's iPad reader rulings, 2026-12-10).
pub const BACK_TO_BOARD: &str = "Back to board";

/// Who a sentence that names a key is drawn for. The iPad is
/// [`Platform::Touch`] with or without a keyboard attached: its keys are
/// listed in its own help, never appended to a control's name.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Platform {
    #[default]
    Desktop,
    Touch,
}

/// Back to board's tooltip: "Back to board (Esc)" on the desktop.
pub fn back_tooltip(platform: Platform) -> &'static str {
    match platform {
        Platform::Desktop => BACK_TOOLTIP,
        Platform::Touch => BACK_TO_BOARD,
    }
}

/// The footer, quietly, when the provider's own Viewed marks could not be
/// read. `provider` is its display name, as the provider gives it.
pub fn viewed_seed_refused(provider: &str) -> String {
    format!("Viewed marks from {provider} unavailable")
}

/// Marking one more file than a pull request keeps.
pub fn viewed_limit(max: usize) -> String {
    format!("Viewed marks are kept for up to {max} files.")
}

/// Unticking a file at that bound when the untick has no room to be
/// kept: it holds for this visit only (design): "Unviewed for this visit
/// only. This PR already has 1,000 saved file marks."
pub fn viewed_untick_not_kept(max: usize, noun: crate::provider::RequestNoun) -> String {
    format!(
        "Unviewed for this visit only. This {} already has {} saved file marks.",
        noun.short(),
        grouped(max)
    )
}

fn files_noun(files: usize, narrowed: bool, unlisted: bool) -> &'static str {
    match (narrowed, unlisted, files == 1) {
        (false, false, true) => "file",
        (false, false, false) => "files",
        (true, false, true) => "matching file",
        (true, false, false) => "matching files",
        (false, true, true) => "listed file",
        (false, true, false) => "listed files",
        (true, true, true) => "listed match",
        (true, true, false) => "listed matches",
    }
}

/// A folder's command, counted: "Mark 2 files as viewed", "Mark 1 file as
/// unviewed"; "matching" under a Files filter, "listed" while pages are
/// still to come. A command with nothing to do is left out, never worded.
pub fn folder_mark_command(files: usize, on: bool, narrowed: bool, unlisted: bool) -> String {
    let state = if on { "viewed" } else { "unviewed" };
    format!(
        "Mark {files} {} as {state}",
        files_noun(files, narrowed, unlisted)
    )
}

/// What a folder's command did, said once with Undo beside it: "42 files
/// marked viewed"; at the Viewed bound, what was left and why.
pub fn folder_marked(changed: usize, on: bool, refused: usize, not_kept: usize) -> String {
    const LIMIT: &str = "local mark limit reached";
    let files = |n: usize| {
        if n == 1 {
            "1 file".to_owned()
        } else {
            format!("{n} files")
        }
    };
    let state = if on { "viewed" } else { "unviewed" };
    match (changed, refused, not_kept) {
        (0, 0, _) => format!("No files marked {state}."),
        (0, _, _) => format!("No files marked {state}: {LIMIT}."),
        (n, 0, 0) => format!("{} marked {state}", files(n)),
        (n, 0, kept) => format!(
            "{} marked {state}. {} will show as viewed again next time: {LIMIT}.",
            files(n),
            files(kept)
        ),
        (n, left, _) => format!(
            "{} marked {state}. {} left unchanged: {LIMIT}.",
            files(n),
            left
        ),
    }
}

/// The spoken name of a folder row's More button: "More actions for src".
pub fn folder_more(path: &str) -> String {
    format!("More actions for {path}")
}

/// A folder's Viewed tally under its name: "3 files · 1 viewed".
pub fn folder_tally(files: usize, viewed: usize) -> String {
    let noun = if files == 1 { "file" } else { "files" };
    format!("{files} {noun} \u{b7} {viewed} viewed")
}

/// The footer bar's spoken name; its value is the count beside it.
pub const REVIEW_PROGRESS: &str = "Review progress";

/// The action that ends a read: back to the board, out of Continue.
pub const DONE_READING: &str = "Done reading";
/// What Done reading does, under it in More and as the footer button's
/// tooltip and accessible description (design): "Removes this PR from
/// Continue and Recent reads. Keeps your viewed marks."
pub fn done_reading_description(noun: crate::provider::RequestNoun) -> String {
    format!(
        "Removes this {} from Continue and Recent reads. Keeps your viewed marks.",
        noun.short()
    )
}
/// The Recent reads submenu that forgets one saved place, in More and in
/// View > Recent reads; its title says the Viewed marks go too (design).
pub const FORGET_READING_POSITION: &str = "Forget reading position and viewed marks";

/// One of its rows' tooltip and accessible name: "Clear the saved reading
/// position and viewed marks for demo-labs/atlas#128 on this computer."
pub fn forget_reading_position_of(repo: &str, sign: char, number: u64) -> String {
    format!(
        "Clear the saved reading position and viewed marks for {repo}{sign}{number} on this computer."
    )
}
/// A notice's way back from the change it reports.
pub const UNDO: &str = "Undo";
/// Puts a board notice away without acting on it.
pub const DISMISS: &str = "Dismiss";

/// The board's notice after Done reading: "Removed #128 from Continue and
/// Recent reads." (`!128` where the provider says so). A board across
/// repositories names the repository too: "Removed demo-labs/atlas#128
/// from Continue and Recent reads."
pub fn done_reading_removed(repo: Option<&str>, sign: char, number: u64) -> String {
    format!(
        "Removed {}{sign}{number} from Continue and Recent reads.",
        repo.unwrap_or_default()
    )
}

/// The Files list when the file being read is one its filter leaves out.
pub const CURRENT_HIDDEN_BY_FILTER: &str = "Current file hidden by filter";
/// Its way out: Find file by path and Unviewed only both cleared.
pub const CLEAR_FILTERS: &str = "Clear filters";

/// Settings, under syntax colouring: the bound, from its own limits (N7).
pub fn syntax_bound() -> String {
    use super::admission::{MAX_SYNTAX_FILE_BYTES, MAX_SYNTAX_FILE_LINES};
    let lines = MAX_SYNTAX_FILE_LINES.to_string();
    let (head, tail) = lines.split_at(lines.len().saturating_sub(3));
    let lines = if head.is_empty() {
        tail.to_owned()
    } else {
        format!("{head},{tail}")
    };
    format!(
        "Files over {lines} lines or {} KB of changes are drawn without colouring.",
        MAX_SYNTAX_FILE_BYTES / 1024
    )
}

/// Thousands grouped with a comma: 100000 → "100,000".
fn grouped(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (ix, digit) in digits.chars().enumerate() {
        if ix > 0 && (digits.len() - ix) % 3 == 0 {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// The batch action beside the shown count: "Load remaining files (12)".
/// `n` is how many fit now, never the files left over.
pub fn load_remaining(n: usize) -> String {
    format!("Load remaining files ({n})")
}

/// What Load remaining files can take, said before it is used, from the
/// reader's own ceilings: "Up to 8 MB or 100,000 lines of changes in this
/// reader, whichever comes first."
pub fn load_remaining_limit() -> String {
    use super::admission::{MAX_TOTAL_BYTES, MAX_TOTAL_LINES};
    format!(
        "Up to {} MB or {} lines of changes in this reader, whichever comes first.",
        MAX_TOTAL_BYTES / (1024 * 1024),
        grouped(MAX_TOTAL_LINES)
    )
}

/// The batch action while a page or a reload is on its way: the batch is
/// admitted against what that load leaves.
pub const WAITING_FOR_FILES: &str = "Waiting for files…";
/// The batch action while its files are being prepared.
pub const LOADING_FILES: &str = "Loading files…";

/// What one Load remaining files did: "Loaded 8 files. 3 can only be opened
/// in the browser." `browser_only` counts the files it could not load.
pub fn loaded_remaining(loaded: usize, browser_only: usize) -> String {
    let first = match loaded {
        0 => "No files loaded.".to_owned(),
        1 => "Loaded 1 file.".to_owned(),
        n => format!("Loaded {n} files."),
    };
    if browser_only == 0 {
        first
    } else {
        format!("{first} {browser_only} can only be opened in the browser.")
    }
}

/// The footer's progress: "3 of 93 viewed".
pub fn viewed_count(viewed: usize, total: usize) -> String {
    format!("{viewed} of {total} viewed")
}

/// Every file of a complete list viewed: "All 6 files viewed".
pub fn all_viewed(total: usize) -> String {
    match total {
        1 => "The file is viewed".to_owned(),
        n => format!("All {n} files viewed"),
    }
}

/// The footer's progress where room is short: "2/6 viewed".
pub fn viewed_count_short(viewed: usize, total: usize) -> String {
    format!("{viewed}/{total} viewed")
}

/// The same while the file list is still coming: "2 viewed among 40 loaded".
pub fn viewed_among(viewed: usize, loaded: usize) -> String {
    format!("{viewed} viewed among {loaded} loaded")
}

/// More → Comments (this visit), View → the same: what the code now shows.
pub const COMMENTS_EXPANDED: &str = "Comments expanded.";
pub const COMMENTS_COLLAPSED: &str = "Comments collapsed to one line each.";
pub const COMMENTS_HIDDEN: &str = "Comments hidden from the code. The Threads list still has them.";
/// A card's own controls (design 1169 #4).
pub const COLLAPSE_THREAD: &str = "Collapse thread";
pub const EXPAND_THREAD: &str = "Expand thread";
pub const HIDE_THREAD: &str = "Hide thread";
/// A card's own control refused (review b8ef629 #7): this many threads
/// already hold a state of their own, the most one visit keeps.
pub fn card_states_full(held: usize) -> String {
    format!(
        "{held} threads already have their own setting. Choose Comments in More to reset them, then try again."
    )
}

/// Hide all's control, kept in the footer while comments are hidden (hub
/// 1219 A): the state, then the action that returns to the mode before.
pub const COMMENTS_HIDDEN_STATE: &str = "Comments hidden";
pub const SHOW: &str = "Show";
pub const SHOW_COMMENTS: &str = "Show comments";

/// The gutter marker where hidden threads are anchored (hub 1219 A): "Show
/// hidden thread at new line 1284", "Show 2 hidden threads at old line 12".
pub fn hidden_marker_name(count: usize, side: crate::reader::place::Side, line: u32) -> String {
    use crate::reader::place::Side;
    let side = match side {
        Side::Old => "old",
        Side::New => "new",
    };
    if count == 1 {
        format!("Show hidden thread at {side} line {line}")
    } else {
        format!("Show {count} hidden threads at {side} line {line}")
    }
}

/// The marker's accessible name: [`hidden_marker_name`] and its file,
/// since a screen reader announces it without the file around it (as
/// [`thread_menu_name`] does). The tooltip stays the short name.
pub fn hidden_marker_accessible_name(
    count: usize,
    side: crate::reader::place::Side,
    line: u32,
    path: &str,
) -> String {
    format!("{}, {path}", hidden_marker_name(count, side, line))
}

/// A file header's action while threads of that file are hidden: "Show 1
/// hidden thread", "Show 3 hidden threads".
pub fn show_hidden_threads(count: usize) -> String {
    if count == 1 {
        "Show 1 hidden thread".to_owned()
    } else {
        format!("Show {count} hidden threads")
    }
}
/// The card's menu: thread actions, then the comments' links.
pub const THREAD_MENU: &str = "Thread actions";
pub const OPEN_THREAD_IN_BROWSER: &str = "Open thread in browser";
pub const COPY_THREAD_LINK: &str = "Copy thread link";
pub const THREAD_LINK_COPIED: &str = "Thread link copied.";

/// The menu button's accessible name: its card's place too, since a
/// screen reader announces the button without the card around it
/// (hub 1209 #3). The tooltip stays [`THREAD_MENU`].
pub fn thread_menu_name(location: &str) -> String {
    format!("{THREAD_MENU}, {location}")
}

/// A card's open/close control: its replies, or its whole conversation.
pub const SHOW_REPLIES: &str = "Show replies";
pub const HIDE_REPLIES: &str = "Hide replies";
pub const SHOW_CONVERSATION: &str = "Show conversation";
pub const HIDE_CONVERSATION: &str = "Hide conversation";

/// The replies toggle with how many there are: "Show replies (3)".
pub fn show_replies(count: usize) -> String {
    format!("{SHOW_REPLIES} ({count})")
}
/// A collapsed card's state, for its accessible name.
pub const COLLAPSED: &str = "Collapsed";

/// A collapsed card's reply count: "1 reply", "3 replies".
pub fn reply_count(count: usize) -> String {
    if count == 1 {
        "1 reply".to_owned()
    } else {
        format!("{count} replies")
    }
}

// Open PR… (hub 1411, Task 4; Amp's "Open a PR without changing the board").
/// View → Open PR… and the reader's More.
pub const OPEN_PR: &str = "Open PR\u{2026}";
/// The pointer route at the bottom of board Search.
pub const OPEN_PR_ROUTE: &str = "Open a PR by link or number\u{2026}";
/// The sheet's field.
pub const OPEN_PR_FIELD: &str = "PR link or number";
/// The sheet's action.
pub const OPEN: &str = "Open";
/// Back to the field after a failed open.
pub const EDIT_LINK: &str = "Edit link";
pub const NOT_A_PULL_REQUEST: &str = "That isn\u{2019}t a pull request link or number.";
pub const NEEDS_REPOSITORY: &str = "Add the repository, for example owner/repo#123.";
/// A pull request GitHub counts no changed files in (Amp's Open PR table);
/// [`NO_FILE_CHANGES`] stays for a comparison that came back empty.
pub const NO_PULL_REQUEST_CHANGES: &str = "This pull request has no file changes.";

/// [`NO_PULL_REQUEST_CHANGES`] in the provider's noun.
pub fn no_request_changes(noun: crate::provider::RequestNoun) -> &'static str {
    noun.choose(
        NO_PULL_REQUEST_CHANGES,
        "This merge request has no file changes.",
    )
}
/// Beside the PR identity when GitHub says it is closed or merged.
pub const CLOSED: &str = "Closed";
pub const MERGED: &str = "Merged";

// The reader's chrome, drawn by both front ends (hub 1616; Amp's iPad
// reader rulings, 2026-12-10). Plain labels: a front end that names a key
// adds it around them, never inside.
/// The file header's action for a file kept closed.
pub const LOAD_FILE: &str = "Load file";
/// The file header's action for the unchanged lines its patch leaves out
/// (Oliver, 2026-12-23): read once, then opened a few at a time around
/// each change. Plain label; a front end that names a key adds it around.
pub const LOAD_UNCHANGED_LINES: &str = "Load unchanged lines";
/// The same action while its read is on its way.
pub const LOADING_UNCHANGED_LINES: &str = "Loading unchanged lines\u{2026}";
/// What the action does, for its tooltip.
pub const LOAD_UNCHANGED_LINES_HINT: &str =
    "Read this file at the latest commit, then open the lines around each change.";
/// The read found nothing the patch leaves out.
pub const NO_MORE_UNCHANGED_LINES: &str = "This file has no more unchanged lines.";
/// The lines would not fit what this reader may hold.
pub const UNCHANGED_LINES_OVER_LIMIT: &str =
    "Loading this file\u{2019}s unchanged lines would exceed this reader\u{2019}s limit.";
/// The file read does not agree with the file's changes.
pub const UNCHANGED_LINES_MISMATCH: &str =
    "This file at the latest commit doesn\u{2019}t match its changes, so its unchanged lines aren\u{2019}t shown.";
pub const UNCHANGED_LINES_TOO_LARGE: &str = "This file is too large to load its unchanged lines.";
pub const COULD_NOT_LOAD_UNCHANGED_LINES: &str =
    "Couldn\u{2019}t load this file\u{2019}s unchanged lines.";
/// GitHub refused the file read itself while the changes read fine: a
/// fine-grained token without Contents: read, for one.
pub const UNCHANGED_LINES_NO_ACCESS: &str =
    "This sign-in can\u{2019}t read this repository\u{2019}s files, so its unchanged lines aren\u{2019}t shown.";

/// The sentence for a failed read of a file's unchanged lines.
pub fn unchanged_lines_failure(error: &crate::github::diff::ReaderError) -> String {
    use crate::github::diff::ReaderError;
    use crate::github::GhError;
    match error {
        ReaderError::TooLarge => UNCHANGED_LINES_TOO_LARGE.to_owned(),
        ReaderError::Gh(GhError::Timeout(_)) => TIMED_OUT.to_owned(),
        ReaderError::Gh(GhError::Http { status: 403, .. }) => UNCHANGED_LINES_NO_ACCESS.to_owned(),
        _ => COULD_NOT_LOAD_UNCHANGED_LINES.to_owned(),
    }
}

/// The sentence for a file read that was refused.
pub fn unchanged_lines_refused(refused: crate::reader::more_lines::Refused) -> &'static str {
    use crate::reader::more_lines::Refused;
    match refused {
        Refused::Mismatch => UNCHANGED_LINES_MISMATCH,
        Refused::Unreadable => COULD_NOT_LOAD_UNCHANGED_LINES,
    }
}
pub const RELOAD_CHANGES: &str = "Reload changes";
/// The reader's overflow menu.
pub const MORE: &str = "More";
pub const READING_SETTINGS: &str = "Reading settings\u{2026}";
/// More's group of the six steps below (the iPad's More → Navigate).
pub const NAVIGATE: &str = "Navigate";
pub const PREVIOUS_CHANGE: &str = "Previous change";
pub const NEXT_CHANGE: &str = "Next change";
pub const PREVIOUS_FILE: &str = "Previous file";
pub const NEXT_FILE: &str = "Next file";
pub const PREVIOUS_THREAD: &str = "Previous thread";
pub const NEXT_THREAD: &str = "Next thread";
pub const JUMP_BACK: &str = "Jump back";

/// Tooltip and spoken destination of Jump back after following a thread.
pub fn jump_back_name(path: &str, side: crate::reader::place::Side, line: usize) -> String {
    format!("{JUMP_BACK} to {path}, line {line} ({})", side_name(side))
}

/// The Files path filter, and the action that focuses it.
pub const FIND_FILE: &str = "Find file by path";
/// The find bar over the code, and the action that opens it: its scope is
/// in its name (R19).
pub const FIND_IN_CHANGES: &str = "Find in loaded changes";
pub const PREVIOUS_MATCH: &str = "Previous match";
pub const NEXT_MATCH: &str = "Next match";
/// The two lists beside the code.
pub const FILES: &str = "Files";
pub const THREADS: &str = "Threads";
pub const YOUR_TURN_ONLY: &str = "Your turn only";
/// The Threads list's switch for resolved threads.
pub const INCLUDE_RESOLVED: &str = "Include resolved";
pub const RECENT_READS: &str = "Recent reads";
/// More → Comments: the visit's three modes.
pub const EXPAND_ALL_COMMENTS: &str = "Expand all comments";
pub const COLLAPSE_ALL_COMMENTS: &str = "Collapse all comments";
pub const HIDE_ALL_COMMENTS: &str = "Hide all comments";
/// More: fold or open every loaded file.
pub const COLLAPSE_LOADED_FILES: &str = "Collapse loaded files";
pub const EXPAND_LOADED_FILES: &str = "Expand loaded files";

/// The help under the field; `here` is the repository a bare `#123` means.
pub fn open_pr_help(here: Option<&str>) -> String {
    let help = "Paste a GitHub pull request link or enter owner/repo#123.";
    match here {
        Some(repo) => format!("{help} Here, #123 means {repo}#123."),
        None => help.to_owned(),
    }
}

/// Open PR…, the route, the field, the help and the refusals in the
/// provider's noun and reference sign. GitHub's read as above; the other
/// noun's text is compiled only with the `providers` feature.
pub fn open_request(noun: crate::provider::RequestNoun) -> &'static str {
    noun.choose(OPEN_PR, "Open MR\u{2026}")
}

pub fn open_request_route(noun: crate::provider::RequestNoun) -> &'static str {
    noun.choose(OPEN_PR_ROUTE, "Open a merge request by link or number")
}

pub fn open_request_field(noun: crate::provider::RequestNoun) -> &'static str {
    noun.choose(OPEN_PR_FIELD, "MR link or number")
}

pub fn not_a_request(noun: crate::provider::RequestNoun) -> &'static str {
    noun.choose(
        NOT_A_PULL_REQUEST,
        "That isn\u{2019}t a merge request link or number.",
    )
}

pub fn needs_project(noun: crate::provider::RequestNoun) -> &'static str {
    noun.choose(
        NEEDS_REPOSITORY,
        "Add the project, for example group/project!123.",
    )
}

/// [`open_pr_help`] in the provider's noun; `here` is what a bare number
/// means.
pub fn open_request_help(noun: crate::provider::RequestNoun, here: Option<&str>) -> String {
    let help = noun.choose(
        "Paste a GitHub pull request link or enter owner/repo#123.",
        "Paste a GitLab merge request link or enter group/project!123.",
    );
    let sign = noun.prefix();
    match here {
        Some(repo) => format!("{help} Here, {sign}123 means {repo}{sign}123."),
        None => help.to_owned(),
    }
}

/// A pull request link for another host than the signed-in one.
pub fn other_host(host: &str, current: &str) -> String {
    format!("This link is for {host}. You\u{2019}re signed in to {current}.")
}

/// While the pull request is read: "Loading owner/repo#123…".
pub fn opening(label: &str) -> String {
    format!("Loading {label}\u{2026}")
}

/// A pull request that could not be read. It never says the PR exists: a
/// private one and a missing one answer alike.
pub fn could_not_read(label: &str) -> String {
    format!("Couldn\u{2019}t read {label}. Check the link or your access.")
}

// Settings → Reading changes, drawn by both front ends (the iPad omits the
// desktop's scheme-folder controls: Amp's ruling, hub 1534).
pub const SETTINGS_READING: &str = "Reading changes";
pub const SETTINGS_LAYOUT: &str = "Layout";
pub const LAYOUT_UNIFIED: &str = "Unified";
pub const LAYOUT_SPLIT: &str = "Split";
pub const SETTINGS_LAYOUT_HELP: &str =
    "Where a reader starts. Switching layout in the reader changes this too.";
pub const SETTINGS_SYNTAX: &str = "Syntax colouring";
pub const SETTINGS_RESOLVED: &str = "Include resolved threads";
pub const SETTINGS_COMMENTS: &str = "Comments";
pub const COMMENTS_MODE_EXPANDED: &str = "Expanded";
pub const COMMENTS_MODE_COLLAPSED: &str = "Collapsed";
pub const COMMENTS_MODE_HIDDEN: &str = "Hidden";
pub const SETTINGS_COMMENTS_HELP: &str =
    "How each visit starts. More in the reader changes it for that visit only.";
pub const SETTINGS_DIFF_COLOURS: &str = "Diff colours";
/// The Diff colours choice that draws in the colour set's own inks.
pub const APP_COLOURS: &str = "Use app colours";

// What a file was coloured as, said only in its header's full-path
// description (Oliver's design ruling, 2026-12-10): exactly one sentence
// per file, never a badge, a menu or a warning.

/// Plain: no grammar for the file's name.
pub const SYNTAX_NO_LANGUAGE: &str = "Plain text: no supported language detected";
/// Plain: past the colouring bound ([`syntax_bound`]).
pub const SYNTAX_OVER_BOUND: &str = "Plain text: file exceeds the syntax colouring limit";
/// Plain: this build colours nothing.
pub const SYNTAX_UNAVAILABLE: &str = "Plain text: colouring unavailable";
/// The Settings switch is off.
pub const SYNTAX_OFF: &str = "Syntax colouring is off";

/// A grammar's name as a reader knows it: "rust" is "Rust", "tsx" is
/// "TSX". A name not listed is shown as given.
pub fn language_display_name(language: &str) -> &str {
    match language {
        "astro" => "Astro",
        "bash" => "Bash",
        "c" => "C",
        "cmake" => "CMake",
        "cpp" => "C++",
        "csharp" => "C#",
        "css" => "CSS",
        "diff" => "Diff",
        "ejs" => "EJS",
        "elixir" => "Elixir",
        "erb" => "ERB",
        "go" => "Go",
        "graphql" => "GraphQL",
        "html" => "HTML",
        "java" => "Java",
        "javascript" => "JavaScript",
        "jsdoc" => "JSDoc",
        "json" => "JSON",
        "kotlin" => "Kotlin",
        "lua" => "Lua",
        "make" => "Make",
        "markdown" => "Markdown",
        "php" => "PHP",
        "proto" => "Protocol Buffers",
        "python" => "Python",
        "ruby" => "Ruby",
        "rust" => "Rust",
        "scala" => "Scala",
        "sql" => "SQL",
        "svelte" => "Svelte",
        "swift" => "Swift",
        "toml" => "TOML",
        "tsx" => "TSX",
        "typescript" => "TypeScript",
        "yaml" => "YAML",
        "zig" => "Zig",
        other => other,
    }
}

/// The one sentence for a file's colouring: "Syntax: Rust", or why it is
/// plain.
pub fn syntax_note(colouring: crate::reader::syntax::Colouring) -> String {
    use crate::reader::syntax::Colouring;
    match colouring {
        Colouring::Coloured(language) => format!("Syntax: {}", language_display_name(language)),
        Colouring::NoLanguage => SYNTAX_NO_LANGUAGE.to_owned(),
        Colouring::OverBound => SYNTAX_OVER_BOUND.to_owned(),
        Colouring::Unavailable => SYNTAX_UNAVAILABLE.to_owned(),
        Colouring::Off => SYNTAX_OFF.to_owned(),
    }
}

/// A file header's description: its full path, then [`syntax_note`] on
/// a line of its own.
pub fn header_description(path: &str, colouring: crate::reader::syntax::Colouring) -> String {
    format!("{path}\n{}", syntax_note(colouring))
}

#[cfg(test)]
mod review_progress_tests {
    use super::*;

    #[test]
    fn folder_commands_are_counted_and_say_what_narrows_them() {
        assert_eq!(
            folder_mark_command(2, true, false, false),
            "Mark 2 files as viewed"
        );
        assert_eq!(
            folder_mark_command(1, false, false, false),
            "Mark 1 file as unviewed"
        );
        assert_eq!(
            folder_mark_command(2, true, true, false),
            "Mark 2 matching files as viewed"
        );
        assert_eq!(
            folder_mark_command(1, true, true, false),
            "Mark 1 matching file as viewed"
        );
        assert_eq!(
            folder_mark_command(2, true, false, true),
            "Mark 2 listed files as viewed"
        );
        assert_eq!(
            folder_mark_command(2, false, true, true),
            "Mark 2 listed matches as unviewed"
        );
        assert_eq!(
            folder_mark_command(1, true, true, true),
            "Mark 1 listed match as viewed"
        );
    }

    #[test]
    fn a_folder_mark_says_what_it_did_and_what_the_bound_left() {
        assert_eq!(folder_marked(42, true, 0, 0), "42 files marked viewed");
        assert_eq!(folder_marked(1, false, 0, 0), "1 file marked unviewed");
        assert_eq!(
            folder_marked(8, true, 4, 0),
            "8 files marked viewed. 4 left unchanged: local mark limit reached."
        );
        assert_eq!(
            folder_marked(0, true, 4, 0),
            "No files marked viewed: local mark limit reached."
        );
        assert_eq!(
            folder_marked(3, false, 0, 1),
            "3 files marked unviewed. 1 file will show as viewed again next time: local mark limit reached."
        );
        assert_eq!(folder_tally(3, 1), "3 files \u{b7} 1 viewed");
        assert_eq!(
            done_reading_removed(None, '#', 128),
            "Removed #128 from Continue and Recent reads."
        );
        assert_eq!(
            done_reading_removed(None, '!', 12),
            "Removed !12 from Continue and Recent reads."
        );
        // Across repositories: which one, too.
        assert_eq!(
            done_reading_removed(Some("demo-labs/atlas"), '#', 128),
            "Removed demo-labs/atlas#128 from Continue and Recent reads."
        );
        // Design: what Done reading does and keeps; the provider's noun.
        assert_eq!(
            done_reading_description(crate::provider::RequestNoun::Pull),
            "Removes this PR from Continue and Recent reads. Keeps your viewed marks."
        );
        assert_eq!(
            done_reading_description(crate::provider::RequestNoun::Merge),
            format!(
                "Removes this {} from Continue and Recent reads. Keeps your viewed marks.",
                crate::provider::RequestNoun::Merge.short()
            )
        );
        assert_eq!(
            FORGET_READING_POSITION,
            "Forget reading position and viewed marks"
        );
        assert_eq!(
            forget_reading_position_of("demo-labs/atlas", '#', 128),
            "Clear the saved reading position and viewed marks for demo-labs/atlas#128 on this computer."
        );
        assert_eq!(all_viewed(6), "All 6 files viewed");
        assert_eq!(viewed_count_short(2, 6), "2/6 viewed");
    }
}

#[cfg(test)]
mod syntax_note_tests {
    use super::*;
    use crate::reader::syntax::Colouring;

    #[test]
    fn each_colouring_has_exactly_its_sentence() {
        assert_eq!(syntax_note(Colouring::Coloured("rust")), "Syntax: Rust");
        assert_eq!(syntax_note(Colouring::Coloured("tsx")), "Syntax: TSX");
        assert_eq!(syntax_note(Colouring::Coloured("sql")), "Syntax: SQL");
        assert_eq!(
            syntax_note(Colouring::Coloured("newlang")),
            "Syntax: newlang"
        );
        assert_eq!(
            syntax_note(Colouring::NoLanguage),
            "Plain text: no supported language detected"
        );
        assert_eq!(
            syntax_note(Colouring::OverBound),
            "Plain text: file exceeds the syntax colouring limit"
        );
        assert_eq!(
            syntax_note(Colouring::Unavailable),
            "Plain text: colouring unavailable"
        );
        assert_eq!(syntax_note(Colouring::Off), "Syntax colouring is off");
    }

    #[test]
    fn the_description_is_the_path_then_the_sentence() {
        assert_eq!(
            header_description("src/lib.rs", Colouring::Coloured("rust")),
            "src/lib.rs\nSyntax: Rust"
        );
        assert_eq!(
            header_description("src/Main.kt", Colouring::NoLanguage),
            "src/Main.kt\nPlain text: no supported language detected"
        );
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn video_sizes_distinguish_both_sides_of_the_playback_limit() {
        use crate::reader::media::video::{Format, Video};
        for (bytes, expected) in [
            (1023, "1023 B"),
            (1024, "1 KiB"),
            (1_048_576, "1.0 MiB"),
            (102_000_000, "97.3 MiB"),
            (104_805_171, "99.9 MiB"),
            (104_857_599, "Just under 100 MiB"),
            (104_857_600, "100 MiB"),
            (104_857_601, "Just over 100 MiB"),
            (104_910_029, "100.1 MiB"),
        ] {
            let clip = Video {
                format: Format::Mp4,
                bytes: Some(bytes),
                seconds: Some(65),
                dimensions: None,
            };
            assert_eq!(
                super::video_details(clip),
                format!("MP4 · 1:05 · {expected}")
            );
        }
    }

    /// A denied read names GitLab's project; GitHub's sentence and every
    /// other failure read as [`failure`] gives them.
    #[test]
    fn a_denied_read_on_gitlab_names_the_project() {
        use crate::github::diff::ReaderError;
        use crate::github::GhError;
        use crate::provider::RequestNoun;
        let denied = || {
            ReaderError::Gh(GhError::Http {
                status: 403,
                message: "forbidden".into(),
            })
        };
        assert_eq!(
            failure_for(&denied(), RequestNoun::Merge),
            crate::provider::said(
                "This sign-in can\u{2019}t read changes for this project.",
                NO_ACCESS
            )
        );
        assert_eq!(failure_for(&denied(), RequestNoun::Pull), NO_ACCESS);
        assert_eq!(failure(&denied(), "pull request"), NO_ACCESS);
        let missing = ReaderError::Gh(GhError::Http {
            status: 404,
            message: "gone".into(),
        });
        assert_eq!(
            failure_for(&missing, RequestNoun::Merge),
            failure(
                &missing,
                crate::provider::said("merge request", "pull request")
            )
        );
    }
    /// Only GitLab's not-ready answer reads as a wait; a malformed reply on
    /// GitLab, and the same text on GitHub or Pushin, keep the general
    /// sentence.
    #[cfg(feature = "providers")]
    #[test]
    fn gitlab_still_preparing_its_changes_says_so() {
        use crate::github::diff::ReaderError;
        use crate::github::GhError;
        use crate::provider::RequestNoun;
        let parse = |m: &str| ReaderError::Gh(GhError::Parse(m.into()));
        let not_ready = parse(crate::gitlab::reader::NOT_READY);
        assert_eq!(
            failure_for(&not_ready, RequestNoun::Merge),
            "GitLab is still preparing these changes. Try again in a moment."
        );
        assert_eq!(failure_for(&not_ready, RequestNoun::Pull), COULD_NOT_LOAD);
        for malformed in [
            parse("a reply without /diff_refs"),
            parse("the merge request was not JSON: eof"),
            parse("the changes are not ready yet"),
        ] {
            assert_eq!(failure_for(&malformed, RequestNoun::Merge), COULD_NOT_LOAD);
        }
        assert!(retry_helps(&not_ready));
        assert!(!about_sign_in(&not_ready));
    }

    #[test]
    fn the_colouring_bound_is_worded_from_its_limits() {
        assert_eq!(
            super::syntax_bound(),
            "Files over 2,000 lines or 256 KB of changes are drawn without colouring."
        );
    }

    #[test]
    fn load_remaining_is_worded_from_the_readers_ceilings() {
        assert_eq!(super::load_remaining(12), "Load remaining files (12)");
        assert_eq!(
            super::load_remaining_limit(),
            "Up to 8 MB or 100,000 lines of changes in this reader, whichever comes first."
        );
        assert_eq!(super::grouped(999), "999");
        assert_eq!(super::grouped(1_000), "1,000");
    }

    #[test]
    fn load_remaining_says_what_it_did() {
        assert_eq!(
            super::loaded_remaining(8, 3),
            "Loaded 8 files. 3 can only be opened in the browser."
        );
        assert_eq!(super::loaded_remaining(1, 0), "Loaded 1 file.");
        assert_eq!(
            super::loaded_remaining(0, 1),
            "No files loaded. 1 can only be opened in the browser."
        );
    }

    #[test]
    fn the_refused_seed_names_the_provider_it_asked() {
        assert_eq!(
            super::viewed_seed_refused("Forge"),
            "Viewed marks from Forge unavailable"
        );
    }

    use super::*;

    #[test]
    fn an_untick_at_the_bound_says_it_holds_for_this_visit() {
        use crate::provider::{said, RequestNoun};
        assert_eq!(
            viewed_untick_not_kept(crate::reader::viewed::MAX_VIEWED_FILES, RequestNoun::Pull),
            "Unviewed for this visit only. This PR already has 1,000 saved file marks."
        );
        assert_eq!(
            viewed_untick_not_kept(1000, RequestNoun::Merge),
            format!(
                "Unviewed for this visit only. This {} already has 1,000 saved file marks.",
                said("MR", "PR")
            )
        );
    }

    /// N10: a refusal for size is not retried: the same request would be
    /// refused again, so the way on is the browser.
    #[test]
    fn a_size_refusal_is_not_offered_again() {
        assert!(!retry_helps(&ReaderError::TooLarge));
        assert!(retry_helps(&ReaderError::Gh(GhError::Timeout("x".into()))));
        assert!(retry_helps(&ReaderError::Gh(GhError::Http {
            status: 502,
            message: String::new()
        })));
    }

    #[test]
    fn cards_and_comments_have_spoken_names() {
        assert_eq!(
            thread_name(
                "Unresolved",
                Some("Your turn"),
                "src/a.rs, line 12",
                "alice"
            ),
            "Review thread. Unresolved. Your turn. src/a.rs, line 12. alice"
        );
        assert_eq!(
            thread_name("Resolved", None, "File", "Author unavailable"),
            "Review thread. Resolved. File. Author unavailable"
        );
        assert_eq!(comment_name("bob", "2 h ago"), "Comment from bob, 2 h ago");
        assert_eq!(
            links_description(&["https://a.org", "https://b.org/x"]),
            "Links open in the browser: https://a.org, https://b.org/x"
        );
        assert_eq!(image_not_loaded("  "), "Image not loaded");
        assert_eq!(image_not_loaded("chart"), "Image not loaded: chart");
    }
    use crate::github::diff::ReaderError;
    use crate::github::GhError;

    #[test]
    fn jump_back_names_the_path_line_and_side() {
        use crate::reader::place::Side;
        assert_eq!(
            jump_back_name("src/lib.rs", Side::Old, 42),
            "Jump back to src/lib.rs, line 42 (old side)"
        );
        assert_eq!(
            jump_back_name("docs/guide.md", Side::New, 7),
            "Jump back to docs/guide.md, line 7 (new side)"
        );
    }

    #[test]
    fn an_earlier_place_says_line_and_side_and_leaves_out_what_is_unknown() {
        use crate::reader::place::Side;
        assert_eq!(
            earlier_place(Some(Side::New), None, Some(120)),
            "Earlier version \u{b7} line 120 (new side)"
        );
        assert_eq!(
            earlier_place(Some(Side::Old), Some(12), Some(14)),
            "Earlier version \u{b7} lines 12\u{2013}14 (old side)"
        );
        assert_eq!(
            earlier_place(None, None, Some(7)),
            "Earlier version \u{b7} line 7"
        );
        assert_eq!(
            earlier_place(Some(Side::New), None, None),
            "Earlier version"
        );
        assert_eq!(
            PARTIAL_THREADS,
            "Some review threads couldn\u{2019}t be loaded."
        );
    }

    #[test]
    fn a_thread_place_leaves_the_path_to_its_heading() {
        use crate::reader::place::Side;
        assert_eq!(thread_place(Some(Side::New), None, Some(86)), "New 86");
        assert_eq!(
            thread_place(Some(Side::Old), Some(12), Some(14)),
            "Old 12\u{2013}14"
        );
        assert_eq!(thread_place(None, None, Some(3)), "File");
        assert_eq!(thread_place(Some(Side::New), None, None), "File");
    }

    /// Review b8ef629 nit: a screen reader hears the marker without the
    /// file around it, so its accessible name carries the path, as the
    /// thread menu's does; the tooltip stays short.
    #[test]
    fn a_hidden_markers_accessible_name_carries_its_file() {
        use crate::reader::place::Side;
        assert_eq!(
            hidden_marker_accessible_name(1, Side::New, 10, "src/a.rs"),
            "Show hidden thread at new line 10, src/a.rs"
        );
    }

    #[test]
    fn hidden_threads_are_named_by_count_side_and_line() {
        use crate::reader::place::Side;
        assert_eq!(
            hidden_marker_name(1, Side::New, 1284),
            "Show hidden thread at new line 1284"
        );
        assert_eq!(
            hidden_marker_name(2, Side::Old, 12),
            "Show 2 hidden threads at old line 12"
        );
        assert_eq!(show_hidden_threads(1), "Show 1 hidden thread");
        assert_eq!(show_hidden_threads(3), "Show 3 hidden threads");
    }

    #[test]
    fn a_thread_location_names_side_and_range() {
        use crate::reader::place::Side;
        assert_eq!(
            thread_location("src/retry.rs", Some(Side::New), None, Some(86)),
            "src/retry.rs \u{b7} New 86"
        );
        assert_eq!(
            thread_location("a.rs", Some(Side::Old), Some(12), Some(14)),
            "a.rs \u{b7} Old 12\u{2013}14"
        );
        assert_eq!(
            thread_location("a.rs", Some(Side::Old), Some(14), Some(14)),
            "a.rs \u{b7} Old 14"
        );
        assert_eq!(
            thread_location("a.rs", None, None, None),
            "a.rs \u{b7} File"
        );
    }

    #[test]
    fn a_review_denial_is_told_apart_from_a_failure() {
        let denied = ReaderError::Gh(GhError::GraphqlErrors(vec![
            "Resource not accessible by integration".into(),
        ]));
        assert_eq!(review_failure(&denied), (THREADS_DENIED, true));
        let forbidden = ReaderError::Gh(GhError::Http {
            status: 403,
            message: String::new(),
        });
        assert_eq!(review_failure(&forbidden), (THREADS_DENIED, true));
        assert_eq!(
            review_failure(&ReaderError::TooLarge),
            (THREADS_FAILED, false)
        );
        let timeout = ReaderError::Gh(GhError::Timeout("x".into()));
        assert_eq!(review_failure(&timeout), (THREADS_FAILED, false));
    }

    #[test]
    fn a_match_count_is_singular_for_one() {
        assert_eq!(match_count(1), "1 match");
        assert_eq!(match_count(41), "41 matches");
    }

    #[test]
    fn each_refusal_gets_its_own_sentence() {
        let http = |status| {
            ReaderError::Gh(GhError::Http {
                status,
                message: String::new(),
            })
        };
        assert_eq!(
            failure(&http(404), "pull request"),
            "This pull request couldn’t be found with this sign-in."
        );
        assert_eq!(failure(&http(403), "pull request"), NO_ACCESS);
        // The sign-in failures offer Check sign-in; the rest Try again.
        for status in [401, 403, 404] {
            assert!(about_sign_in(&http(status)), "{status}");
        }
        assert!(about_sign_in(&ReaderError::Gh(GhError::NotAuthenticated)));
        assert!(about_sign_in(&ReaderError::Gh(
            GhError::GitlabNotAuthenticated
        )));
        assert!(about_sign_in(&ReaderError::Gh(
            GhError::GlabNotAuthenticated("gitlab.com".into())
        )));
        assert!(!about_sign_in(&http(502)));
        assert!(!about_sign_in(&ReaderError::TooLarge));
        assert!(!about_sign_in(&ReaderError::Gh(GhError::Timeout(
            "x".into()
        ))));
        assert_eq!(failure(&http(500), "pull request"), COULD_NOT_LOAD);
        assert_eq!(
            failure(&ReaderError::TooLarge, "pull request"),
            TOO_LARGE_ALL
        );
        assert_eq!(
            failure(&ReaderError::Changed, "pull request"),
            "The comparison changed while loading."
        );
        assert_eq!(
            changed_reading("pull request", "1a2b3c4"),
            "This pull request changed. You’re reading 1a2b3c4."
        );
        assert_eq!(files_loaded(1), "1 file loaded so far.");
        assert_eq!(files_loaded(300), "300 files loaded so far.");
        assert_eq!(
            source_cap(3000),
            "Only the first 3000 files are available here."
        );
        assert_eq!(
            batches_loaded(200, 571),
            "Loading files in batches. 200 of 571 files loaded."
        );
    }

    #[test]
    fn open_pr_is_worded_as_amp_ruled() {
        assert_eq!(OPEN_PR, "Open PR\u{2026}");
        assert_eq!(OPEN_PR_ROUTE, "Open a PR by link or number\u{2026}");
        assert_eq!(
            open_pr_help(None),
            "Paste a GitHub pull request link or enter owner/repo#123."
        );
        assert_eq!(
            open_pr_help(Some("acme/widgets")),
            "Paste a GitHub pull request link or enter owner/repo#123. Here, #123 means acme/widgets#123."
        );
        assert_eq!(opening("cli/cli#15302"), "Loading cli/cli#15302\u{2026}");
        assert_eq!(
            could_not_read("cli/cli#999999999"),
            "Couldn\u{2019}t read cli/cli#999999999. Check the link or your access."
        );
    }

    #[test]
    fn open_request_wording_follows_the_provider_noun() {
        use crate::provider::said;
        use crate::provider::RequestNoun::{Merge, Pull};
        assert_eq!(open_request(Pull), OPEN_PR);
        assert_eq!(open_request_route(Pull), OPEN_PR_ROUTE);
        assert_eq!(open_request_field(Pull), OPEN_PR_FIELD);
        assert_eq!(not_a_request(Pull), NOT_A_PULL_REQUEST);
        assert_eq!(needs_project(Pull), NEEDS_REPOSITORY);
        for here in [None, Some("acme/widgets")] {
            assert_eq!(open_request_help(Pull, here), open_pr_help(here));
        }
        assert_eq!(open_request(Merge), said("Open MR\u{2026}", OPEN_PR));
        assert_eq!(
            open_request_route(Merge),
            said("Open a merge request by link or number", OPEN_PR_ROUTE)
        );
        assert_eq!(
            open_request_field(Merge),
            said("MR link or number", OPEN_PR_FIELD)
        );
        assert_eq!(
            not_a_request(Merge),
            said(
                "That isn\u{2019}t a merge request link or number.",
                NOT_A_PULL_REQUEST
            )
        );
        assert_eq!(
            needs_project(Merge),
            said(
                "Add the project, for example group/project!123.",
                NEEDS_REPOSITORY
            )
        );
        // Without `providers` no Merge noun reaches a user, and this
        // sentence would mix GitHub's words with GitLab's `!`: asserted only
        // where it can be shown.
        #[cfg(feature = "providers")]
        assert_eq!(
            open_request_help(Merge, Some("team/app")),
            "Paste a GitLab merge request link or enter group/project!123. Here, !123 means team/app!123."
        );
    }
}
