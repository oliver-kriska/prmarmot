//! Fetching a view: the one GraphQL operation per refresh (two, in order, for
//! the Review queue across all repositories), the retries at
//! [`SMALL_PAGE_SIZE`] and then [`TINY_PAGE_SIZE`] rows when GitHub gives up,
//! followed PRs, and Load more folded into the rows already loaded.

use super::*;
use crate::github::query::{check_graphql_errors, parse_rate, MAX_TURN_IDS, TURNS_QUERY};

/// One request, sent again unchanged when GitHub gave up on it at
/// [`SMALL_PAGE_SIZE`] rows. Measured 2026-10-06: a request that takes 4–5 s
/// ten times runs into GitHub's cut-off the eleventh, so the small page's
/// size is not what failed, and the same request is worth one more try. A
/// full page is not resent: the small page is its retry; nor is a
/// [`TINY_PAGE_SIZE`] one, the last step. One retry, never more — a request
/// GitHub gives up on still costs points and counts toward its secondary
/// limit.
fn send_with_ids(
    transport: &dyn GithubTransport,
    query: &str,
    variables: &[(&str, &str)],
    ids: &[String],
    first: u8,
) -> Result<serde_json::Value, GhError> {
    match transport.graphql_with_ids(query, variables, ids) {
        Err(error) if error.is_query_timeout() && first == SMALL_PAGE_SIZE => {
            transport.graphql_with_ids(query, variables, ids)
        }
        sent => sent,
    }
}

/// One bounded `nodes(ids:)` request for specific PRs, in any repository: what
/// became of PRs that left a view, or one PR followed on its own.
pub fn fetch_tracked(
    transport: &dyn GithubTransport,
    ids: &[String],
    me: &str,
    cfg: &BoardConfig,
) -> Result<TrackedFetch, GhError> {
    if ids.is_empty() {
        return Ok(TrackedFetch {
            tracked: Vec::new(),
            rate: None,
            access: AccessGaps::default(),
        });
    }
    let query = with_tracked_nodes(TRACKED_ONLY_QUERY)?;
    let mut body = transport.graphql_with_ids(&query, &[("who", me)], ids)?;
    let access = tolerate_access_errors(&mut body);
    let rate = parse_tracked_response(&body)?;
    Ok(TrackedFetch {
        tracked: derive_tracked(&body, ids, "", me, cfg),
        rate,
        access,
    })
}

/// What became of specific PRs, state only: whether each is open, closed,
/// merged, or no longer visible. One request of about a point for up to 100
/// ids, for callers that need no rows (the CLI's removed PRs).
pub fn fetch_tracked_status(
    transport: &dyn GithubTransport,
    ids: &[String],
) -> Result<TrackedFetch, GhError> {
    if ids.is_empty() {
        return Ok(TrackedFetch {
            tracked: Vec::new(),
            rate: None,
            access: AccessGaps::default(),
        });
    }
    let mut body = transport.graphql_with_ids(TRACKED_STATUS_QUERY, &[], ids)?;
    let access = tolerate_access_errors(&mut body);
    let rate = parse_tracked_response(&body)?;
    Ok(TrackedFetch {
        tracked: tracked_statuses(&body, "/data/tracked", ids),
        rate,
        access,
    })
}

/// Each requested id's state from a state-only `nodes(ids:)` list at
/// `pointer`, in request order; a node GitHub did not return is inaccessible.
fn tracked_statuses(body: &serde_json::Value, pointer: &str, ids: &[String]) -> Vec<TrackedPr> {
    let nodes = body.pointer(pointer).and_then(serde_json::Value::as_array);
    ids.iter()
        .enumerate()
        .map(|(index, requested_id)| {
            let node = nodes
                .and_then(|nodes| nodes.get(index))
                .filter(|node| node.get("state").is_some());
            let status = match node {
                None => TrackedPrStatus::Inaccessible,
                Some(node)
                    if node.get("merged").and_then(serde_json::Value::as_bool) == Some(true) =>
                {
                    TrackedPrStatus::Merged
                }
                Some(node)
                    if node.get("state").and_then(serde_json::Value::as_str) == Some("CLOSED") =>
                {
                    TrackedPrStatus::Closed
                }
                Some(_) => TrackedPrStatus::Open,
            };
            TrackedPr {
                pr_id: requested_id.clone(),
                status,
                row: None,
            }
        })
        .collect()
}

/// The node id of `owner/name#number`, for [`fetch_tracked`].
pub fn resolve_pull_request_id(
    transport: &dyn GithubTransport,
    repo: &str,
    number: u64,
) -> Result<String, GhError> {
    let Some((owner, name)) = repo.split_once('/') else {
        return Err(GhError::RepositoryNotFound(repo.to_owned()));
    };
    let body = transport.graphql(
        &pull_request_id_query(number),
        &[("owner", owner), ("name", name)],
    )?;
    parse_pull_request_id(&body, repo, number)
}

/// Page one of any view, plus followed PRs, and nothing more: the CLI asks
/// for further pages itself (`--pages`). A window wants
/// [`fetch_view_with_progress`], which goes on to every page. All open sends `filter`'s labels and
/// authors with its search (see [`fetch_all_open`]); My PRs and the review
/// queue ignore it. `pages` is the previous fetch's
/// [`BoardPagination::pages`] for the same view ([`PageSize::Full`] for the
/// first): once GitHub has given up on a page, the view keeps asking for the
/// smaller one.
#[allow(clippy::too_many_arguments)]
pub fn fetch_view(
    transport: &dyn GithubTransport,
    mode: Mode,
    scope: &BoardScope,
    me: &str,
    cfg: &BoardConfig,
    filter: &RemoteFilter,
    tracked: Tracked<'_>,
    pages: PageSize,
) -> Result<BoardFetch, GhError> {
    fetch_pages(
        transport,
        mode,
        scope,
        me,
        cfg,
        filter,
        tracked,
        pages,
        false,
        &mut |_| {},
    )
}

/// Which request a running refresh is waiting for, so a front end can say
/// so instead of one unchanging "Loading…" for the 10 s or more GitHub's
/// searches can take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FetchStep {
    /// The view's one search: My PRs, All open, or the review queue of one
    /// repository.
    Search,
    /// The review queue across all repositories, first of its two requests:
    /// the PRs that ask for your review.
    ReviewRequested,
    /// ...and the second: the PRs open to review that ask nobody.
    ReviewAvailable,
    /// The next page of the view's search(es), sent by itself after page
    /// one until every PR is in or 300 rows a search are
    /// (Oliver, 2026-11-10: a board that stops at 60 of 119 hides PRs).
    /// `loaded` rows are in so far, of `total` when GitHub counted them.
    MorePages { loaded: u32, total: Option<u64> },
    /// The rows are in; [`TURNS_QUERY`] asks who spoke last on their open
    /// threads.
    Turns,
}

/// What [`fetch_view_with_progress`] reports while it runs.
#[derive(Debug, Clone)]
pub enum FetchProgress {
    /// A request is about to be sent. `retry` is true when GitHub gave up on
    /// the page before and this asks again with fewer rows
    /// ([`SMALL_PAGE_SIZE`], then [`TINY_PAGE_SIZE`]).
    Step { step: FetchStep, retry: bool },
    /// Rows a later step will add to or refine, in the view's order: the
    /// requested half of the all-repositories review queue, and every view's
    /// rows before [`FetchStep::Turns`]. A front end can show them to a view
    /// that has none yet; the result still comes from the `Ok` at the end,
    /// and only it is the board.
    Rows(Box<BoardFetch>),
}

/// A whole board for a window: page one as [`fetch_view`] sends it, then
/// every further page by itself, one request after another, until no PR is
/// left or the refresh's request bound is reached ([`MAX_PAGES_PER_ALIAS`]
/// full pages or ten smaller ones: 300 rows a search at 60 or 30 rows, 150 at
/// 15, and Load more goes on from there). The
/// person never has to ask for the rest; a page GitHub refuses ends the run
/// with the rows already in, and Load more then retries from there. Tells
/// `progress` which request it is waiting for and hands over rows as soon as
/// part of the board is known.
#[allow(clippy::too_many_arguments)]
pub fn fetch_view_with_progress(
    transport: &dyn GithubTransport,
    mode: Mode,
    scope: &BoardScope,
    me: &str,
    cfg: &BoardConfig,
    filter: &RemoteFilter,
    tracked: Tracked<'_>,
    pages: PageSize,
    progress: &mut dyn FnMut(FetchProgress),
) -> Result<BoardFetch, GhError> {
    fetch_pages(
        transport, mode, scope, me, cfg, filter, tracked, pages, true, progress,
    )
}

/// The short opening request is deliberate, not a timeout fallback. A
/// refusal is terminal, as for any other 15-row request. Success resumes
/// the view's normal size from the returned cursor.
#[allow(clippy::too_many_arguments)]
pub(crate) fn fetch_cold_all_open(
    transport: &dyn GithubTransport,
    scope: &BoardScope,
    me: &str,
    cfg: &BoardConfig,
    filter: &RemoteFilter,
    tracked: Tracked<'_>,
    pages: PageSize,
    progress: &mut dyn FnMut(FetchProgress),
) -> Result<BoardFetch, GhError> {
    let mode = Mode::AllOpen;
    let mut fetched = fetch_scoped(
        transport,
        mode,
        scope,
        me,
        cfg,
        tracked,
        filter,
        PageSize::Tiny,
        progress,
    )?;
    fetched.pagination.cold_all_open_rows = Some(fetched.rows.len());
    fetched.pagination.pages = pages;
    fetch_rest(transport, mode, scope, me, cfg, &mut fetched, progress);
    settle_turns(transport, mode, false, me, cfg, &mut fetched, progress);
    Ok(fetched)
}

#[allow(clippy::too_many_arguments)]
fn fetch_pages(
    transport: &dyn GithubTransport,
    mode: Mode,
    scope: &BoardScope,
    me: &str,
    cfg: &BoardConfig,
    filter: &RemoteFilter,
    tracked: Tracked<'_>,
    pages: PageSize,
    every_page: bool,
    progress: &mut dyn FnMut(FetchProgress),
) -> Result<BoardFetch, GhError> {
    let unfiltered = RemoteFilter::default();
    let filter = if mode == Mode::AllOpen {
        filter
    } else {
        &unfiltered
    };
    let mut fetched = fetch_scoped(
        transport, mode, scope, me, cfg, tracked, filter, pages, progress,
    )?;
    if every_page {
        fetch_rest(transport, mode, scope, me, cfg, &mut fetched, progress);
    }
    settle_turns(
        transport,
        mode,
        scope.is_all(),
        me,
        cfg,
        &mut fetched,
        progress,
    );
    Ok(fetched)
}

/// The pages after the first, each a request of its own sent after the last
/// one answered, so no request is bigger than Load more's and none runs in
/// parallel. Stops at [`PageSize`]'s refresh bound per search; a refused
/// page leaves `fetched` as it was, its cursor ready for Load more, and when
/// GitHub gave up even at [`TINY_PAGE_SIZE`] rows the view keeps that size.
fn fetch_rest(
    transport: &dyn GithubTransport,
    mode: Mode,
    scope: &BoardScope,
    me: &str,
    cfg: &BoardConfig,
    fetched: &mut BoardFetch,
    progress: &mut dyn FnMut(FetchProgress),
) {
    while fetched.pagination.can_refresh_more(mode) {
        progress(FetchProgress::Rows(Box::new(fetched.clone())));
        let step = FetchStep::MorePages {
            loaded: u32::try_from(fetched.rows.len()).unwrap_or(u32::MAX),
            total: fetched.total,
        };
        match next_page(transport, mode, scope, me, cfg, fetched, step, progress) {
            Ok(next) => *fetched = next,
            Err(error) => {
                if error.is_query_timeout() {
                    fetched.pagination.mark_pages(PageSize::Tiny);
                }
                break;
            }
        }
    }
}

/// One more page of `current`, at its page size, and a step smaller each time
/// GitHub gives up on it ([`step_down`]; the cursor stays valid at any size).
#[allow(clippy::too_many_arguments)]
fn next_page(
    transport: &dyn GithubTransport,
    mode: Mode,
    scope: &BoardScope,
    me: &str,
    cfg: &BoardConfig,
    current: &BoardFetch,
    step: FetchStep,
    progress: &mut dyn FnMut(FetchProgress),
) -> Result<BoardFetch, GhError> {
    let remaining = current
        .pagination
        .cold_all_open_rows
        .map_or(usize::from(PAGE_SIZE), |rows| {
            ALL_OPEN_LIMIT.saturating_sub(rows)
        });
    let limit = remaining.min(usize::from(PAGE_SIZE)) as u8;
    step_down(current.pagination.pages(), limit, |first, retry| {
        progress(FetchProgress::Step { step, retry });
        fetch_more_sized(transport, mode, scope, me, cfg, current, first)
    })
}

/// `send` at `pages`, and when GitHub gives up on it, at each smaller size
/// in turn: 60 rows, then 30 (which [`send_with_ids`] sends twice), then 15
/// once. At most three sizes, so at most four requests; the last refusal is
/// the error. The fetch it returns remembers the size that answered.
fn step_down(
    pages: PageSize,
    limit: u8,
    mut send: impl FnMut(u8, bool) -> Result<BoardFetch, GhError>,
) -> Result<BoardFetch, GhError> {
    let mut pages = pages;
    let mut retry = false;
    loop {
        let first = pages.rows().min(limit);
        match send(first, retry) {
            Ok(mut fetched) => {
                fetched.pagination.mark_pages(pages);
                return Ok(fetched);
            }
            Err(error) if error.is_query_timeout() => {
                // A final page cut to fit must never retry at a larger size
                // or repeat the 30-row retry already sent by send_with_ids.
                while pages.rows() >= first {
                    let Some(smaller) = pages.smaller() else {
                        return Err(error);
                    };
                    pages = smaller;
                }
                retry = true;
            }
            Err(error) => return Err(error),
        }
    }
}

/// The ownership rule's second request ([`TURNS_QUERY`]): whose turn the
/// unresolved threads are on, for the rows it can move
/// ([`wants_turns`]), at most [`MAX_TURN_IDS`] of them, nearest the top
/// first. A refusal leaves the rows on the plain rule — the board is
/// already there, and this only refines it — so nothing here fails a
/// refresh; the budget it reports is the latest.
fn settle_turns(
    transport: &dyn GithubTransport,
    mode: Mode,
    all_repos: bool,
    me: &str,
    cfg: &BoardConfig,
    fetched: &mut BoardFetch,
    progress: &mut dyn FnMut(FetchProgress),
) {
    // Your own PRs and the ones you reviewed first, then someone else's,
    // each nearest the top first: the cap falls on the rows that matter
    // least.
    let mut asking: Vec<&BoardRow> = fetched
        .rows
        .iter()
        .filter(|row| wants_turns(row, mode, me))
        .collect();
    asking.sort_by_key(|row| !asks_first(row, me));
    let ids: Vec<String> = asking
        .iter()
        .map(|row| row.id.clone())
        .take(MAX_TURN_IDS)
        .collect();
    if ids.is_empty() {
        settle_derived_turns(fetched, &ids, &[], me, cfg);
        return;
    }
    progress(FetchProgress::Rows(Box::new(fetched.clone())));
    progress(FetchProgress::Step {
        step: FetchStep::Turns,
        retry: false,
    });
    let Ok(body) = transport.graphql_with_ids(TURNS_QUERY, &[], &ids) else {
        return;
    };
    if check_graphql_errors(&body).is_err() {
        return;
    }
    if let Some(rate) = parse_rate(&body) {
        fetched.rate = Some(rate);
    }
    let Some(nodes) = body
        .pointer("/data/turns")
        .and_then(serde_json::Value::as_array)
    else {
        return;
    };
    let mut answers = Vec::new();
    for node in nodes.iter().filter(|node| !node.is_null()) {
        let Some(id) = node.get("id").and_then(serde_json::Value::as_str) else {
            continue;
        };
        let turns = turns_of(node, me);
        if fetched.pagination.derived.is_some() {
            answers.push((id.to_owned(), turns.clone()));
        }
        if let Some(row) = fetched.rows.iter_mut().find(|row| row.id == id) {
            apply_turns(row, turns, mode, me, cfg);
        }
    }
    settle_derived_turns(fetched, &ids, &answers, me, cfg);
    // A row the answer moved (Action → Await, Done → Todo) takes the place
    // its new group gives it, by the view's own order: sorting by group
    // alone would leave it at the group's edge, ahead of rows the view puts
    // first. All open is ordered by time, not group, and stays as it was.
    fetched.rows.sort_by(board_order(mode, all_repos));
}

/// Count a PR's unresolved threads by who spoke last: yours when your
/// comment is the latest, returned when you opened the thread and someone
/// else answered last — and when the newest of those answers was made.
pub(crate) fn turns_of(node: &serde_json::Value, me: &str) -> Turns {
    let author = |thread: &serde_json::Value, edge: &str| -> Option<String> {
        thread
            .pointer(&format!("/{edge}/nodes/0/author/login"))
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
    };
    let answered_at = |thread: &serde_json::Value| -> Option<String> {
        thread
            .pointer("/latest/nodes/0/createdAt")
            .and_then(serde_json::Value::as_str)
            .filter(|at| !at.is_empty())
            .map(str::to_owned)
    };
    let mut turns = Turns::default();
    for thread in node
        .pointer("/reviewThreads/nodes")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
    {
        if thread
            .get("isResolved")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(true)
        {
            continue;
        }
        let latest = author(thread, "latest");
        let opened = author(thread, "opened");
        if latest.as_deref() == Some(me) {
            turns.replied += 1;
        } else if opened.as_deref() == Some(me) && latest.is_some() {
            turns.returned += 1;
            if let Some(at) = answered_at(thread) {
                if turns
                    .returned_at
                    .as_deref()
                    .is_none_or(|known| at.as_str() > known)
                {
                    turns.returned_at = Some(at);
                }
            }
        }
    }
    turns
}

/// All open for one repository, with `filter`'s labels and authors matched by
/// GitHub rather than among the loaded rows, so the count, the first page, and
/// Load more all cover the whole repository. Page one only, like
/// [`fetch_view`]: [`PAGE_SIZE`] rows (or fewer, [`PageSize`]), further
/// pages through [`fetch_more_board`], at most [`MAX_PAGES_PER_ALIAS`].
pub fn fetch_all_open(
    transport: &dyn GithubTransport,
    repo: &str,
    me: &str,
    cfg: &BoardConfig,
    filter: &RemoteFilter,
    tracked: Tracked<'_>,
    pages: PageSize,
) -> Result<BoardFetch, GhError> {
    let mut fetched = fetch_scoped(
        transport,
        Mode::AllOpen,
        &BoardScope::Repository(repo.to_owned()),
        me,
        cfg,
        tracked,
        filter,
        pages,
        &mut |_| {},
    )?;
    settle_turns(
        transport,
        Mode::AllOpen,
        false,
        me,
        cfg,
        &mut fetched,
        &mut |_| {},
    );
    Ok(fetched)
}

/// One page-one operation, and when GitHub gives up on it (see
/// [`GhError::is_query_timeout`]) the same operation with fewer rows
/// ([`step_down`]: [`SMALL_PAGE_SIZE`], itself sent twice if need be by
/// [`send_with_ids`], then [`TINY_PAGE_SIZE`] once). Still one request per
/// refresh when GitHub answers (two for the Review queue across all
/// repositories); more when it did not, and then the view remembers. A
/// smaller page carries at most [`SMALL_PAGE_TRACKED_ROWS`] followed PRs'
/// rows.
#[allow(clippy::too_many_arguments)]
fn fetch_scoped(
    transport: &dyn GithubTransport,
    mode: Mode,
    scope: &BoardScope,
    me: &str,
    cfg: &BoardConfig,
    tracked: Tracked<'_>,
    filter: &RemoteFilter,
    pages: PageSize,
    progress: &mut dyn FnMut(FetchProgress),
) -> Result<BoardFetch, GhError> {
    let full = tracked.rows.len().min(SMALL_PAGE_TRACKED_ROWS);
    let status: Vec<String> = tracked
        .status
        .iter()
        .chain(&tracked.rows[full..])
        .cloned()
        .collect();
    let reduced = Tracked {
        rows: &tracked.rows[..full],
        status: &status,
    };
    step_down(pages, PAGE_SIZE, |first, retry| {
        let tracked = if first < PAGE_SIZE { reduced } else { tracked };
        fetch_scoped_sized(
            transport, mode, scope, me, cfg, tracked, filter, first, retry, progress,
        )
    })
}

#[allow(clippy::too_many_arguments)]
fn fetch_scoped_sized(
    transport: &dyn GithubTransport,
    mode: Mode,
    scope: &BoardScope,
    me: &str,
    cfg: &BoardConfig,
    tracked: Tracked<'_>,
    filter: &RemoteFilter,
    first: u8,
    retry: bool,
    progress: &mut dyn FnMut(FetchProgress),
) -> Result<BoardFetch, GhError> {
    if mode == Mode::AllOpen && scope.is_all() {
        return Err(GhError::NeedsRepository);
    }
    let split_review = mode == Mode::Review && scope.is_all();
    progress(FetchProgress::Step {
        step: if split_review {
            FetchStep::ReviewRequested
        } else {
            FetchStep::Search
        },
        retry,
    });
    let repo = scope.fallback_repo();
    // `owner/name` or nothing: a scope that is not one would skip the
    // repository check and read as an empty board instead of a missing one.
    let scope_repository = scope
        .repository()
        .map(|repo| match repo.split_once('/') {
            Some((owner, name)) if !owner.is_empty() && !name.is_empty() && !name.contains('/') => {
                Ok((owner, name))
            }
            _ => Err(GhError::RepositoryNotFound(repo.to_owned())),
        })
        .transpose()?;
    let initial_operation = |base: &str| -> Result<String, GhError> {
        let mut query = with_page_size(base, first);
        if scope_repository.is_some() {
            query = with_scope_repository(&query)?;
        }
        if !tracked.rows.is_empty() {
            query = with_tracked_nodes(&query)?;
        }
        with_tracked_status_nodes(&query, tracked.status)
    };
    let with_scope_variables = |mut variables: Vec<(&'static str, String)>| {
        if let Some((owner, name)) = scope_repository {
            variables.push(("scopeOwner", owner.to_owned()));
            variables.push(("scopeName", name.to_owned()));
        }
        variables
    };
    let request = |query: &str, variables: &[(&'static str, String)]| {
        let variables: Vec<(&str, &str)> = variables
            .iter()
            .map(|(key, value)| (*key, value.as_str()))
            .collect();
        let mut body = send_with_ids(transport, query, &variables, tracked.rows, first)?;
        if let Some(error) = scope_repository_error(&body, repo) {
            return Err(error);
        }
        let access = tolerate_access_errors(&mut body);
        Ok((body, access))
    };
    match mode {
        Mode::Authored => {
            let search = scope_search_string(scope, mode, me, cfg);
            let (body, access) = request(
                &initial_operation(PR_SEARCH_QUERY)?,
                &with_scope_variables(vec![("q", search), ("who", me.to_owned())]),
            )?;
            let truncated = body
                .pointer("/data/search/pageInfo/hasNextPage")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            let (prs, rate) = parse_search_response(&body)?;
            let pagination = BoardPagination {
                authored: AliasCursor::from_page(page_info(&body, "search")),
                ..Default::default()
            };
            Ok(BoardFetch {
                rows: if scope.is_all() {
                    derive_involving_rows(&prs, repo, me, cfg)
                } else {
                    derive_rows(&prs, mode, repo, me, cfg)
                },
                rate,
                truncated,
                pagination,
                tracked: derive_followed(&body, tracked, repo, me, cfg),
                access,
                total: issue_count(&body, "search"),
            })
        }
        Mode::AllOpen => {
            let search = all_open_search_string(repo, &filter.qualifiers());
            let (body, access) = request(
                &initial_operation(&with_requested_ids(PR_SEARCH_QUERY)?)?,
                &with_scope_variables(vec![
                    ("q", search.clone()),
                    // The review queue's own search, unfiltered: a review
                    // asked of you stays one whatever the chips say.
                    ("requested", search_string(Mode::Review, repo, me)),
                    ("who", me.to_owned()),
                ]),
            )?;
            let (prs, rate) = parse_search_response(&body)?;
            let page = page_info(&body, "search");
            let requested = requested_ids(&body);
            // My PRs and the review queue read from the same nodes, for a
            // front end to show on a switch (`take_other_views`): only for
            // a whole repository without chips, the requested search answered.
            let derived = (scope_repository.is_some()
                && search == all_open_search_string(repo, "")
                && body
                    .pointer("/data/requested/nodes")
                    .is_some_and(serde_json::Value::is_array))
            .then(|| {
                let mut views = DerivedViews::default();
                views.add_page(&prs, &requested, repo, me, cfg);
                std::sync::Arc::new(views)
            });
            Ok(BoardFetch {
                rows: derive_all_open_rows(&prs, repo, me, cfg, &requested),
                rate,
                truncated: page.has_next_page,
                pagination: BoardPagination {
                    authored: AliasCursor::from_page(page),
                    search: Some(search),
                    requested_ids: requested,
                    derived,
                    ..Default::default()
                },
                tracked: derive_followed(&body, tracked, repo, me, cfg),
                access,
                total: issue_count(&body, "search"),
            })
        }
        Mode::Review => {
            let requested_search = scope_search_string(scope, mode, me, cfg);
            let available_search = scope_available_search_string(scope, me);
            let (body, access, parsed) = if scope.is_all() {
                // Across all repositories the two searches go as two
                // requests, in order: with every field a PR carries, both in
                // one request ran at 85–100 % of GitHub's cut-off and failed
                // one run in three, each alone at about half of it (measured
                // 2026-10-06; Oliver, 2026-10-07). Followed PRs ride on the
                // first. A half GitHub gives up on fails the refresh, as one
                // request did: the view keeps what it had, with the reason.
                let (body, access) = request(
                    &initial_operation(REVIEW_REQUESTED_QUERY)?,
                    &[("requested", requested_search), ("who", me.to_owned())],
                )?;
                let (requested, requested_page, rate) = parse_alias_response(&body, "requested")?;
                // The first half is most of what the queue is for: show it
                // while GitHub searches for the second.
                let (rows, overflow) = review_rows(&requested, &[], repo, me, cfg, true);
                progress(FetchProgress::Rows(Box::new(BoardFetch {
                    rows,
                    rate: rate.clone(),
                    truncated: requested_page.has_next_page || overflow,
                    pagination: BoardPagination {
                        requested: AliasCursor::from_page(requested_page.clone()),
                        ..Default::default()
                    },
                    tracked: derive_followed(&body, tracked, repo, me, cfg),
                    access,
                    total: None,
                })));
                progress(FetchProgress::Step {
                    step: FetchStep::ReviewAvailable,
                    retry,
                });
                let mut second = send_with_ids(
                    transport,
                    &with_page_size(REVIEW_AVAILABLE_QUERY, first),
                    &[("available", &available_search), ("who", me)],
                    &[],
                    first,
                )?;
                let access = access.plus(tolerate_access_errors(&mut second));
                let (available, available_page, later_rate) =
                    parse_alias_response(&second, "available")?;
                let parsed = ReviewSearchResult {
                    requested,
                    available,
                    // The later request's budget is the current one.
                    rate: later_rate.or(rate),
                    truncated: requested_page.has_next_page || available_page.has_next_page,
                    requested_page,
                    available_page,
                };
                (body, access, parsed)
            } else {
                let (body, access) = request(
                    &initial_operation(REVIEW_SEARCH_QUERY)?,
                    &with_scope_variables(vec![
                        ("requested", requested_search),
                        ("available", available_search),
                        ("who", me.to_owned()),
                    ]),
                )?;
                let parsed = parse_review_response(&body)?;
                (body, access, parsed)
            };
            let (rows, overflow) = review_rows(
                &parsed.requested,
                &parsed.available,
                repo,
                me,
                cfg,
                scope.is_all(),
            );
            Ok(BoardFetch {
                rows,
                rate: parsed.rate,
                truncated: parsed.truncated || overflow,
                pagination: BoardPagination {
                    requested: AliasCursor::from_page(parsed.requested_page),
                    available: AliasCursor::from_page(parsed.available_page),
                    ..Default::default()
                },
                tracked: derive_followed(&body, tracked, repo, me, cfg),
                access,
                total: None,
            })
        }
    }
}

/// The review queue's rows from its two searches: requested first, then the
/// PRs open to review that ask nobody, each PR once and never your own,
/// bounded, in the view's order. True when the bound cut rows.
fn review_rows(
    requested: &[RawPr],
    available: &[RawPr],
    repo: &str,
    me: &str,
    cfg: &BoardConfig,
    all_repos: bool,
) -> (Vec<BoardRow>, bool) {
    let mut seen = HashSet::new();
    let mut rows = Vec::new();
    for pr in requested.iter().filter(|pr| !is_own_pr(pr, me)) {
        if seen.insert(pr_identity(pr, repo)) {
            rows.push(derive_review_row(
                pr,
                repo,
                me,
                cfg,
                QueueProvenance::Requested,
            ));
        }
    }
    for pr in available
        .iter()
        .filter(|pr| !is_own_pr(pr, me) && pr.review_requests.total_count == 0)
    {
        if seen.insert(pr_identity(pr, repo)) {
            rows.push(derive_review_row(
                pr,
                repo,
                me,
                cfg,
                QueueProvenance::Available,
            ));
        }
    }
    let overflow = rows.len() > MAX_EXPANDED_BOARD_ROWS;
    rows.truncate(MAX_EXPANDED_BOARD_ROWS);
    rows.sort_by(board_order(Mode::Review, all_repos));
    infer_branch_stacks(&mut rows);
    (rows, overflow)
}

/// The full rows of `tracked.rows`, then the states of `tracked.status`.
fn derive_followed(
    body: &serde_json::Value,
    tracked: Tracked<'_>,
    repo: &str,
    me: &str,
    cfg: &BoardConfig,
) -> Vec<TrackedPr> {
    let mut followed = derive_tracked(body, tracked.rows, repo, me, cfg);
    followed.extend(tracked_statuses(
        body,
        "/data/trackedStatus",
        tracked.status,
    ));
    followed
}

fn derive_tracked(
    body: &serde_json::Value,
    requested_ids: &[String],
    repo: &str,
    me: &str,
    cfg: &BoardConfig,
) -> Vec<TrackedPr> {
    let nodes = body
        .pointer("/data/tracked")
        .and_then(serde_json::Value::as_array);
    requested_ids
        .iter()
        .enumerate()
        .map(|(index, requested_id)| {
            let raw = nodes
                .and_then(|nodes| nodes.get(index))
                .filter(|value| !value.is_null())
                .and_then(|value| serde_json::from_value::<RawPr>(value.clone()).ok());
            match raw {
                None => TrackedPr {
                    pr_id: requested_id.clone(),
                    status: TrackedPrStatus::Inaccessible,
                    row: None,
                },
                Some(raw) => {
                    let status = if raw.merged {
                        TrackedPrStatus::Merged
                    } else if raw.state == Some(PrState::Closed) {
                        TrackedPrStatus::Closed
                    } else {
                        TrackedPrStatus::Open
                    };
                    TrackedPr {
                        pr_id: pr_identity(&raw, repo),
                        status,
                        // Someone else's PR reads as it does in Involving me.
                        row: Some(derive_involving_row(&raw, repo, me, cfg)),
                    }
                }
            }
        })
        .collect()
}

/// Fetch one user-requested page for each alias that still has a usable cursor.
/// Exhausted aliases are omitted from the GraphQL operation. The returned value
/// is independent, so callers can retain all prior rows/cursors on any error.
pub fn fetch_more_board(
    transport: &dyn GithubTransport,
    mode: Mode,
    repo: &str,
    me: &str,
    cfg: &BoardConfig,
    current: &BoardFetch,
) -> Result<BoardFetch, GhError> {
    fetch_more_board_scoped(
        transport,
        mode,
        &BoardScope::Repository(repo.to_owned()),
        me,
        cfg,
        current,
    )
}

pub fn fetch_more_board_scoped(
    transport: &dyn GithubTransport,
    mode: Mode,
    scope: &BoardScope,
    me: &str,
    cfg: &BoardConfig,
    current: &BoardFetch,
) -> Result<BoardFetch, GhError> {
    let step = FetchStep::MorePages {
        loaded: u32::try_from(current.rows.len()).unwrap_or(u32::MAX),
        total: current.total,
    };
    let mut fetched = next_page(transport, mode, scope, me, cfg, current, step, &mut |_| {})?;
    // The rows already settled keep their turns; only the page's new rows ask.
    settle_turns(
        transport,
        mode,
        scope.is_all(),
        me,
        cfg,
        &mut fetched,
        &mut |_| {},
    );
    Ok(fetched)
}

fn fetch_more_sized(
    transport: &dyn GithubTransport,
    mode: Mode,
    scope: &BoardScope,
    me: &str,
    cfg: &BoardConfig,
    current: &BoardFetch,
    first: u8,
) -> Result<BoardFetch, GhError> {
    let repo = scope.fallback_repo();
    let mut next = current.clone();
    match mode {
        Mode::Authored => {
            if !next
                .pagination
                .authored
                .can_load(next.pagination.page_cap())
            {
                return Ok(next);
            }
            let search = scope_search_string(scope, mode, me, cfg);
            let cursor = next.pagination.authored.end_cursor.clone().unwrap();
            let mut body = send_with_ids(
                transport,
                &with_page_size(PR_SEARCH_PAGE_QUERY, first),
                &[("q", &search), ("after", &cursor), ("who", me)],
                &[],
                first,
            )?;
            next.access = next.access.plus(tolerate_access_errors(&mut body));
            let (prs, rate) = parse_search_response(&body)?;
            next.pagination.authored.update(page_info(&body, "search"));
            next.total = issue_count(&body, "search").or(next.total);
            if scope.is_all() {
                merge_involving(&mut next.rows, &prs, repo, me, cfg);
            } else {
                merge_authored(&mut next.rows, &prs, repo, me, cfg);
            }
            next.rate = rate;
        }
        Mode::AllOpen => {
            let Some(search) = next.pagination.search.clone() else {
                return Ok(next);
            };
            if !next
                .pagination
                .authored
                .can_load(next.pagination.page_cap())
            {
                return Ok(next);
            }
            let cursor = next.pagination.authored.end_cursor.clone().unwrap();
            let mut body = send_with_ids(
                transport,
                &with_page_size(PR_SEARCH_PAGE_QUERY, first),
                &[("q", &search), ("after", &cursor), ("who", me)],
                &[],
                first,
            )?;
            next.access = next.access.plus(tolerate_access_errors(&mut body));
            let (prs, rate) = parse_search_response(&body)?;
            next.pagination.authored.update(page_info(&body, "search"));
            next.total = issue_count(&body, "search").or(next.total);
            let requested = std::mem::take(&mut next.pagination.requested_ids);
            merge_all_open(&mut next.rows, &prs, repo, me, cfg, &requested);
            if let Some(views) = next.pagination.derived.as_mut() {
                std::sync::Arc::make_mut(views).add_page(&prs, &requested, repo, me, cfg);
            }
            if let Some(held) = &mut next.pagination.cold_all_open_rows {
                *held = next.rows.len();
            }
            next.pagination.requested_ids = requested;
            next.rate = rate;
        }
        Mode::Review => {
            let requested = next
                .pagination
                .requested
                .can_load(next.pagination.page_cap());
            let available = next
                .pagination
                .available
                .can_load(next.pagination.page_cap());
            if !requested && !available {
                return Ok(next);
            }
            let requested_search = scope_search_string(scope, mode, me, cfg);
            let available_search = scope_available_search_string(scope, me);
            let mut requested_prs = Vec::new();
            let mut available_prs = Vec::new();
            if requested && available && scope.is_all() {
                // Across all repositories a page goes as page one does: two
                // requests, in order, each alone at about half of GitHub's
                // cut-off (Oliver, 2026-10-07). The second failing fails the
                // Load more, with the first page's rows already folded in.
                for alias in ["requested", "available"] {
                    let (query, search, cursor) = if alias == "requested" {
                        (
                            REVIEW_REQUESTED_PAGE_QUERY,
                            &requested_search,
                            next.pagination.requested.end_cursor.clone().unwrap(),
                        )
                    } else {
                        (
                            REVIEW_AVAILABLE_PAGE_QUERY,
                            &available_search,
                            next.pagination.available.end_cursor.clone().unwrap(),
                        )
                    };
                    let mut body = send_with_ids(
                        transport,
                        &with_page_size(query, first),
                        &[(alias, search), ("after", &cursor), ("who", me)],
                        &[],
                        first,
                    )?;
                    next.access = next.access.plus(tolerate_access_errors(&mut body));
                    let (prs, page, rate) = parse_alias_response(&body, alias)?;
                    if alias == "requested" {
                        requested_prs = prs;
                        next.pagination.requested.update(page);
                    } else {
                        available_prs = prs;
                        next.pagination.available.update(page);
                    }
                    // The later request's budget is the current one.
                    next.rate = rate.or(next.rate);
                }
            } else if requested && available {
                let rc = next.pagination.requested.end_cursor.clone().unwrap();
                let ac = next.pagination.available.end_cursor.clone().unwrap();
                let mut body = send_with_ids(
                    transport,
                    &with_page_size(REVIEW_BOTH_PAGE_QUERY, first),
                    &[
                        ("requested", &requested_search),
                        ("requestedAfter", &rc),
                        ("available", &available_search),
                        ("availableAfter", &ac),
                        ("who", me),
                    ],
                    &[],
                    first,
                )?;
                next.access = next.access.plus(tolerate_access_errors(&mut body));
                let parsed = parse_review_response(&body)?;
                requested_prs = parsed.requested;
                available_prs = parsed.available;
                next.pagination.requested.update(parsed.requested_page);
                next.pagination.available.update(parsed.available_page);
                next.rate = parsed.rate;
            } else {
                let (query, alias, search, cursor) = if requested {
                    (
                        REVIEW_REQUESTED_PAGE_QUERY,
                        "requested",
                        &requested_search,
                        next.pagination.requested.end_cursor.clone().unwrap(),
                    )
                } else {
                    (
                        REVIEW_AVAILABLE_PAGE_QUERY,
                        "available",
                        &available_search,
                        next.pagination.available.end_cursor.clone().unwrap(),
                    )
                };
                let mut body = send_with_ids(
                    transport,
                    &with_page_size(query, first),
                    &[(alias, search), ("after", &cursor), ("who", me)],
                    &[],
                    first,
                )?;
                next.access = next.access.plus(tolerate_access_errors(&mut body));
                let (prs, page, rate) = parse_alias_response(&body, alias)?;
                if requested {
                    requested_prs = prs;
                    next.pagination.requested.update(page);
                } else {
                    available_prs = prs;
                    next.pagination.available.update(page);
                }
                next.rate = rate;
            }
            merge_review(
                &mut next.rows,
                &requested_prs,
                &available_prs,
                repo,
                me,
                cfg,
            );
        }
    }
    next.truncated = next.pagination.truncated(mode);
    Ok(next)
}

fn scope_search_string(scope: &BoardScope, mode: Mode, me: &str, cfg: &BoardConfig) -> String {
    match scope {
        BoardScope::AllRepositories if mode == Mode::Authored && cfg.authored_only => {
            global_authored_search_string(me)
        }
        BoardScope::AllRepositories => global_search_string(mode, me),
        BoardScope::Repository(repo) => crate::github::query::search_string(mode, repo, me),
    }
}

fn scope_available_search_string(scope: &BoardScope, me: &str) -> String {
    match scope {
        BoardScope::AllRepositories => global_available_search_string(me),
        BoardScope::Repository(repo) => available_search_string(repo, me),
    }
}

/// Fold a Load more page into the rows already loaded: `insert` puts the
/// page's rows into the map by identity (replacing or keeping what is there,
/// as the view needs), then the board is sorted by `order` and cut to `limit`.
fn merge_by_identity(
    rows: &mut Vec<BoardRow>,
    insert: impl FnOnce(&mut HashMap<String, BoardRow>),
    order: impl FnMut(&BoardRow, &BoardRow) -> std::cmp::Ordering,
    limit: usize,
) {
    let mut by_id: HashMap<String, BoardRow> = rows.drain(..).map(|r| (r.id.clone(), r)).collect();
    insert(&mut by_id);
    *rows = by_id.into_values().collect();
    rows.sort_by(order);
    rows.truncate(limit);
    infer_branch_stacks(rows);
}

pub(super) fn merge_authored(
    rows: &mut Vec<BoardRow>,
    prs: &[RawPr],
    repo: &str,
    me: &str,
    cfg: &BoardConfig,
) {
    merge_by_identity(
        rows,
        |by_id| {
            for pr in prs {
                by_id.insert(
                    pr_identity(pr, repo),
                    derive_row(pr, Mode::Authored, repo, me, cfg),
                );
            }
        },
        board_order(Mode::Authored, false),
        MAX_BOARD_ROWS * MAX_PAGES_PER_ALIAS as usize,
    );
}

fn merge_involving(
    rows: &mut Vec<BoardRow>,
    prs: &[RawPr],
    repo: &str,
    me: &str,
    cfg: &BoardConfig,
) {
    merge_by_identity(
        rows,
        |by_id| {
            for pr in prs {
                by_id.insert(
                    pr_identity(pr, repo),
                    derive_involving_row(pr, repo, me, cfg),
                );
            }
        },
        board_order(Mode::Authored, true),
        MAX_BOARD_ROWS * MAX_PAGES_PER_ALIAS as usize,
    );
}

fn merge_all_open(
    rows: &mut Vec<BoardRow>,
    prs: &[RawPr],
    repo: &str,
    me: &str,
    cfg: &BoardConfig,
    requested: &[String],
) {
    merge_by_identity(
        rows,
        |by_id| {
            for pr in prs {
                by_id.insert(
                    pr_identity(pr, repo),
                    derive_all_open_row(pr, repo, me, cfg, requested),
                );
            }
        },
        most_recently_updated_first,
        ALL_OPEN_LIMIT,
    );
}

pub(super) fn merge_review(
    rows: &mut Vec<BoardRow>,
    requested: &[RawPr],
    available: &[RawPr],
    repo: &str,
    me: &str,
    cfg: &BoardConfig,
) {
    merge_by_identity(
        rows,
        |by_id| {
            for pr in available
                .iter()
                .filter(|pr| !is_own_pr(pr, me) && pr.review_requests.total_count == 0)
            {
                by_id.entry(pr_identity(pr, repo)).or_insert_with(|| {
                    derive_review_row(pr, repo, me, cfg, QueueProvenance::Available)
                });
            }
            // Requested provenance wins even when the broad alias produced it earlier.
            for pr in requested.iter().filter(|pr| !is_own_pr(pr, me)) {
                by_id.insert(
                    pr_identity(pr, repo),
                    derive_review_row(pr, repo, me, cfg, QueueProvenance::Requested),
                );
            }
        },
        board_order(Mode::Review, false),
        MAX_BOARD_ROWS * MAX_PAGES_PER_ALIAS as usize * 2,
    );
}
