//! Hand-written protocol responses, never captured account or project data.
use std::sync::Arc;

use prmarmot_core::board::{
    BoardConfig, BoardFetch, BoardScope, Category, Ci, MergeState, Mode, QueueProvenance,
    ReviewDecision, Tracked, TrackedPrStatus,
};
use prmarmot_core::github::{GhError, GithubTransport};
use prmarmot_core::gitlab::{valid_group_path, valid_project_path, GitlabProvider};
use prmarmot_core::provider::Provider;
use serde_json::{json, Value};

const PROJECT: &str = "forge/tools/widget";
const ID: &str = "gid://gitlab/MergeRequest/101";

fn mr() -> Value {
    serde_json::from_str(include_str!("fixtures/gitlab.json")).unwrap()
}
fn project() -> BoardScope {
    BoardScope::Repository(PROJECT.into())
}
fn page(rows: Vec<Value>, next: Option<&str>) -> Value {
    json!({"data":{"scope":{"prs":{"count":rows.len(), "nodes":rows,"pageInfo":{"hasNextPage":next.is_some(),"endCursor":next}}}}})
}
fn version() -> Value {
    json!({"data":{"metadata":{"version":"19.7.0-pre","enterprise":true}}})
}

struct Mock<F>(F);
impl<F> GithubTransport for Mock<F>
where
    F: Fn(&str, &[(&str, &str)]) -> Result<Value, GhError> + Send + Sync,
{
    fn graphql(&self, q: &str, vars: &[(&str, &str)]) -> Result<Value, GhError> {
        (self.0)(q, vars)
    }
}
fn provider(
    f: impl Fn(&str, &[(&str, &str)]) -> Result<Value, GhError> + Send + Sync + 'static,
) -> GitlabProvider {
    GitlabProvider::new(Arc::new(Mock(f)))
}
fn view(
    p: &GitlabProvider,
    mode: Mode,
    scope: &BoardScope,
    me: &str,
) -> Result<BoardFetch, GhError> {
    p.fetch_view(
        mode,
        scope,
        me,
        &BoardConfig::default(),
        &Default::default(),
        Tracked::default(),
        false,
    )
}
fn note(thread: &str, first: &str, last: &str, at: &str) -> Value {
    json!({"createdAt":at,"author":{"username":last},"position":{"filePath":"src/part.rs"},"discussion":{"id":thread,"resolvable":true,"resolved":false,"notes":{"nodes":[{"author":{"username":first}}]}}})
}

#[test]
fn authored_facts_use_project_identity_and_keep_expensive_reads_out_of_search() {
    let p = provider(|q, vars| {
        Ok(if q.contains("GitlabVersion") {
            version()
        } else if q.contains("GitlabAuthored") {
            assert!(
                q.contains("authorUsername: $me")
                    && vars.contains(&("me", "robin"))
                    && vars.contains(&("path", PROJECT))
            );
            assert!(!q.contains("diffStatsSummary") && !q.contains("notes("));
            page(vec![mr()], None)
        } else if q.contains("GitlabSize") {
            assert!(q.contains("iids:") && vars.contains(&("iid0", "7")));
            json!({"data":{"project":{"mergeRequests":{"nodes":[{"id":ID,"diffStatsSummary":{"additions":13,"deletions":2,"fileCount":4}}]}}}})
        } else {
            assert!(q.contains("GitlabTurns") && vars.contains(&("id0", ID)));
            json!({"data":{"mr0":{"id":ID,"notes":{"nodes":[note("a","sam","robin","2026-02-01T09:00:00Z"),note("a","sam","sam","2026-02-01T08:00:00Z"),note("b","lee","lee","2026-02-01T07:00:00Z")]}}}})
        })
    });
    let b = view(&p, Mode::Authored, &project(), "robin").unwrap();
    let r = &b.rows[0];
    assert_eq!((&*r.id, r.number, &*r.repo), (ID, 7, PROJECT));
    assert_eq!(&r.url, mr()["webUrl"].as_str().unwrap());
    assert!(r.conflict && r.bug && r.agent && !r.mergeable_unknown);
    assert_eq!(r.ci, Ci::Fail);
    assert_eq!(r.failed_checks.len(), 1);
    assert_eq!(
        r.failed_checks[0].url.as_deref(),
        Some("https://gitlab.example.test/dev/widget-fork/-/jobs/99")
    );
    assert_eq!(r.requested, ["lee"]);
    assert_eq!(r.labels, ["bug", "type::normal"]);
    assert_eq!(r.review_decision, Some(ReviewDecision::ChangesRequested));
    assert!(
        r.note.contains("sam")
            && r.note.contains("lint")
            && r.note.contains("1 approval still required"),
        "{}",
        r.note
    );
    assert_eq!((r.unresolved, r.replied(), r.awaiting_you()), (2, 1, 1));
    assert_eq!(r.unresolved_paths, ["src/part.rs"]);
    assert_eq!(
        r.size.map(|s| (s.additions, s.deletions, s.changed_files)),
        Some((13, 2, 4))
    );
    let stack = r.stack.as_ref().unwrap();
    assert_eq!(
        (stack.number, stack.size, stack.position, stack.branch),
        (3, 2, Some(2), None)
    );
    assert!(r.waiting_since.is_none() && r.commits_since_review.is_none() && b.rate.is_none());
}

#[test]
fn scoped_queue_and_personal_queue_do_not_invent_turns_or_instance_wide_availability() {
    for scoped in [true, false] {
        let p = provider(move |q, vars| {
            Ok(if q.contains("GitlabVersion") {
                version()
            } else if q.contains("GitlabRequested") {
                if scoped {
                    assert!(
                        q.contains("includeSubgroups: true")
                            && q.contains("group(fullPath:")
                            && q.contains("reviewerUsername: $me")
                            && vars.contains(&("path", "forge/tools"))
                    );
                } else {
                    assert!(
                        q.contains("currentUser")
                            && q.contains("reviewRequestedMergeRequests")
                            && vars.is_empty()
                    );
                }
                page(vec![mr()], None)
            } else if q.contains("GitlabAvailable") {
                assert!(
                    scoped
                        && q.contains("reviewerWildcardId: NONE")
                        && q.contains("not: { authorUsername: $me }")
                        && q.contains("draft: false")
                );
                let mut available = mr();
                available["id"] = json!("gid://gitlab/MergeRequest/199");
                available["reviewers"] = json!({"nodes":[]});
                available["changeRequesters"] = Value::Null;
                page(vec![available], None)
            } else if q.contains("GitlabTurns") {
                let mut notes = vec![note("a", "sam", "robin", "2026-02-02T10:30:00Z")];
                if scoped {
                    notes.push(note("b", "lee", "robin", "2026-02-02T11:00:00Z"));
                }
                json!({"data":{"mr0":{"id":ID,"notes":{"nodes":notes}}}})
            } else {
                assert!(q.contains("GitlabSize"));
                json!({"data":{"project":null}})
            })
        });
        let scope = if scoped {
            BoardScope::Repository("group:forge/tools".into())
        } else {
            BoardScope::AllRepositories
        };
        let rows = view(&p, Mode::Review, &scope, "sam").unwrap().rows;
        assert_eq!(rows.len(), if scoped { 2 } else { 1 });
        let r = &rows[0];
        assert_eq!(r.queue_provenance, Some(QueueProvenance::Requested));
        if scoped {
            assert_eq!(
                (r.category, r.returned(), r.waiting_since.as_deref()),
                (Category::Todo, 1, Some("2026-02-02T10:30:00Z"))
            );
            assert_eq!(rows[1].category, Category::Available);
        } else {
            assert_eq!(r.category, Category::Done);
            assert!(
                r.turns.is_none(),
                "a missing open thread must not clear a turn"
            );
        }
    }
}

#[test]
fn a_partial_timeout_or_503_retries_without_consuming_the_failed_cursor() {
    for partial in [true, false] {
        let p = provider(move |q, vars| {
            if q.contains("GitlabVersion") {
                return Ok(version());
            }
            if q.contains("GitlabSize") {
                return Ok(json!({"data":{"project":null}}));
            }
            assert!(q.contains("GitlabAllOpen"));
            if q.contains("sort: UPDATED_DESC, first: 60") {
                return if partial {
                    let mut bad = page(vec![mr()], Some("wrong"));
                    bad["errors"] = json!([{"message":"Timeout on MergeRequest.title"}]);
                    Ok(bad)
                } else {
                    Err(GhError::Http {
                        status: 503,
                        message: "busy".into(),
                    })
                };
            }
            assert!(q.contains("sort: UPDATED_DESC, first: 30"));
            if vars.contains(&("after", "kept")) {
                return Ok(page(vec![mr()], None));
            }
            assert!(vars.iter().all(|(k, _)| *k != "after"));
            Ok(page(vec![], Some("kept")))
        });
        let b = view(&p, Mode::AllOpen, &project(), "").unwrap();
        assert!(b.rows.is_empty() && b.truncated && b.pagination.small_pages());
        assert!(p
            .fetch_more(
                Mode::AllOpen,
                &BoardScope::AllRepositories,
                "",
                &Default::default(),
                &b
            )
            .is_err());
        let next = p
            .fetch_more(Mode::AllOpen, &project(), "", &BoardConfig::default(), &b)
            .unwrap();
        assert_eq!(next.rows.len(), 1);
        assert!(!next.truncated && !next.pagination.can_load_more(Mode::AllOpen));
    }
}

#[test]
fn old_community_hosts_and_unknown_schema_do_not_claim_paid_or_unchecked_facts() {
    for known in [true, false] {
        let p = provider(move |q, _| {
            Ok(if q.contains("GitlabVersion") {
                if known {
                    json!({"data":{"metadata":{"version":"17.5.1","enterprise":false}}})
                } else {
                    json!({"data":{"metadata":null}})
                }
            } else if q.contains("GitlabSize") {
                json!({"errors":[{"message":"Timeout on DiffStatsSummary"}]})
            } else if q.contains(" stack {") {
                assert!(!known);
                json!({"errors":[{"message":"Field 'stack' doesn't exist on type 'MergeRequest'","extensions":{"code":"undefinedField","typeName":"MergeRequest","fieldName":"stack"}}]})
            } else {
                assert!(q.contains("GitlabAuthored") && q.contains("authoredMergeRequests"));
                if known {
                    for absent in [
                        "approvalsLeft",
                        "changeRequesters(",
                        "resolvableDiscussionsCount",
                        "reviewState updatedAt",
                    ] {
                        assert!(!q.contains(absent), "{absent}");
                    }
                }
                let mut pr = mr();
                for key in [
                    "stack",
                    "changeRequesters",
                    "approvalsLeft",
                    "approvalsRequired",
                    "resolvableDiscussionsCount",
                    "resolvedDiscussionsCount",
                ] {
                    pr.as_object_mut().unwrap().remove(key);
                }
                pr["approved"] = json!(true);
                pr["approvedBy"] = json!({"nodes":[]});
                pr["reviewers"] = json!({"nodes":[]});
                pr["detailedMergeStatus"] = json!("UNCHECKED");
                pr["headPipeline"]["status"] = json!("SUCCESS");
                pr["draft"] = json!(true);
                page(vec![pr], None)
            })
        });
        let row = view(&p, Mode::Authored, &BoardScope::AllRepositories, "robin")
            .unwrap()
            .rows
            .remove(0);
        assert_eq!(
            (row.category, row.ci, row.merge_state),
            (Category::Draft, Ci::Pass, Some(MergeState::Unknown))
        );
        assert!(
            row.failed_checks.is_empty()
                && row.mergeable_unknown
                && !row.conflict
                && !row.merge_state_clean()
        );
        assert!(row.note.contains("not checked yet") && !row.note.contains("approved"));
        assert!(
            row.stack.is_none()
                && row.review_decision.is_none()
                && row.unresolved_capped
                && row.size.is_none()
        );
        assert!(!p.capabilities().native_stacks);
    }
}

#[test]
fn resolve_and_track_use_gids_and_do_not_confuse_missing_with_closed() {
    let p = provider(|q, vars| {
        Ok(if q.contains("GitlabVersion") {
            version()
        } else if q.contains("GitlabResolve") {
            assert!(vars.contains(&("path", PROJECT)) && vars.contains(&("iid", "7")));
            json!({"data":{"project":{"mergeRequest":{"id":ID}}}})
        } else {
            assert!(
                q.contains("GitlabTracked")
                    && q.contains("$id0: MergeRequestID!")
                    && vars.contains(&("id0", ID))
            );
            if q.contains("...Facts") {
                json!({"data":{"mr0":mr()}})
            } else {
                json!({"data":{"mr0":{"id":ID,"state":"opened"},"mr1":{"id":"gid://gitlab/MergeRequest/102","state":"merged"},"mr2":null,"mr3":{"id":"gid://gitlab/MergeRequest/104","state":"closed"}}})
            }
        })
    });
    let id = p.resolve_pr(PROJECT, 7).unwrap();
    assert_eq!(id, ID);
    let result = p.fetch_tracked(&[id], "lee", &Default::default()).unwrap();
    assert_eq!(
        result.tracked[0].row.as_ref().unwrap().category,
        Category::Todo
    );
    let ids = (101..=104)
        .map(|i| format!("gid://gitlab/MergeRequest/{i}"))
        .collect::<Vec<_>>();
    let statuses = p
        .fetch_tracked_status(&ids)
        .unwrap()
        .tracked
        .into_iter()
        .map(|t| t.status)
        .collect::<Vec<_>>();
    use TrackedPrStatus::*;
    assert_eq!(statuses, [Open, Merged, Inaccessible, Closed]);
    assert!(p
        .fetch_tracked_status(&["gid://gitlab/Issue/101".into()])
        .is_err());
}

#[test]
fn paging_stops_at_300_per_search_even_when_a_later_page_switches_to_30() {
    let p = provider(|q, vars| {
        if q.contains("GitlabVersion") {
            return Ok(version());
        }
        let after = vars
            .iter()
            .find(|(k, _)| *k == "after")
            .map_or(0, |(_, v)| v.parse::<usize>().unwrap());
        let first = if q.contains("sort: UPDATED_DESC, first: 60") {
            60
        } else {
            30
        };
        if after == 120 && first == 60 {
            return Err(GhError::Http {
                status: 503,
                message: "busy".into(),
            });
        }
        assert!(after + first <= 300);
        Ok(page(vec![], Some(&(after + first).to_string())))
    });
    let b = p
        .fetch_view_with_progress(
            Mode::AllOpen,
            &project(),
            "",
            &Default::default(),
            &Default::default(),
            Tracked::default(),
            false,
            &mut |_| {},
        )
        .unwrap();
    assert!(
        b.truncated
            && !b.pagination.can_load_more(Mode::AllOpen)
            && b.pagination.page_limit_reached(Mode::AllOpen)
    );
    assert!(b.pagination.small_pages());
}

#[test]
fn enrichment_has_fixed_bounds_across_projects_and_a_missing_cursor_stops_paging() {
    let p = provider(|q, vars| {
        Ok(if q.contains("GitlabVersion") {
            version()
        } else if q.contains("GitlabAuthored") {
            let rows = (1..=12)
                .map(|n| {
                    let mut r = mr();
                    r["project"]["fullPath"] = json!(format!("demo/project-{n}"));
                    r["id"] = json!(format!("gid://gitlab/MergeRequest/{n}"));
                    r
                })
                .collect();
            let mut data = page(rows, None);
            data["data"]["scope"]["prs"]["pageInfo"]["hasNextPage"] = json!(true);
            data
        } else if q.contains("GitlabSize") {
            let path = vars.iter().find(|(k, _)| *k == "path").unwrap().1;
            let n = path.strip_prefix("demo/project-").unwrap();
            json!({"data":{"project":{"mergeRequests":{"nodes":[{"id":format!("gid://gitlab/MergeRequest/{n}"),"diffStatsSummary":{"additions":1,"deletions":2,"fileCount":1}}]}}}})
        } else {
            assert!(q.contains("GitlabTurns") && vars.len() <= 4);
            let mut data = json!({});
            for (i, (_, id)) in vars.iter().enumerate() {
                data[format!("mr{i}")] = json!({"id":id,"notes":{"nodes":[note("a","sam","robin","2026-02-02T10:30:00Z"),note("b","lee","lee","2026-02-02T11:30:00Z")]}});
            }
            json!({"data":data})
        })
    });
    let board = view(&p, Mode::Authored, &BoardScope::AllRepositories, "robin").unwrap();
    assert_eq!(board.rows.len(), 12);
    assert_eq!(board.rows.iter().filter(|r| r.size.is_some()).count(), 4);
    assert_eq!(board.rows.iter().filter(|r| r.turns.is_some()).count(), 8);
    assert!(board.truncated && !board.pagination.can_load_more(Mode::Authored));
}

#[test]
fn an_individual_approval_or_completed_review_is_not_aggregate_approval() {
    let p = provider(|q, _| {
        Ok(if q.contains("GitlabVersion") {
            version()
        } else if q.contains("GitlabSize") {
            json!({"data":{"project":null}})
        } else if q.contains("GitlabAvailable") {
            page(vec![], None)
        } else {
            let mut r = mr();
            r["author"]["bot"] = json!(false);
            r["changeRequesters"] = json!({"nodes":[]});
            r["detailedMergeStatus"] = json!("NOT_APPROVED");
            r["headPipeline"] = Value::Null;
            r["resolvedDiscussionsCount"] = r["resolvableDiscussionsCount"].clone();
            r["reviewers"] = json!({"nodes":[{"username":"sam","bot":false,"mergeRequestInteraction":{"reviewState":"REVIEWED"}}]});
            page(vec![r], None)
        })
    });
    let mine = view(&p, Mode::Authored, &project(), "robin")
        .unwrap()
        .rows
        .remove(0);
    assert_eq!(
        (mine.category, mine.review_decision),
        (Category::Await, Some(ReviewDecision::ReviewRequired))
    );
    assert!(!mine.note.contains("approved") && mine.note.contains("1 approval still required"));
    let assigned = view(&p, Mode::Review, &project(), "sam")
        .unwrap()
        .rows
        .remove(0);
    assert_eq!(assigned.category, Category::Done);
    assert!(assigned.note.contains("you reviewed") && !assigned.note.contains("commented"));
}

#[test]
fn only_an_explicit_null_identifies_an_inaccessible_scope() {
    for (data, inaccessible) in [(json!({"scope": null}), true), (json!({}), false)] {
        let p = provider(move |q, _| {
            Ok(if q.contains("GitlabVersion") {
                version()
            } else {
                json!({"data": data})
            })
        });
        let error = view(&p, Mode::AllOpen, &project(), "").unwrap_err();
        assert_eq!(
            error == GhError::GitlabScopeInaccessible(PROJECT.into()),
            inaccessible
        );
    }
}

#[test]
fn anonymous_access_is_not_a_personal_board_and_groups_are_never_all_open_projects() {
    let p = provider(|q, _| {
        assert!(q.contains("GitlabViewer"));
        Ok(json!({"data":{"metadata":null,"currentUser":null}}))
    });
    assert!(p.viewer_login(false).is_err());
    assert!(view(&p, Mode::Review, &project(), "").is_err());
    assert!(view(
        &p,
        Mode::AllOpen,
        &BoardScope::Repository("group:forge".into()),
        ""
    )
    .is_err());
    assert!(p.discover_repos().is_err());
    assert!(
        valid_group_path("forge")
            && !valid_project_path("forge")
            && valid_group_path("forge/tools")
            && valid_project_path(PROJECT)
    );
    for bad in [
        "/forge",
        "forge/../tools",
        "forge/tools//name",
        "forge/tools?name",
        "group:forge/tools",
    ] {
        assert!(!valid_group_path(bad));
        assert!(!valid_project_path(bad));
    }
}
