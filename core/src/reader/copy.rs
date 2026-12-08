//! Reader sentences both front ends would share (spec §5, owner C). Each is
//! data the front end places; none names a product or provider.

pub const LOADING: &str = "Loading changes…";
pub const COULD_NOT_LOAD: &str = "Couldn’t load changes.";
pub const TIMED_OUT: &str = "The request timed out. Try again in a moment.";
pub const NO_ACCESS: &str = "This sign-in can’t read changes for this repository.";
pub const NO_FILE_CHANGES: &str = "No file changes in this comparison.";
pub const TOO_LARGE_ALL: &str = "These changes are too large to load here.";
pub const TOO_LARGE_REST: &str = "The remaining changes are too large to load here.";
pub const NEXT_PAGE_FAILED: &str =
    "Couldn’t load the next files. The files already loaded are still here.";
pub const PARTIAL_PATCH: &str = "Only part of this file’s changes is available.";
pub const UNSUPPORTED_PATCH: &str = "This file’s changes can’t be displayed here.";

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
        ReaderError::Gh(GhError::Timeout(_)) => TIMED_OUT.to_owned(),
        ReaderError::Gh(GhError::Http { status: 404, .. })
        | ReaderError::Gh(GhError::PullRequestNotFound(_)) => not_found(noun),
        ReaderError::Gh(GhError::Http { status: 403, .. }) => NO_ACCESS.to_owned(),
        _ => COULD_NOT_LOAD.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github::diff::ReaderError;
    use crate::github::GhError;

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
        assert_eq!(failure(&http(500), "pull request"), COULD_NOT_LOAD);
        assert_eq!(
            failure(&ReaderError::TooLarge, "pull request"),
            TOO_LARGE_ALL
        );
        assert_eq!(
            batches_loaded(200, 571),
            "Loading files in batches. 200 of 571 files loaded."
        );
    }
}
