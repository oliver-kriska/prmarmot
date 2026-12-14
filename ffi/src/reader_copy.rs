//! The reader's fixed words for the iPad (hub 1616, reader core c4): the
//! labels and sentences its screens place outside any record. Every one is
//! core's, in its touch form: none names a desktop key, and the desktop
//! draws the same constants. Fields are added, never renamed.

use prmarmot_core::provider::GITHUB_NAME;
use prmarmot_core::reader::place::Side;
use prmarmot_core::reader::{copy, description, tree};

use crate::places::ReadingSide;

/// One field per label or sentence; each is the core constant named in
/// [`reader_copy`].
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReaderCopy {
    /// "Loading changes…": the reader before its first files.
    pub loading: String,
    /// An empty comparison of a PR GitHub counts changed files in.
    pub no_file_changes: String,
    /// A file GitHub sent only part of.
    pub partial_patch: String,
    /// A file whose changes cannot be drawn.
    pub unsupported_patch: String,
    /// A closed file's header action.
    pub load_file: String,
    /// Load remaining files while a page or reload is on its way.
    pub waiting_for_files: String,
    /// Load remaining files while its files are prepared.
    pub loading_files: String,
    /// Beside the PR identity when GitHub says it is closed.
    pub closed: String,
    /// Beside the PR identity when GitHub says it is merged.
    pub merged: String,
    /// The action of a failure that is worth retrying.
    pub try_again: String,
    /// The action of a failure about what this sign-in may read.
    pub check_sign_in: String,
    /// The way on when the reader cannot show it.
    pub open_in_browser: String,
    /// More: read the changes again.
    pub reload_changes: String,
    /// The reader's overflow menu.
    pub more: String,
    /// More: Settings → Reading changes.
    pub reading_settings: String,
    /// More's group of the six steps.
    pub navigate: String,
    pub previous_change: String,
    pub next_change: String,
    pub previous_file: String,
    pub next_file: String,
    pub previous_thread: String,
    pub next_thread: String,
    /// Change stepping wrapped forward past the last change.
    pub first_change: String,
    /// Change stepping wrapped back past the first change.
    pub last_change: String,
    /// A change step that could not move.
    pub no_other_change: String,
    /// The Files path filter, and the action that focuses it.
    pub find_file: String,
    /// The find bar over the code, and the action that opens it.
    pub find_in_changes: String,
    pub previous_match: String,
    pub next_match: String,
    /// The Files list.
    pub files: String,
    /// The Threads list.
    pub threads: String,
    /// The Files filter beside the path field.
    pub unviewed_only: String,
    /// The Threads list's switch for resolved threads.
    pub include_resolved: String,
    /// The Threads list with nothing its filter keeps.
    pub no_matching_threads: String,
    pub recent_reads: String,
    /// The Threads group of outdated conversations.
    pub earlier_versions: String,
    /// The reader's layout control.
    pub unified: String,
    /// The reader's layout control.
    pub split: String,
    /// More → Comments.
    pub comments: String,
    pub expand_all_comments: String,
    pub collapse_all_comments: String,
    pub hide_all_comments: String,
    pub collapse_loaded_files: String,
    pub expand_loaded_files: String,
    /// Said when the comments mode changes.
    pub comments_expanded: String,
    /// Said when the comments mode changes.
    pub comments_collapsed: String,
    /// Said when the comments mode changes.
    pub comments_hidden: String,
    /// Hide all's state, kept in the footer.
    pub comments_hidden_state: String,
    /// Beside comments_hidden_state: back to the mode before.
    pub show: String,
    pub show_comments: String,
    /// A card's own control.
    pub collapse_thread: String,
    /// A card's own control.
    pub expand_thread: String,
    /// A card's own control.
    pub hide_thread: String,
    /// A card's menu.
    pub thread_menu: String,
    /// A card's replies toggle, without its count.
    pub show_replies: String,
    pub hide_replies: String,
    pub show_conversation: String,
    pub hide_conversation: String,
    /// A collapsed card's state, for its accessible name.
    pub collapsed: String,
    /// Above a thread's excerpt: the review's quoted lines.
    pub quoted_context: String,
    /// A comment without a readable time.
    pub time_unavailable: String,
    pub more_replies: String,
    /// What a board row with a saved place adds to its accessible title.
    pub row_marker_name: String,
    /// Recent reads when places cannot be saved.
    pub session_only: String,
    pub read_overview: String,
    pub description_heading: String,
    pub conversation: String,
    pub jump_to_conversation: String,
    pub load_earlier: String,
    pub loading_earlier: String,
    pub edited: String,
    pub part_of_comment: String,
    pub view_inline_thread: String,
    pub facts_label: String,
    pub description_cut: String,
    pub open_conversation: String,
    pub open_on_github: String,
    pub details: String,
}

#[uniffi::export]
pub fn reader_state_line(draft: bool, author: Option<String>) -> String {
    description::state_line(draft, author.as_deref())
}

#[uniffi::export]
pub fn reader_copy() -> ReaderCopy {
    ReaderCopy {
        loading: copy::LOADING.into(),
        no_file_changes: copy::NO_FILE_CHANGES.into(),
        partial_patch: copy::PARTIAL_PATCH.into(),
        unsupported_patch: copy::UNSUPPORTED_PATCH.into(),
        load_file: copy::LOAD_FILE.into(),
        waiting_for_files: copy::WAITING_FOR_FILES.into(),
        loading_files: copy::LOADING_FILES.into(),
        closed: copy::CLOSED.into(),
        merged: copy::MERGED.into(),
        try_again: copy::TRY_AGAIN.into(),
        check_sign_in: copy::CHECK_SIGN_IN.into(),
        open_in_browser: copy::OPEN_IN_BROWSER.into(),
        reload_changes: copy::RELOAD_CHANGES.into(),
        more: copy::MORE.into(),
        reading_settings: copy::READING_SETTINGS.into(),
        navigate: copy::NAVIGATE.into(),
        previous_change: copy::PREVIOUS_CHANGE.into(),
        next_change: copy::NEXT_CHANGE.into(),
        previous_file: copy::PREVIOUS_FILE.into(),
        next_file: copy::NEXT_FILE.into(),
        previous_thread: copy::PREVIOUS_THREAD.into(),
        next_thread: copy::NEXT_THREAD.into(),
        first_change: copy::FIRST_CHANGE.into(),
        last_change: copy::LAST_CHANGE.into(),
        no_other_change: copy::NO_OTHER_CHANGE.into(),
        find_file: copy::FIND_FILE.into(),
        find_in_changes: copy::FIND_IN_CHANGES.into(),
        previous_match: copy::PREVIOUS_MATCH.into(),
        next_match: copy::NEXT_MATCH.into(),
        files: copy::FILES.into(),
        threads: copy::THREADS.into(),
        unviewed_only: tree::UNVIEWED_ONLY.into(),
        include_resolved: copy::INCLUDE_RESOLVED.into(),
        no_matching_threads: copy::NO_MATCHING_THREADS.into(),
        recent_reads: copy::RECENT_READS.into(),
        earlier_versions: copy::EARLIER_VERSIONS.into(),
        unified: copy::LAYOUT_UNIFIED.into(),
        split: copy::LAYOUT_SPLIT.into(),
        comments: copy::SETTINGS_COMMENTS.into(),
        expand_all_comments: copy::EXPAND_ALL_COMMENTS.into(),
        collapse_all_comments: copy::COLLAPSE_ALL_COMMENTS.into(),
        hide_all_comments: copy::HIDE_ALL_COMMENTS.into(),
        collapse_loaded_files: copy::COLLAPSE_LOADED_FILES.into(),
        expand_loaded_files: copy::EXPAND_LOADED_FILES.into(),
        comments_expanded: copy::COMMENTS_EXPANDED.into(),
        comments_collapsed: copy::COMMENTS_COLLAPSED.into(),
        comments_hidden: copy::COMMENTS_HIDDEN.into(),
        comments_hidden_state: copy::COMMENTS_HIDDEN_STATE.into(),
        show: copy::SHOW.into(),
        show_comments: copy::SHOW_COMMENTS.into(),
        collapse_thread: copy::COLLAPSE_THREAD.into(),
        expand_thread: copy::EXPAND_THREAD.into(),
        hide_thread: copy::HIDE_THREAD.into(),
        thread_menu: copy::THREAD_MENU.into(),
        show_replies: copy::SHOW_REPLIES.into(),
        hide_replies: copy::HIDE_REPLIES.into(),
        show_conversation: copy::SHOW_CONVERSATION.into(),
        hide_conversation: copy::HIDE_CONVERSATION.into(),
        collapsed: copy::COLLAPSED.into(),
        quoted_context: copy::QUOTED_CONTEXT.into(),
        time_unavailable: copy::TIME_UNAVAILABLE.into(),
        more_replies: copy::MORE_REPLIES.into(),
        row_marker_name: copy::ROW_MARKER_NAME.into(),
        session_only: copy::SESSION_ONLY.into(),
        read_overview: description::READ_OVERVIEW.into(),
        description_heading: description::DESCRIPTION.into(),
        conversation: description::CONVERSATION.into(),
        jump_to_conversation: description::JUMP_TO_CONVERSATION.into(),
        load_earlier: copy::LOAD_EARLIER.into(),
        loading_earlier: copy::LOADING_EARLIER.into(),
        edited: copy::EDITED.into(),
        part_of_comment: copy::PART_OF_COMMENT.into(),
        view_inline_thread: copy::VIEW_INLINE_THREAD.into(),
        facts_label: description::facts_label("PR"),
        description_cut: description::cut_note(GITHUB_NAME),
        open_conversation: description::open_conversation_on(GITHUB_NAME),
        open_on_github: copy::open_on(GITHUB_NAME),
        details: copy::DETAILS.into(),
    }
}

#[uniffi::export]
pub fn reader_jump_back() -> String {
    copy::JUMP_BACK.into()
}

/// The spoken destination of the return from a review thread.
#[uniffi::export]
pub fn reader_jump_back_name(path: String, side: ReadingSide, line: u32) -> String {
    let side = match side {
        ReadingSide::Old => Side::Old,
        ReadingSide::New => Side::New,
    };
    copy::jump_back_name(&path, side, line as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jump_back_uses_the_core_label() {
        assert_eq!(reader_jump_back(), copy::JUMP_BACK);
    }

    #[test]
    fn jump_back_names_the_same_side_and_line_as_core() {
        for (side, expected) in [(ReadingSide::Old, Side::Old), (ReadingSide::New, Side::New)] {
            assert_eq!(
                reader_jump_back_name("src/a.rs".into(), side, 43),
                copy::jump_back_name("src/a.rs", expected, 43)
            );
        }
    }

    /// Every field is its core constant. The destructuring names every
    /// field, so a field added here without a constant beside it does not
    /// compile.
    #[test]
    fn every_field_is_its_core_constant() {
        let ReaderCopy {
            loading,
            no_file_changes,
            partial_patch,
            unsupported_patch,
            load_file,
            waiting_for_files,
            loading_files,
            closed,
            merged,
            try_again,
            check_sign_in,
            open_in_browser,
            reload_changes,
            more,
            reading_settings,
            navigate,
            previous_change,
            next_change,
            previous_file,
            next_file,
            previous_thread,
            next_thread,
            first_change,
            last_change,
            no_other_change,
            find_file,
            find_in_changes,
            previous_match,
            next_match,
            files,
            threads,
            unviewed_only,
            include_resolved,
            no_matching_threads,
            recent_reads,
            earlier_versions,
            unified,
            split,
            comments,
            expand_all_comments,
            collapse_all_comments,
            hide_all_comments,
            collapse_loaded_files,
            expand_loaded_files,
            comments_expanded,
            comments_collapsed,
            comments_hidden,
            comments_hidden_state,
            show,
            show_comments,
            collapse_thread,
            expand_thread,
            hide_thread,
            thread_menu,
            show_replies,
            hide_replies,
            show_conversation,
            hide_conversation,
            collapsed,
            quoted_context,
            time_unavailable,
            more_replies,
            row_marker_name,
            session_only,
            read_overview,
            description_heading,
            conversation,
            jump_to_conversation,
            load_earlier,
            loading_earlier,
            edited,
            part_of_comment,
            view_inline_thread,
            facts_label,
            description_cut,
            open_conversation,
            open_on_github,
            details,
        } = reader_copy();
        assert_eq!(open_on_github, copy::open_on(GITHUB_NAME));
        assert_eq!(details, copy::DETAILS);
        assert_eq!(facts_label, description::facts_label("PR"));
        assert_eq!(description_cut, description::cut_note(GITHUB_NAME));
        assert_eq!(
            open_conversation,
            description::open_conversation_on(GITHUB_NAME)
        );
        assert_eq!(reader_state_line(true, Some("mira".into())), "Draft · mira");
        assert_eq!(reader_state_line(false, None), "Open");
        let pairs: Vec<(String, &str, &str)> = vec![
            (loading, copy::LOADING, "loading"),
            (no_file_changes, copy::NO_FILE_CHANGES, "no_file_changes"),
            (partial_patch, copy::PARTIAL_PATCH, "partial_patch"),
            (
                unsupported_patch,
                copy::UNSUPPORTED_PATCH,
                "unsupported_patch",
            ),
            (load_file, copy::LOAD_FILE, "load_file"),
            (
                waiting_for_files,
                copy::WAITING_FOR_FILES,
                "waiting_for_files",
            ),
            (loading_files, copy::LOADING_FILES, "loading_files"),
            (closed, copy::CLOSED, "closed"),
            (merged, copy::MERGED, "merged"),
            (try_again, copy::TRY_AGAIN, "try_again"),
            (check_sign_in, copy::CHECK_SIGN_IN, "check_sign_in"),
            (open_in_browser, copy::OPEN_IN_BROWSER, "open_in_browser"),
            (reload_changes, copy::RELOAD_CHANGES, "reload_changes"),
            (more, copy::MORE, "more"),
            (reading_settings, copy::READING_SETTINGS, "reading_settings"),
            (navigate, copy::NAVIGATE, "navigate"),
            (previous_change, copy::PREVIOUS_CHANGE, "previous_change"),
            (next_change, copy::NEXT_CHANGE, "next_change"),
            (previous_file, copy::PREVIOUS_FILE, "previous_file"),
            (next_file, copy::NEXT_FILE, "next_file"),
            (previous_thread, copy::PREVIOUS_THREAD, "previous_thread"),
            (next_thread, copy::NEXT_THREAD, "next_thread"),
            (first_change, copy::FIRST_CHANGE, "first_change"),
            (last_change, copy::LAST_CHANGE, "last_change"),
            (no_other_change, copy::NO_OTHER_CHANGE, "no_other_change"),
            (find_file, copy::FIND_FILE, "find_file"),
            (find_in_changes, copy::FIND_IN_CHANGES, "find_in_changes"),
            (previous_match, copy::PREVIOUS_MATCH, "previous_match"),
            (next_match, copy::NEXT_MATCH, "next_match"),
            (files, copy::FILES, "files"),
            (threads, copy::THREADS, "threads"),
            (unviewed_only, tree::UNVIEWED_ONLY, "unviewed_only"),
            (include_resolved, copy::INCLUDE_RESOLVED, "include_resolved"),
            (
                no_matching_threads,
                copy::NO_MATCHING_THREADS,
                "no_matching_threads",
            ),
            (recent_reads, copy::RECENT_READS, "recent_reads"),
            (earlier_versions, copy::EARLIER_VERSIONS, "earlier_versions"),
            (unified, copy::LAYOUT_UNIFIED, "unified"),
            (split, copy::LAYOUT_SPLIT, "split"),
            (comments, copy::SETTINGS_COMMENTS, "comments"),
            (
                expand_all_comments,
                copy::EXPAND_ALL_COMMENTS,
                "expand_all_comments",
            ),
            (
                collapse_all_comments,
                copy::COLLAPSE_ALL_COMMENTS,
                "collapse_all_comments",
            ),
            (
                hide_all_comments,
                copy::HIDE_ALL_COMMENTS,
                "hide_all_comments",
            ),
            (
                collapse_loaded_files,
                copy::COLLAPSE_LOADED_FILES,
                "collapse_loaded_files",
            ),
            (
                expand_loaded_files,
                copy::EXPAND_LOADED_FILES,
                "expand_loaded_files",
            ),
            (
                comments_expanded,
                copy::COMMENTS_EXPANDED,
                "comments_expanded",
            ),
            (
                comments_collapsed,
                copy::COMMENTS_COLLAPSED,
                "comments_collapsed",
            ),
            (comments_hidden, copy::COMMENTS_HIDDEN, "comments_hidden"),
            (
                comments_hidden_state,
                copy::COMMENTS_HIDDEN_STATE,
                "comments_hidden_state",
            ),
            (show, copy::SHOW, "show"),
            (show_comments, copy::SHOW_COMMENTS, "show_comments"),
            (collapse_thread, copy::COLLAPSE_THREAD, "collapse_thread"),
            (expand_thread, copy::EXPAND_THREAD, "expand_thread"),
            (hide_thread, copy::HIDE_THREAD, "hide_thread"),
            (thread_menu, copy::THREAD_MENU, "thread_menu"),
            (show_replies, copy::SHOW_REPLIES, "show_replies"),
            (hide_replies, copy::HIDE_REPLIES, "hide_replies"),
            (
                show_conversation,
                copy::SHOW_CONVERSATION,
                "show_conversation",
            ),
            (
                hide_conversation,
                copy::HIDE_CONVERSATION,
                "hide_conversation",
            ),
            (collapsed, copy::COLLAPSED, "collapsed"),
            (quoted_context, copy::QUOTED_CONTEXT, "quoted_context"),
            (time_unavailable, copy::TIME_UNAVAILABLE, "time_unavailable"),
            (more_replies, copy::MORE_REPLIES, "more_replies"),
            (row_marker_name, copy::ROW_MARKER_NAME, "row_marker_name"),
            (session_only, copy::SESSION_ONLY, "session_only"),
            (read_overview, description::READ_OVERVIEW, "read_overview"),
            (
                description_heading,
                description::DESCRIPTION,
                "description_heading",
            ),
            (conversation, description::CONVERSATION, "conversation"),
            (
                jump_to_conversation,
                description::JUMP_TO_CONVERSATION,
                "jump_to_conversation",
            ),
            (load_earlier, copy::LOAD_EARLIER, "load_earlier"),
            (loading_earlier, copy::LOADING_EARLIER, "loading_earlier"),
            (edited, copy::EDITED, "edited"),
            (part_of_comment, copy::PART_OF_COMMENT, "part_of_comment"),
            (
                view_inline_thread,
                copy::VIEW_INLINE_THREAD,
                "view_inline_thread",
            ),
        ];
        assert_eq!(pairs.len(), 73);
        for (field, constant, name) in &pairs {
            assert_eq!(field, constant, "{name}");
            assert!(!field.trim().is_empty(), "{name} is empty");
        }
    }

    /// The touch form: no field names a desktop key or another forge.
    #[test]
    fn no_field_names_a_key_or_another_forge() {
        let words = format!("{:?}", reader_copy());
        for bad in [
            "(Esc)",
            "Esc",
            "\u{2318}",
            "Ctrl+",
            "Shift+",
            "merge request",
            "Merge request",
        ] {
            assert!(!words.contains(bad), "{bad}");
        }
    }
}
