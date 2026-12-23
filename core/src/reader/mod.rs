//! The diff reader's presentation-neutral parts: what a comparison is, which
//! of its files may reach a renderer, and the wording both front ends would
//! share. Nothing here fetches during a board refresh; a reader's requests
//! are made only when someone opens it.

pub mod admission;
pub mod anchor;
pub mod comment;
pub mod comment_view;
pub mod comparison;
pub mod conversation;
pub mod copy;
pub mod description;
pub mod entry;
pub mod files;
pub mod find;
pub mod layers;
pub mod lines;
pub mod load;
pub mod marks;
pub mod media;
pub mod more_lines;
pub mod open;
pub mod overview_find;
pub mod patch;
pub mod place;
pub mod progress;
pub mod resume;
pub mod review;
pub mod review_state;
pub mod rows;
pub mod syntax;
pub mod tree;
pub mod viewed;
pub mod words;
