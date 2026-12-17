//! Hand-written protocol responses, never captured account or project data.
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use prmarmot_core::board::{
    BoardConfig, BoardFetch, BoardScope, Category, Ci, MergeState, Mode, PageSize, QueueProvenance,
    ReviewDecision, Tracked, TrackedPrStatus,
};
use prmarmot_core::github::{GhError, GithubTransport};
use prmarmot_core::gitlab::{valid_group_path, valid_project_path, GitlabProvider};
use prmarmot_core::layout::{layout, LayoutItem, SectionKind, Sort};
use prmarmot_core::provider::Provider;
use serde_json::{json, Value};

const PROJECT: &str = "forge/tools/widget";
const ID: &str = "gid://gitlab/MergeRequest/101";

fn mr() -> Value {
    serde_json::from_str(include_str!("fixtures/gitlab.json")).unwrap()
}
fn project_mr(iid: u64) -> Value {
    json!({
        "id":format!("gid://gitlab/MergeRequest/{}", 100 + iid), "iid":iid.to_string(),
        "project":{"fullPath":PROJECT}, "sourceProject":{"fullPath":PROJECT},
        "sourceBranch":format!("part/{iid}"), "targetBranch":"main",
        "webUrl":format!("https://gitlab.example.test/{PROJECT}/-/merge_requests/{iid}"),
        "title":format!("Part {iid}"), "createdAt":"2026-01-01T10:00:00Z", "draft":false,
        "state":"opened", "author":{"username":"robin"}, "reviewers":{"nodes":[{"username":"lee"}]},
        "detailedMergeStatus":"NOT_APPROVED", "approvalsLeft":1,
        "resolvableDiscussionsCount":1, "resolvedDiscussionsCount":0
    })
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
/// The stack follow-up's answer, GitLab's shape: one aliased project per
/// `path{p}` variable, each holding the asked iids' `stack` lists.
fn stacks_answer(vars: &[(&str, &str)], stack: impl Fn(&str, &str) -> Value) -> Value {
    let mut data = json!({});
    for (key, path) in vars {
        let Some(p) = key.strip_prefix("path") else {
            continue;
        };
        let nodes: Vec<_> = vars
            .iter()
            .filter(|(k, _)| {
                k.strip_prefix("iid")
                    .and_then(|k| k.split_once('_'))
                    .map(|(q, _)| q)
                    == Some(p)
            })
            .map(|(_, iid)| json!({"iid": iid, "stack": stack(path, iid)}))
            .collect();
        data[format!("p{p}")] = json!({"mergeRequests":{"nodes":nodes}});
    }
    json!({"data": data})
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
        prmarmot_core::board::PageSize::Full,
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
        } else if q.contains("GitlabStack") {
            assert!(vars.contains(&("iid0_0", "7")));
            stacks_answer(vars, |_, _| mr()["stack"].clone())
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
            } else if q.contains("GitlabStack") {
                stacks_answer(vars, |_, _| Value::Null)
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
            if q.contains("GitlabStack") {
                return Ok(stacks_answer(vars, |_, _| Value::Null));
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
fn native_stack_links_follow_loaded_branches_across_pages_and_sections() {
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let p = provider(move |q, vars| {
        count.fetch_add(1, Ordering::Relaxed);
        if q.contains("GitlabVersion") {
            return Ok(version());
        }
        if q.contains("GitlabSize") {
            return Ok(json!({"data":{"project":null}}));
        }
        let stack = json!([{"iid":"1","targetBranch":"main"},{"iid":"2","targetBranch":"part/1"}]);
        // GitLab answers `stack` wherever it is asked: in the stack follow-up,
        // and (before it) in the page itself.
        if q.contains("GitlabStack") {
            return Ok(stacks_answer(vars, |_, iid| match iid {
                "1" | "2" => stack.clone(),
                _ => Value::Null,
            }));
        }
        assert!(q.contains("GitlabAuthored"));
        let stack = if q.contains(" stack {") {
            stack
        } else {
            Value::Null
        };
        let (mut row, next) = if vars.contains(&("after", "child")) {
            let mut parent = project_mr(1);
            parent["stack"] = stack;
            (parent, Some("parent"))
        } else if vars.contains(&("after", "parent")) {
            let mut ambiguous = project_mr(3);
            ambiguous["sourceBranch"] = json!("part/1");
            (ambiguous, None)
        } else {
            let mut child = project_mr(2);
            child["targetBranch"] = json!("part/1");
            child["stack"] = stack;
            child["draft"] = json!(true);
            (child, Some("child"))
        };
        row["resolvedDiscussionsCount"] = json!(1);
        Ok(page(vec![row], next))
    });
    let first = view(&p, Mode::Authored, &project(), "robin").unwrap();
    assert_eq!(first.rows[0].base_pr, None); // native position alone is not a branch match
    let more = |b| {
        p.fetch_more(Mode::Authored, &project(), "robin", &Default::default(), b)
            .unwrap()
    };
    let second = more(&first);
    let child = second.rows.iter().find(|r| r.number == 2).unwrap();
    assert_eq!(child.base_pr, Some(1));
    let stack = child.stack.as_ref().unwrap();
    assert_eq!(
        (stack.number, stack.position, stack.branch),
        (1, Some(2), None)
    );
    let coverage: Vec<_> = layout(
        &second.rows,
        Mode::Authored,
        false,
        &Default::default(),
        false,
        Sort::Wait,
    )
    .into_iter()
    .filter_map(|item| match item {
        LayoutItem::Header {
            kind: SectionKind::Stack,
            detail,
            ..
        } => detail,
        _ => None,
    })
    .collect();
    assert_eq!(coverage, ["1 of 2 layers shown"; 2]);
    let third = more(&second);
    assert!(third.rows.iter().all(|r| r.base_pr.is_none()));
    // Version, then three pages, each with its stack and size reads: one
    // request a page more than when the page carried `stack` (7).
    assert_eq!(calls.load(Ordering::Relaxed), 10);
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
                        "mergeTrainCar",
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
        let capabilities = p.capabilities();
        assert!(!capabilities.native_stacks);
        assert_eq!(capabilities.merge_queue, !known);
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
        } else if q.contains("GitlabSize") {
            json!({"data":{"project":null}})
        } else if q.contains("GitlabStack") {
            stacks_answer(vars, |_, _| mr()["stack"].clone())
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
    let invalid = p
        .fetch_tracked_status(&["gid://gitlab/Issue/101".into()])
        .unwrap_err();
    // The noun is GitLab's with `providers`; the iPad's core, which has
    // no merge-request wording, says the shared one.
    assert_eq!(
        invalid.message_for(p.display_name()),
        if cfg!(feature = "providers") {
            "GraphQL errors: GitLab: invalid or excessive tracked MR identities"
        } else {
            "GraphQL errors: GitLab: invalid or excessive tracked PR identities"
        }
    );
    assert_eq!(
        invalid.stream_message_for(p.display_name()),
        "GraphQL errors: GitLab: invalid or excessive tracked PR identities"
    );
}

#[test]
fn tracked_open_rows_share_the_boards_size_turns_and_final_note() {
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let p = provider(move |q, vars| {
        count.fetch_add(1, Ordering::Relaxed);
        Ok(if q.contains("GitlabViewer") {
            let mut body = version();
            body["data"]["currentUser"] = json!({"username":"robin"});
            body
        } else if q.contains("GitlabAuthored") {
            page(vec![project_mr(1)], None)
        } else if q.contains("GitlabResolve") {
            assert!(vars.contains(&("iid", "1")));
            json!({"data":{"project":{"mergeRequest":{"id":ID}}}})
        } else if q.contains("GitlabSize") {
            let nodes: Vec<_> = vars.iter().filter(|(k, _)| k.starts_with("iid")).map(|(_, iid)| {
                let id = 100 + iid.parse::<u64>().unwrap();
                json!({"id":format!("gid://gitlab/MergeRequest/{id}"),"diffStatsSummary":{"additions":13,"deletions":2,"fileCount":3}})
            }).collect();
            json!({"data":{"project":{"mergeRequests":{"nodes":nodes}}}})
        } else if q.contains("GitlabStack") {
            stacks_answer(vars, |_, _| Value::Null)
        } else {
            let mut data = json!({});
            for (i, (_, id)) in vars.iter().enumerate() {
                data[format!("mr{i}")] = if q.contains("GitlabTurns") {
                    json!({"id":id,"notes":{"nodes":[note("a","lee","robin","2026-02-02T11:00:00Z")]}})
                } else if q.contains("...Facts") {
                    project_mr(id.rsplit('/').next().unwrap().parse::<u64>().unwrap() - 100)
                } else {
                    assert!(q.contains("{ id state }"));
                    json!({"id":id,"state":"opened"})
                };
            }
            json!({"data":data})
        })
    });
    let me = p.viewer_login(false).unwrap();
    let id = p.resolve_pr(PROJECT, 1).unwrap();
    let result = p.fetch_tracked(&[id], &me, &Default::default()).unwrap();
    let single = result.tracked[0].row.as_ref().unwrap();
    assert_eq!(single.category, Category::Await);
    assert_eq!(single.size.unwrap().band().label(), "Small");
    assert_eq!((single.replied(), single.awaiting_you()), (1, 0));
    assert_eq!(
        single.note,
        "✅ replied to 1 comment — waiting for the reviewer · 1 approval still required"
    );
    // Viewer, resolve, facts (without `stack`), stack, size, turns.
    assert_eq!(calls.swap(0, Ordering::Relaxed), 6);

    let b = view(&p, Mode::Authored, &project(), &me).unwrap();
    let row = &b.rows[0];
    assert_eq!(
        (row.category, row.size, &row.turns, &row.note),
        (single.category, single.size, &single.turns, &single.note)
    );
    // Search, stack, size, turns (viewer known): the stack read is the one
    // request the board adds.
    assert_eq!(calls.swap(0, Ordering::Relaxed), 4);

    let ids: Vec<_> = (101..=110)
        .map(|n| format!("gid://gitlab/MergeRequest/{n}"))
        .collect();
    let result = p.fetch_tracked(&ids, &me, &Default::default()).unwrap();
    let rows: Vec<_> = result
        .tracked
        .iter()
        .map(|t| t.row.as_ref().unwrap())
        .collect();
    assert_eq!(rows.iter().filter(|r| r.size.is_some()).count(), 10);
    assert_eq!(rows.iter().filter(|r| r.replied() == 1).count(), 8);
    // Five facts batches, one stack read, one project size, two turns batches.
    assert_eq!(calls.swap(0, Ordering::Relaxed), 9);

    let status = p.fetch_tracked_status(&ids).unwrap();
    assert!(status
        .tracked
        .iter()
        .all(|t| t.status == TrackedPrStatus::Open && t.row.is_none()));
    assert_eq!(calls.load(Ordering::Relaxed), 1); // status aliases only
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
            prmarmot_core::board::PageSize::Full,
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
    let stack_requests = Arc::new(AtomicUsize::new(0));
    let stack_count = stack_requests.clone();
    let p = provider(move |q, vars| {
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
        } else if q.contains("GitlabStack") {
            // Twelve projects are one request: the bound is 20 a request.
            stack_count.fetch_add(1, Ordering::Relaxed);
            assert_eq!(
                vars.iter().filter(|(k, _)| k.starts_with("path")).count(),
                12
            );
            stacks_answer(vars, |_, _| Value::Null)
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
    assert_eq!(stack_requests.load(Ordering::Relaxed), 1);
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

/// Watched merge requests for a GitLab mock: alias `mr{i}` for each `id{i}`
/// asked, built by `make` from its iid (the id is 100 + iid, as
/// [`project_mr`]'s).
fn tracked_aliases(vars: &[(&str, &str)], make: impl Fn(u64) -> Value) -> Value {
    let mut data = json!({});
    for (key, id) in vars {
        let Some(index) = key.strip_prefix("id") else {
            continue;
        };
        let iid = id.rsplit('/').next().unwrap().parse::<u64>().unwrap() - 100;
        data[format!("mr{index}")] = make(iid);
    }
    json!({ "data": data })
}

fn watched_ids(iids: &[u64]) -> Vec<String> {
    iids.iter()
        .map(|iid| format!("gid://gitlab/MergeRequest/{}", 100 + iid))
        .collect()
}

/// A refresh of `forge/tools/widget`'s My MRs with watched rows (`rows`,
/// read in full) and watched states (`status`).
fn watching(p: &GitlabProvider, rows: &[String], status: &[String]) -> Result<BoardFetch, GhError> {
    p.fetch_view(
        Mode::Authored,
        &project(),
        "robin",
        &BoardConfig::default(),
        &Default::default(),
        Tracked { rows, status },
        PageSize::Full,
    )
}

/// GitLab's `locked` is a merge in progress. It read as no state at all,
/// so one watched merge request caught mid-merge failed the refresh, a
/// `pr` and every `watch --pr` poll; it is open until GitLab says merged.
#[test]
fn a_watched_merge_request_being_merged_reads_as_open() {
    let p = provider(|q, vars| {
        Ok(if q.contains("GitlabVersion") {
            version()
        } else if q.contains("GitlabTracked") {
            tracked_aliases(vars, |iid| {
                let mut mr = project_mr(iid);
                mr["state"] = json!("locked");
                mr
            })
        } else if q.contains("GitlabAuthored") {
            page(vec![project_mr(1)], None)
        } else {
            json!({"data":{"project":null}})
        })
    });
    let ids = watched_ids(&[7]);
    let alone = p.fetch_tracked(&ids, "robin", &Default::default()).unwrap();
    assert_eq!(alone.tracked[0].status, TrackedPrStatus::Open);
    assert_eq!(alone.tracked[0].row.as_ref().unwrap().number, 7);
    let state = p.fetch_tracked_status(&ids).unwrap();
    assert_eq!(state.tracked[0].status, TrackedPrStatus::Open);
    let b = watching(&p, &ids, &watched_ids(&[8])).unwrap();
    let statuses: Vec<_> = b.tracked.iter().map(|t| t.status).collect();
    assert_eq!(statuses, [TrackedPrStatus::Open, TrackedPrStatus::Open]);
}

/// A mock whose watched-row reads answer `answer(iid, full)` per alias,
/// or fail the whole batch with `fail(first iid of the batch, full)`.
fn watched_provider(
    answer: impl Fn(u64, bool) -> Option<Value> + Send + Sync + 'static,
    fail: impl Fn(u64, bool) -> Option<GhError> + Send + Sync + 'static,
) -> GitlabProvider {
    provider(move |q, vars| {
        Ok(if q.contains("GitlabVersion") {
            version()
        } else if q.contains("GitlabTracked") {
            let full = q.contains("...Facts");
            let first = vars.iter().find(|(k, _)| *k == "id0").unwrap().1;
            let first = first.rsplit('/').next().unwrap().parse::<u64>().unwrap() - 100;
            if let Some(error) = fail(first, full) {
                return Err(error);
            }
            let mut body =
                tracked_aliases(vars, |iid| answer(iid, full).unwrap_or(json!("omitted")));
            // An alias the answer leaves out is missing, not null.
            let data = body["data"].as_object_mut().unwrap();
            data.retain(|_, mr| *mr != json!("omitted"));
            body
        } else if q.contains("GitlabAuthored") {
            page(vec![project_mr(1)], None)
        } else {
            json!({"data":{"project":null}})
        })
    })
}

fn left(b: &BoardFetch) -> Vec<(String, TrackedPrStatus, bool)> {
    b.tracked
        .iter()
        .map(|t| {
            let iid = t.pr_id.rsplit('/').next().unwrap().parse::<u64>().unwrap() - 100;
            (iid.to_string(), t.status, t.row.is_some())
        })
        .collect()
}

/// One watched-row batch GitLab fails (two rows a request; twenty states)
/// no longer fails the refresh: its ids are left out of the results, and
/// the board and the other watched rows come back. Before, the refresh
/// failed after its board pages had been read.
#[test]
fn a_watched_batch_gitlab_fails_is_left_out_of_the_refresh() {
    let p = watched_provider(
        |iid, _| Some(project_mr(iid)),
        |first, full| match (first, full) {
            (13, true) => Some(timed_out()),
            (14, false) => Some(GhError::Http {
                status: 500,
                message: "GitLab answered 500".into(),
            }),
            _ => None,
        },
    );
    let b = watching(&p, &watched_ids(&[11, 12, 13]), &watched_ids(&[14])).unwrap();
    assert_eq!(b.rows.len(), 1);
    use TrackedPrStatus::Open;
    assert_eq!(
        left(&b),
        [("11".into(), Open, true), ("12".into(), Open, true)]
    );
}

/// A field error on one watched MR can recur in exactly the same batch
/// every refresh. Don't lose the other MR's updates or trust the failed one.
#[test]
fn a_watched_error_with_a_path_keeps_its_batch_partners_without_retrying() {
    let reads = Arc::new(AtomicUsize::new(0));
    let count = reads.clone();
    let p = provider(move |q, vars| {
        Ok(if q.contains("GitlabVersion") {
            version()
        } else if q.contains("GitlabAuthored") {
            page(vec![project_mr(1)], None)
        } else if q.contains("GitlabTracked") {
            count.fetch_add(1, Ordering::Relaxed);
            let mut body = tracked_aliases(vars, project_mr);
            if q.contains("...Facts") {
                body["data"]["mr0"] = Value::Null;
                body["errors"] = json!([{"message":"refused", "path":["mr0"]}]);
            } else {
                body["data"]["mr0"]["state"] = json!("merged");
                body["data"]["mr1"]["state"] = json!("closed");
                body["errors"] = json!([
                    {"message":"failed", "path":["mr1","state"]},
                    {"message":"failed", "path":["mr2"]}
                ]);
            }
            body
        } else {
            json!({"data":{"project":null}})
        })
    });
    let rows = watched_ids(&[11, 12]);
    let states = watched_ids(&[21, 22, 23, 24]);
    for _ in 0..2 {
        let board = watching(&p, &rows, &states).unwrap();
        use TrackedPrStatus::{Merged, Open};
        assert_eq!(
            left(&board),
            [
                ("12".into(), Open, true),
                ("21".into(), Merged, false),
                ("24".into(), Open, false)
            ]
        );
        assert!(!board.truncated);
    }
    assert_eq!(reads.load(Ordering::Relaxed), 4);
    assert!(matches!(
        p.fetch_tracked(&rows, "robin", &Default::default()),
        Err(GhError::GraphqlErrors(_))
    ));
    assert!(matches!(
        p.fetch_tracked_status(&states),
        Err(GhError::GraphqlErrors(_))
    ));
}

#[test]
fn a_watched_error_outside_the_asked_aliases_still_rejects_the_batch() {
    for path in [
        Value::Null,
        json!([]),
        json!(["mr2"]),
        json!(["mr01"]),
        json!(["scope"]),
    ] {
        let p = provider(move |q, vars| {
            Ok(if q.contains("GitlabVersion") {
                version()
            } else if q.contains("GitlabAuthored") {
                page(vec![project_mr(1)], None)
            } else if q.contains("GitlabTracked") {
                let mut body = tracked_aliases(vars, project_mr);
                body["errors"] =
                    json!([{"message":"field", "path":["mr1"]}, {"message":"other", "path":path}]);
                body
            } else {
                json!({"data":{"project":null}})
            })
        });
        let board = watching(&p, &watched_ids(&[11, 12]), &watched_ids(&[21, 22])).unwrap();
        assert!(board.tracked.is_empty());
        assert_eq!(board.rows.len(), 1);
    }
}

/// An alias the code rejects (a state it does not know, another merge
/// request's id, or no alias at all) is left out of the refresh, and the
/// other alias of its batch is kept. Never read as closed or merged.
#[test]
fn a_watched_alias_the_code_rejects_is_left_out_of_the_refresh() {
    let p = watched_provider(
        |iid, _| {
            let mut mr = project_mr(iid);
            match iid {
                21 => mr["state"] = json!("all"),
                23 => mr["id"] = json!("gid://gitlab/MergeRequest/999"),
                24 => return None,
                25 => mr["state"] = json!("archived"),
                _ => {}
            }
            Some(mr)
        },
        |_, _| None,
    );
    let b = watching(&p, &watched_ids(&[21, 22, 23, 24]), &watched_ids(&[25, 26])).unwrap();
    use TrackedPrStatus::Open;
    assert_eq!(
        left(&b),
        [("22".into(), Open, true), ("26".into(), Open, false)]
    );
}

/// Two rows or twenty states fit a batch. Stall the second batch with a
/// third still to go, or a follow-up that would normally precede states.
#[test]
fn a_watched_timeout_keeps_the_board_and_stops_at_the_first_stall() {
    for stalled in ["rows", "size", "turns", "stack", "states"] {
        let timeouts = Arc::new(AtomicUsize::new(0));
        let count = timeouts.clone();
        let p = provider(move |q, vars| {
            if q.contains("GitlabVersion") {
                return Ok(version());
            }
            if q.contains("GitlabAuthored") {
                return Ok(if vars.contains(&("after", "next")) {
                    page(vec![project_mr(2)], None)
                } else {
                    page(vec![project_mr(1)], Some("next"))
                });
            }
            // The page still asks for its own details after a watched timeout.
            let watched = vars.iter().any(|(k, v)| {
                (k.starts_with("iid") && !matches!(*v, "1" | "2"))
                    || (k.starts_with("id") && !matches!(*v, ID | "gid://gitlab/MergeRequest/102"))
            });
            if watched {
                assert_eq!(
                    count.load(Ordering::Relaxed),
                    0,
                    "after {stalled}: {vars:?}"
                );
                let stall = match stalled {
                    "rows" => {
                        q.contains("GitlabTracked")
                            && vars.contains(&("id0", "gid://gitlab/MergeRequest/133"))
                    }
                    "states" => {
                        q.contains("GitlabTracked")
                            && vars.contains(&("id0", "gid://gitlab/MergeRequest/161"))
                    }
                    "size" => q.contains("GitlabSize"),
                    "turns" => q.contains("GitlabTurns"),
                    "stack" => q.contains("GitlabStack"),
                    _ => unreachable!(),
                };
                if stall {
                    count.fetch_add(1, Ordering::Relaxed);
                    return Err(GhError::Timeout("fixture".into()));
                }
            }
            Ok(if q.contains("GitlabTracked") {
                tracked_aliases(vars, project_mr)
            } else {
                json!({"data":{"project":null}})
            })
        });
        let rows = watched_ids(&[31, 32, 33, 34, 35]);
        let states = watched_ids(&(41..=81).collect::<Vec<_>>());
        let first = watching(&p, &rows, &states).unwrap();
        assert_eq!(first.rows.len(), 1);
        assert_eq!(first.rows[0].number, 1);
        let board = p
            .fetch_more(
                Mode::Authored,
                &project(),
                "robin",
                &Default::default(),
                &first,
            )
            .unwrap();
        assert_eq!(timeouts.load(Ordering::Relaxed), 1, "{stalled}");
        assert_eq!(board.rows.len(), 2);
        assert!(!board.truncated);
        let last = if stalled == "rows" { 32 } else { 35 };
        let mut expected: Vec<_> = (31..=last)
            .map(|i| (i.to_string(), TrackedPrStatus::Open, true))
            .collect();
        if stalled == "states" {
            expected.extend((41..=60).map(|i| (i.to_string(), TrackedPrStatus::Open, false)));
        }
        assert_eq!(left(&board), expected, "{stalled}");
    }
}

#[test]
fn a_board_page_timeout_is_still_an_error_after_a_watched_timeout() {
    let p = provider(|q, _| {
        if q.contains("GitlabVersion") {
            return Ok(version());
        }
        if q.contains("GitlabTracked") {
            return Err(GhError::Timeout("watched".into()));
        }
        assert!(q.contains("GitlabAuthored"));
        Err(GhError::Timeout("page".into()))
    });
    assert_eq!(
        watching(&p, &watched_ids(&[31]), &[]).unwrap_err(),
        GhError::Timeout("page".into())
    );
}

#[test]
fn a_watched_read_stops_on_sign_in_errors_or_rate_limits() {
    // Two batches each (two rows or twenty states per request).
    let rows = watched_ids(&[31, 32, 33]);
    let states = watched_ids(&(41..=61).collect::<Vec<_>>());
    let limited = || GhError::ProviderRateLimited {
        provider: "GitLab",
        reset_epoch: None,
        retry_after_secs: Some(60),
    };
    for (full, error) in [
        (true, GhError::GitlabNotAuthenticated),
        (
            true,
            GhError::GlabNotAuthenticated("gitlab.example.test".into()),
        ),
        (true, limited()),
        (false, GhError::GitlabNotAuthenticated),
        (false, limited()),
    ] {
        let expected = error.clone();
        let p = watched_provider(
            |iid, _| Some(project_mr(iid)),
            move |first, asked_full| {
                if asked_full != full {
                    return None;
                }
                assert_eq!(first, if full { 31 } else { 41 }, "unexpected later batch");
                Some(error.clone())
            },
        );
        let refreshed = watching(&p, &rows, &states);
        assert_eq!(refreshed.unwrap_err(), expected, "full {full}");
    }
}

/// Read alone (`pr`, each `watch --pr` poll), a failed or rejected watched
/// read is still the answer, as before: there is no board to keep.
#[test]
fn a_watched_merge_request_read_alone_still_returns_its_error() {
    let p = watched_provider(
        |iid, _| {
            let mut mr = project_mr(iid);
            if iid == 41 {
                mr["state"] = json!("all");
            }
            Some(mr)
        },
        |first, _| match first {
            43 => Some(timed_out()),
            44 => Some(GhError::Timeout("fixture".into())),
            _ => None,
        },
    );
    let timeout = GhError::Timeout("fixture".into());
    assert_eq!(
        p.fetch_tracked(&watched_ids(&[44]), "robin", &Default::default())
            .unwrap_err(),
        timeout
    );
    assert_eq!(
        p.fetch_tracked_status(&watched_ids(&[44])).unwrap_err(),
        timeout
    );
    assert!(p
        .fetch_tracked(&watched_ids(&[41]), "robin", &Default::default())
        .is_err());
    assert!(p.fetch_tracked_status(&watched_ids(&[41])).is_err());
    assert_eq!(
        p.fetch_tracked(&watched_ids(&[43]), "robin", &Default::default())
            .unwrap_err(),
        timed_out()
    );
    assert_eq!(
        p.fetch_tracked_status(&watched_ids(&[43])).unwrap_err(),
        timed_out()
    );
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
        assert!(q.contains("GitlabViewer") || q.contains("GitlabProjects"));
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

/// What `gitlab::http` returns when GitLab ran past its time limit.
fn timed_out() -> GhError {
    GhError::Http {
        status: 503,
        message: "GitLab did not complete this request — try again in a moment".into(),
    }
}

/// A large project's candidates: GitLab gave up on `stack` for one fork MR
/// whose source branch is its target's name (`master` into `master`), and
/// on any page that held it. Pages never ask for `stack`; the follow-up
/// leaves such a row out, and when the follow-up is refused anyway the rows
/// stay, without native stacks, and the view keeps GitLab's last step so the
/// next refresh does not send it again.
#[test]
fn a_refused_stack_follow_up_keeps_the_rows_and_the_view_keeps_the_step() {
    let sent = Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = sent.clone();
    let p = provider(move |q, vars| {
        if q.contains("GitlabVersion") {
            return Ok(version());
        }
        if q.contains("GitlabSize") || q.contains("GitlabTurns") {
            return Ok(json!({"data":{"project":null}}));
        }
        if q.contains("GitlabStack") {
            let iids: Vec<_> = vars
                .iter()
                .filter(|(k, _)| k.starts_with("iid"))
                .map(|(_, v)| v.to_string())
                .collect();
            seen.lock().unwrap().push(("stack".to_owned(), 0, iids));
            return Err(timed_out());
        }
        assert!(!q.contains(" stack {"), "a page asked for stack: {q}");
        let first = if q.contains("first: 60") { 60 } else { 30 };
        let search = if q.contains("GitlabRequested") {
            "requested"
        } else {
            "available"
        };
        seen.lock()
            .unwrap()
            .push((search.to_owned(), first, Vec::new()));
        if search == "requested" {
            return Ok(page(vec![], None));
        }
        let mut fork = project_mr(5);
        fork["sourceProject"] = json!({"fullPath":"someone/widget"});
        fork["sourceBranch"] = json!("main");
        Ok(page(vec![project_mr(3), fork, project_mr(6)], None))
    });
    let b = view(&p, Mode::Review, &project(), "lee").unwrap();
    assert_eq!(b.rows.len(), 3);
    assert!(b
        .rows
        .iter()
        .all(|r| r.stack.is_none() && !r.capabilities.native_stacks));
    assert_eq!(b.pagination.pages(), PageSize::Tiny);
    let asked = |search: &str, first, iids: &[&str]| {
        (
            search.to_owned(),
            first,
            iids.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
        )
    };
    assert_eq!(
        *sent.lock().unwrap(),
        [
            asked("requested", 60, &[]),
            asked("available", 60, &[]),
            asked("stack", 0, &["3", "6"]),
        ]
    );

    // The next refresh of this view starts at the step it kept: no stack
    // follow-up, so no second 15-second refusal.
    sent.lock().unwrap().clear();
    let again = p
        .fetch_view(
            Mode::Review,
            &project(),
            "lee",
            &BoardConfig::default(),
            &Default::default(),
            Tracked::default(),
            b.pagination.pages(),
        )
        .unwrap();
    assert_eq!(again.rows.len(), 3);
    assert_eq!(again.pagination.pages(), PageSize::Tiny);
    assert_eq!(
        *sent.lock().unwrap(),
        [asked("requested", 30, &[]), asked("available", 30, &[])]
    );
}

/// A page GitLab gives up on is asked once more at 30 rows, as before; it
/// never carried `stack`, so the view keeps 30 rows and its stack
/// follow-up still runs.
#[test]
fn a_refused_page_steps_to_30_rows_and_keeps_its_stack_follow_up() {
    let sent = Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = sent.clone();
    let p = provider(move |q, vars| {
        if q.contains("GitlabVersion") {
            return Ok(version());
        }
        if q.contains("GitlabSize") {
            return Ok(json!({"data":{"project":null}}));
        }
        if q.contains("GitlabStack") {
            seen.lock().unwrap().push("stack");
            return Ok(stacks_answer(
                vars,
                |_, iid| json!([{"iid":iid,"targetBranch":"main"},{"iid":"99","targetBranch":"part/x"}]),
            ));
        }
        assert!(q.contains("GitlabAllOpen") && !q.contains(" stack {"));
        if q.contains("first: 60") {
            seen.lock().unwrap().push("page 60");
            return Err(timed_out());
        }
        seen.lock().unwrap().push("page 30");
        Ok(page(vec![project_mr(3)], None))
    });
    let b = view(&p, Mode::AllOpen, &project(), "").unwrap();
    assert_eq!(*sent.lock().unwrap(), ["page 60", "page 30", "stack"]);
    assert_eq!(b.pagination.pages(), PageSize::Small);
    let row = &b.rows[0];
    assert!(row.capabilities.native_stacks);
    assert_eq!(
        row.stack.as_ref().map(|s| (s.number, s.size, s.position)),
        Some((3, 2, Some(1)))
    );
}

/// What a refresh costs, counted. Before the follow-up a page was two
/// requests (the page with `stack`, its size read); now it is three (the
/// page, its stack read, its size read). A view auto-loaded to 300 rows,
/// five 60-row pages, goes from 11 requests to 16 with the version read.
/// When the first stack read is refused, that page still costs three and
/// every later one two, at 30 rows: 20 requests for the same 300 rows.
#[test]
fn a_300_row_view_costs_one_stack_request_a_page() {
    for refuse in [false, true] {
        let sent = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = sent.clone();
        let p = provider(move |q, vars| {
            let kind = [
                "GitlabVersion",
                "GitlabSize",
                "GitlabStack",
                "GitlabAllOpen",
            ]
            .into_iter()
            .find(|k| q.contains(k))
            .unwrap_or_else(|| panic!("unexpected request: {q}"));
            seen.lock().unwrap().push(kind);
            match kind {
                "GitlabVersion" => Ok(version()),
                "GitlabSize" => Ok(json!({"data":{"project":null}})),
                "GitlabStack" if refuse => Err(timed_out()),
                "GitlabStack" => Ok(stacks_answer(vars, |_, _| Value::Null)),
                _ => {
                    let offset: u64 = vars
                        .iter()
                        .find(|(k, _)| *k == "after")
                        .map_or(0, |(_, v)| v.parse().unwrap());
                    let first = if q.contains("first: 60") { 60 } else { 30 };
                    let end = (offset + first).min(300);
                    let rows = (offset + 1..=end).map(project_mr).collect();
                    let next = (end < 300).then(|| end.to_string());
                    Ok(page(rows, next.as_deref()))
                }
            }
        });
        let b = p
            .fetch_view_with_progress(
                Mode::AllOpen,
                &project(),
                "",
                &BoardConfig::default(),
                &Default::default(),
                Tracked::default(),
                PageSize::Full,
                &mut |_| {},
            )
            .unwrap();
        assert_eq!(b.rows.len(), 300);
        let sent = sent.lock().unwrap();
        let count = |kind| sent.iter().filter(|k| **k == kind).count();
        let (pages, stacks) = if refuse { (9, 1) } else { (5, 5) };
        assert_eq!(
            (
                count("GitlabAllOpen"),
                count("GitlabStack"),
                count("GitlabSize")
            ),
            (pages, stacks, pages)
        );
        assert_eq!(sent.len(), if refuse { 20 } else { 16 });
    }
}

/// Native stacks come out the same whether GitLab answers `stack` in the
/// page (before) or in the follow-up (now). The mock answers `stack`
/// wherever it is asked, so this test runs unchanged on both: two stacks in
/// two projects of a group, a lone MR, and a fork MR from `master` into
/// `master` whose `stack` holds only itself.
#[test]
fn stacks_from_the_follow_up_equal_stacks_from_the_page() {
    fn mr_in(path: &str, iid: u64, source: &str, target: &str) -> Value {
        let mut mr = project_mr(iid);
        mr["id"] = json!(format!("gid://gitlab/MergeRequest/{}", 1000 + iid));
        mr["project"] = json!({"fullPath": path});
        mr["sourceProject"] = json!({"fullPath": path});
        mr["webUrl"] = json!(format!(
            "https://gitlab.example.test/{path}/-/merge_requests/{iid}"
        ));
        mr["sourceBranch"] = json!(source);
        mr["targetBranch"] = json!(target);
        mr
    }
    fn native(iid: &str) -> Value {
        let layer = |iid: &str, target: &str| json!({"iid": iid, "targetBranch": target});
        match iid {
            "11" | "12" | "13" => json!([
                layer("11", "main"),
                layer("12", "a/11"),
                layer("13", "a/12")
            ]),
            "21" | "22" => json!([layer("21", "main"), layer("22", "b/21")]),
            "14" => json!([layer("14", "main")]),
            "15" => json!([layer("15", "master")]),
            _ => Value::Null,
        }
    }
    let p = provider(|q, vars| {
        if q.contains("GitlabVersion") {
            return Ok(version());
        }
        if q.contains("GitlabSize") || q.contains("GitlabTurns") {
            return Ok(json!({"data":{"project":null}}));
        }
        if q.contains("GitlabStack") {
            return Ok(stacks_answer(vars, |_, iid| native(iid)));
        }
        assert!(q.contains("GitlabAuthored"));
        let mut rows = vec![
            mr_in("forge/a", 11, "a/11", "main"),
            mr_in("forge/a", 12, "a/12", "a/11"),
            mr_in("forge/a", 13, "a/13", "a/12"),
            mr_in("forge/a", 14, "a/14", "main"),
            mr_in("forge/b", 21, "b/21", "main"),
            mr_in("forge/b", 22, "b/22", "b/21"),
        ];
        let mut fork = mr_in("forge/a", 15, "master", "master");
        fork["sourceProject"] = json!({"fullPath": "someone/a"});
        rows.push(fork);
        if q.contains(" stack {") {
            for row in &mut rows {
                row["stack"] = native(row["iid"].as_str().unwrap());
            }
        }
        Ok(page(rows, None))
    });
    let b = view(
        &p,
        Mode::Authored,
        &BoardScope::Repository("group:forge".into()),
        "robin",
    )
    .unwrap();
    let mut stacks: Vec<_> = b
        .rows
        .iter()
        .map(|r| {
            let s = r.stack.as_ref();
            (
                r.repo.clone(),
                r.number,
                s.map(|s| {
                    (
                        s.number,
                        s.size,
                        s.position,
                        s.base_ref_name.clone(),
                        s.branch.is_some(),
                    )
                }),
                r.base_pr,
            )
        })
        .collect();
    stacks.sort();
    let native = |number, size, position, base: &str| {
        Some((number, size, Some(position), base.to_owned(), false))
    };
    assert_eq!(
        stacks,
        [
            ("forge/a".to_owned(), 11, native(11, 3, 1, "main"), None),
            ("forge/a".to_owned(), 12, native(11, 3, 2, "main"), Some(11)),
            ("forge/a".to_owned(), 13, native(11, 3, 3, "main"), Some(12)),
            ("forge/a".to_owned(), 14, None, None),
            ("forge/a".to_owned(), 15, None, None),
            ("forge/b".to_owned(), 21, native(21, 2, 1, "main"), None),
            ("forge/b".to_owned(), 22, native(21, 2, 2, "main"), Some(21)),
        ]
    );
    let headers: Vec<_> = layout(
        &b.rows,
        Mode::Authored,
        true,
        &Default::default(),
        false,
        Sort::Wait,
    )
    .into_iter()
    .filter_map(|item| match item {
        LayoutItem::Header {
            kind: SectionKind::Stack,
            label,
            detail,
            ..
        } => Some((label, detail)),
        _ => None,
    })
    .collect();
    let stack = |label: &str, detail: &str| (label.to_owned(), Some(detail.to_owned()));
    assert_eq!(
        headers,
        [
            stack("forge/b · Stack #21", "2 layers"),
            stack("forge/a · Stack #11", "3 layers")
        ]
    );
}

/// Never a third request, and never the same request twice: a page refused
/// at the last step, or at 30 rows where the server has no `stack`, is the
/// error, worded as GitLab's.
#[test]
fn a_refused_last_step_is_the_error_after_one_request() {
    for (version, pages) in [
        (version(), PageSize::Tiny),
        (
            json!({"data":{"metadata":{"version":"18.4.0","enterprise":true}}}),
            PageSize::Small,
        ),
    ] {
        let sent = Arc::new(AtomicUsize::new(0));
        let count = sent.clone();
        let p = provider(move |q, _| {
            if q.contains("GitlabVersion") {
                return Ok(version.clone());
            }
            assert!(q.contains("GitlabAllOpen") && q.contains("first: 30"));
            assert!(!q.contains(" stack {"));
            count.fetch_add(1, Ordering::Relaxed);
            Err(timed_out())
        });
        let error = p
            .fetch_view(
                Mode::AllOpen,
                &project(),
                "",
                &BoardConfig::default(),
                &Default::default(),
                Tracked::default(),
                pages,
            )
            .unwrap_err();
        assert_eq!(sent.load(Ordering::Relaxed), 1);
        assert_eq!(
            error.message_for("GitLab"),
            "GitLab did not complete this request — try again in a moment"
        );
    }
}

/// A view GitLab refuses even at its last step keeps that step: the app
/// and the CLI ask the provider whether it gave up (`Provider::gave_up`) and
/// remember `PageSize::Tiny`, so the next refresh sends one request, 30 rows,
/// not 60 and then 30 again. No page asks for `stack`.
#[test]
fn a_view_refused_at_every_step_keeps_the_last_one_for_the_next_refresh() {
    let sent = Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = sent.clone();
    let p = provider(move |q, _| {
        if q.contains("GitlabVersion") {
            return Ok(version());
        }
        assert!(q.contains("GitlabAllOpen"), "{q}");
        let first = if q.contains("first: 60") { 60 } else { 30 };
        seen.lock().unwrap().push((first, q.contains(" stack {")));
        Err(timed_out())
    });
    let refresh = |pages| {
        p.fetch_view_with_progress(
            Mode::AllOpen,
            &project(),
            "lee",
            &BoardConfig::default(),
            &Default::default(),
            Tracked::default(),
            pages,
            &mut |_| {},
        )
    };
    // The hand-back both front ends make after a failed refresh.
    let kept = |result: &Result<BoardFetch, GhError>| match result {
        Ok(fetch) => fetch.pagination.pages(),
        Err(error) if p.gave_up(error) => PageSize::Tiny,
        Err(_) => PageSize::Full,
    };
    let first = refresh(PageSize::Full);
    assert_eq!(
        std::mem::take(&mut *sent.lock().unwrap()),
        [(60, false), (30, false)]
    );
    let pages = kept(&first);
    let second = refresh(pages);
    assert_eq!(*sent.lock().unwrap(), [(30, false)], "one request, not two");
    assert_eq!(pages, PageSize::Tiny);
    assert_eq!(kept(&second), PageSize::Tiny);
}

/// GitHub's decision is unchanged: its time limit (502/504 and the cut-off
/// words), never a 503, which GitHub's ladder does not step down on.
#[test]
fn github_gives_up_only_on_its_own_time_limit() {
    let github = prmarmot_core::github::provider::GithubProvider::for_cli("github.com");
    let http = |status| GhError::Http {
        status,
        message: "x".into(),
    };
    assert!(github.gave_up(&http(502)));
    assert!(github.gave_up(&http(504)));
    assert!(!github.gave_up(&http(503)));
    assert!(!github.gave_up(&timed_out()));
    let gitlab = provider(|_, _| unreachable!("no request"));
    assert!(gitlab.gave_up(&timed_out()));
    assert!(gitlab.gave_up(&http(504)));
    assert!(!gitlab.gave_up(&http(500)));
    assert!(!gitlab.gave_up(&GhError::Network("offline".into())));
}

/// The app's side of the step above, through the call it makes: each window
/// refresh is `fetch_view_with_progress` (which pages on by itself) with the
/// page size the view's last answer kept, `pagination.pages()`
/// (src/state.rs reads it before the fetch and stores the answer's
/// pagination after). The first refresh's stack follow-up is refused; the
/// rest of it and the whole second refresh ask nothing with `stack`.
#[test]
fn a_second_refresh_through_the_apps_hand_back_starts_at_the_kept_step() {
    let sent = Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = sent.clone();
    let p = provider(move |q, vars| {
        if q.contains("GitlabVersion") {
            return Ok(version());
        }
        if q.contains("GitlabSize") || q.contains("GitlabTurns") {
            return Ok(json!({"data":{"project":null}}));
        }
        if q.contains("GitlabStack") {
            seen.lock().unwrap().push(("stack", 0, true, false));
            return Err(timed_out());
        }
        let first = if q.contains("first: 60") { 60 } else { 30 };
        let stack = q.contains(" stack {");
        let after = vars.iter().any(|(k, v)| *k == "after" && *v == "p2");
        let search = if q.contains("GitlabRequested") {
            "requested"
        } else {
            "available"
        };
        seen.lock().unwrap().push((search, first, stack, after));
        assert!(!stack, "a page asked for stack");
        if search == "requested" {
            return Ok(page(vec![], None));
        }
        Ok(if after {
            page(vec![project_mr(4)], None)
        } else {
            page(vec![project_mr(3)], Some("p2"))
        })
    });
    let refresh = |pages| {
        p.fetch_view_with_progress(
            Mode::Review,
            &project(),
            "lee",
            &BoardConfig::default(),
            &Default::default(),
            Tracked::default(),
            pages,
            &mut |_| {},
        )
        .unwrap()
    };
    let first = refresh(PageSize::Full);
    assert_eq!(first.rows.len(), 2);
    assert_eq!(
        std::mem::take(&mut *sent.lock().unwrap()),
        [
            ("requested", 60, false, false),
            ("available", 60, false, false),
            ("stack", 0, true, false),
            ("available", 30, false, true),
        ]
    );
    let second = refresh(first.pagination.pages());
    assert_eq!(second.rows.len(), 2);
    assert_eq!(second.pagination.pages(), PageSize::Tiny);
    assert_eq!(
        *sent.lock().unwrap(),
        [
            ("requested", 30, false, false),
            ("available", 30, false, false),
            ("available", 30, false, true),
        ]
    );
}

/// GitLab scores each project of a stack read at about 8 of its 250
/// complexity points, so one read holds at most 20 projects: a page across
/// 25 projects is two reads (20 and 5), never one over the limit.
#[test]
fn stack_reads_hold_at_most_20_projects_a_request() {
    let reads = Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = reads.clone();
    let p = provider(move |q, vars| {
        Ok(if q.contains("GitlabVersion") {
            version()
        } else if q.contains("GitlabAuthored") {
            let rows = (1..=25)
                .map(|n| {
                    let mut r = project_mr(n);
                    r["project"]["fullPath"] = json!(format!("demo/project-{n}"));
                    r
                })
                .collect();
            page(rows, None)
        } else if q.contains("GitlabStack") {
            let paths = vars.iter().filter(|(k, _)| k.starts_with("path")).count();
            seen.lock().unwrap().push(paths);
            stacks_answer(vars, |_, _| Value::Null)
        } else {
            json!({"data":{"project":null}})
        })
    });
    let board = view(&p, Mode::Authored, &BoardScope::AllRepositories, "robin").unwrap();
    assert_eq!(board.rows.len(), 25);
    assert_eq!(*reads.lock().unwrap(), [20, 5]);
}

/// A merge request in any project, for the watched-row tests.
fn mr_at(path: &str, iid: u64, source: &str, target: &str) -> Value {
    let mut mr = project_mr(iid);
    mr["id"] = json!(format!("gid://gitlab/MergeRequest/{}", 2000 + iid));
    mr["project"] = json!({ "fullPath": path });
    mr["sourceProject"] = json!({ "fullPath": path });
    mr["webUrl"] = json!(format!(
        "https://gitlab.example.test/{path}/-/merge_requests/{iid}"
    ));
    mr["sourceBranch"] = json!(source);
    mr["targetBranch"] = json!(target);
    mr
}

/// Watched rows for a GitLab mock: the by-id facts for the ids asked, each
/// built by `make` from its iid (the id is 2000 + iid).
fn watched_answer(vars: &[(&str, &str)], make: impl Fn(u64) -> Value) -> Value {
    let mut data = json!({});
    for (i, (_, id)) in vars.iter().enumerate() {
        let iid = id.rsplit('/').next().unwrap().parse::<u64>().unwrap() - 2000;
        data[format!("mr{i}")] = make(iid);
    }
    json!({ "data": data })
}

fn watched_view(
    p: &GitlabProvider,
    ids: &[String],
    pages: PageSize,
) -> Result<BoardFetch, GhError> {
    p.fetch_view(
        Mode::Authored,
        &project(),
        "robin",
        &BoardConfig::default(),
        &Default::default(),
        Tracked {
            rows: ids,
            status: &[],
        },
        pages,
    )
}

fn stack_watched_ids(iids: &[u64]) -> Vec<String> {
    iids.iter()
        .map(|iid| format!("gid://gitlab/MergeRequest/{}", 2000 + iid))
        .collect()
}

/// Watched rows are read without `stack`; their stacks come in the board
/// page's own stack read, one request for both projects, and the fork MR
/// from `master` into `master` is left out of it as on the board.
#[test]
fn watched_rows_are_read_without_stack_and_share_the_pages_stack_read() {
    let reads = Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = reads.clone();
    let p = provider(move |q, vars| {
        Ok(if q.contains("GitlabVersion") {
            version()
        } else if q.contains("GitlabTracked") {
            assert!(!q.contains(" stack {"), "watched facts asked for stack");
            watched_answer(vars, |iid| match iid {
                9 => mr_at("forge/other", 9, "master", "master"),
                _ => mr_at(
                    "forge/other",
                    iid,
                    &format!("o/{iid}"),
                    if iid == 1 { "main" } else { "o/1" },
                ),
            })
        } else if q.contains("GitlabAuthored") {
            assert!(!q.contains(" stack {"));
            page(vec![project_mr(3)], None)
        } else if q.contains("GitlabStack") {
            let mut asked: Vec<String> = vars
                .iter()
                .filter(|(k, _)| k.starts_with("path") || k.starts_with("iid"))
                .map(|(_, v)| v.to_string())
                .collect();
            asked.sort();
            seen.lock().unwrap().push(asked);
            stacks_answer(vars, |path, iid| match (path, iid) {
                ("forge/other", "1" | "2") => json!([
                    {"iid":"1","targetBranch":"main"},{"iid":"2","targetBranch":"o/1"}
                ]),
                _ => Value::Null,
            })
        } else {
            json!({"data":{"project":null}})
        })
    });
    let b = watched_view(&p, &stack_watched_ids(&[1, 2, 9]), PageSize::Full).unwrap();
    assert_eq!(
        *reads.lock().unwrap(),
        [vec!["1", "2", "3", "forge/other", PROJECT]
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>()]
    );
    let stack = |iid| {
        let row = b
            .tracked
            .iter()
            .filter_map(|t| t.row.as_ref())
            .find(|r| r.number == iid)
            .unwrap();
        (
            row.stack.as_ref().map(|s| (s.number, s.size, s.position)),
            row.capabilities.native_stacks,
        )
    };
    assert_eq!(stack(1), (Some((1, 2, Some(1))), true));
    assert_eq!(stack(2), (Some((1, 2, Some(2))), true));
    assert_eq!(stack(9), (None, true));
    assert_eq!(b.rows.len(), 1);
}

/// One slow watched row no longer fails the refresh. Before, its `stack`
/// rode inside the watched-row read, and GitLab's refusal of that read was
/// the refresh's error. Now a refused stack read leaves the watched rows
/// (and the page) without native stacks, the view keeps GitLab's last step,
/// and a watched row read on its own (the CLI's `pr`) still answers.
#[test]
fn a_refused_stack_read_never_fails_a_refresh_with_watched_rows() {
    let p = provider(|q, vars| {
        let slow = vars.iter().any(|(k, v)| {
            (k.starts_with("iid") && *v == "8") || *v == "gid://gitlab/MergeRequest/2008"
        });
        if q.contains(" stack {") && slow {
            return Err(timed_out());
        }
        Ok(if q.contains("GitlabVersion") {
            version()
        } else if q.contains("GitlabTracked") {
            watched_answer(vars, |iid| {
                mr_at("forge/other", iid, &format!("o/{iid}"), "main")
            })
        } else if q.contains("GitlabAuthored") {
            page(vec![project_mr(3)], None)
        } else if q.contains("GitlabStack") {
            stacks_answer(vars, |_, _| Value::Null)
        } else {
            json!({"data":{"project":null}})
        })
    });
    let ids = stack_watched_ids(&[8]);
    let b = watched_view(&p, &ids, PageSize::Full).unwrap();
    let row = b.tracked[0].row.as_ref().unwrap();
    assert!(row.stack.is_none() && !row.capabilities.native_stacks);
    assert!(!b.rows[0].capabilities.native_stacks);
    assert_eq!(b.pagination.pages(), PageSize::Tiny);
    let alone = p.fetch_tracked(&ids, "robin", &Default::default()).unwrap();
    let row = alone.tracked[0].row.as_ref().unwrap();
    assert!(row.stack.is_none() && !row.capabilities.native_stacks);
}

/// What watched rows cost in stack reads (each entry: the projects in each
/// read): none of their own when they fit the page's read (20 projects);
/// one when no page row was read with them; one more in the worst case, a
/// page across 20 projects and watched rows in 20 others; none in a view
/// that keeps GitLab's last step.
#[test]
fn watched_rows_add_a_stack_read_only_when_they_do_not_fit() {
    for (page_projects, watched, pages, reads) in [
        (1, 3, PageSize::Full, vec![4]),
        (0, 3, PageSize::Full, vec![3]),
        (20, 20, PageSize::Full, vec![20, 20]),
        (1, 3, PageSize::Tiny, vec![]),
    ] {
        let sent = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = sent.clone();
        let p = provider(move |q, vars| {
            Ok(if q.contains("GitlabVersion") {
                version()
            } else if q.contains("GitlabTracked") {
                watched_answer(vars, |iid| {
                    mr_at(&format!("watched/p{iid}"), iid, &format!("w/{iid}"), "main")
                })
            } else if q.contains("GitlabAuthored") {
                let rows = (1..=page_projects)
                    .map(|n| mr_at(&format!("board/p{n}"), 100 + n, &format!("b/{n}"), "main"))
                    .collect();
                page(rows, None)
            } else if q.contains("GitlabStack") {
                let paths = vars.iter().filter(|(k, _)| k.starts_with("path")).count();
                seen.lock().unwrap().push(paths);
                stacks_answer(vars, |_, _| Value::Null)
            } else {
                json!({"data":{"project":null}})
            })
        });
        let ids = stack_watched_ids(&(1..=watched).collect::<Vec<_>>());
        let b = watched_view(&p, &ids, pages).unwrap();
        assert_eq!(b.tracked.len(), watched as usize);
        assert_eq!(
            *sent.lock().unwrap(),
            reads,
            "{page_projects} {watched} {pages:?}"
        );
    }
}

/// Watched rows' native stacks come out as they did when their own read
/// carried `stack`. The mock answers `stack` wherever it is asked, so this
/// runs unchanged on the commit before.
#[test]
fn watched_rows_stacks_equal_stacks_from_their_own_read() {
    fn native(iid: &str) -> Value {
        match iid {
            "1" | "2" | "3" => json!([
                {"iid":"1","targetBranch":"main"},
                {"iid":"2","targetBranch":"o/1"},
                {"iid":"3","targetBranch":"o/2"}
            ]),
            "4" => json!([{"iid":"4","targetBranch":"main"}]),
            _ => Value::Null,
        }
    }
    let p = provider(|q, vars| {
        Ok(if q.contains("GitlabVersion") {
            version()
        } else if q.contains("GitlabTracked") {
            let stack = q.contains(" stack {");
            watched_answer(vars, |iid| {
                let target = if iid == 1 || iid == 4 {
                    "main".to_owned()
                } else {
                    format!("o/{}", iid - 1)
                };
                let mut mr = mr_at("forge/other", iid, &format!("o/{iid}"), &target);
                if stack {
                    mr["stack"] = native(&iid.to_string());
                }
                mr
            })
        } else if q.contains("GitlabAuthored") {
            page(vec![project_mr(5)], None)
        } else if q.contains("GitlabStack") {
            stacks_answer(vars, |_, iid| native(iid))
        } else {
            json!({"data":{"project":null}})
        })
    });
    let b = watched_view(&p, &stack_watched_ids(&[1, 2, 3, 4]), PageSize::Full).unwrap();
    let mut stacks: Vec<_> = b
        .tracked
        .iter()
        .filter_map(|t| t.row.as_ref())
        .map(|r| {
            (
                r.number,
                r.stack
                    .as_ref()
                    .map(|s| (s.number, s.size, s.position, s.base_ref_name.clone())),
            )
        })
        .collect();
    stacks.sort();
    let layer = |position| Some((1, 3, Some(position), "main".to_owned()));
    assert_eq!(
        stacks,
        [(1, layer(1)), (2, layer(2)), (3, layer(3)), (4, None)]
    );
}

/// A watched row read alone (the CLI's `pr`, each `watch` poll) whose stack
/// read GitLab refuses: the read answers without a native stack, and the
/// same provider does not ask the stack read again, so a `watch` run pays
/// that refusal once, not once a poll.
#[test]
fn a_refused_stack_read_for_a_row_read_alone_is_not_asked_again() {
    let stack_reads = Arc::new(AtomicUsize::new(0));
    let count = stack_reads.clone();
    let p = provider(move |q, vars| {
        if q.contains(" stack {") {
            count.fetch_add(1, Ordering::Relaxed);
            return Err(timed_out());
        }
        Ok(if q.contains("GitlabVersion") {
            version()
        } else if q.contains("GitlabTracked") {
            watched_answer(vars, |iid| {
                mr_at("forge/other", iid, &format!("o/{iid}"), "main")
            })
        } else {
            json!({"data":{"project":null}})
        })
    });
    let ids = stack_watched_ids(&[8]);
    for _poll in 0..3 {
        let read = p.fetch_tracked(&ids, "robin", &Default::default()).unwrap();
        let row = read.tracked[0].row.as_ref().unwrap();
        assert!(row.stack.is_none() && !row.capabilities.native_stacks);
    }
    assert_eq!(stack_reads.load(Ordering::Relaxed), 1);
}
