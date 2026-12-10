use std::collections::HashSet;

use chrono::{DateTime, Utc};

use super::*;
use crate::board::{BranchLayer, Ci, ReviewState, StackInfo};

fn row(number: u64, category: Category) -> BoardRow {
    BoardRow {
        id: format!("PR_{number}"),
        repo: "acme/widgets".into(),
        number,
        url: format!("https://github.com/acme/widgets/pull/{number}"),
        title: format!("Change {number}"),
        author: Some("alice".into()),
        draft: category == Category::Draft,
        category,
        ci: Ci::Pass,
        review_state: ReviewState::Waiting,
        created_at: "2026-12-01T10:00:00Z".into(),
        ..Default::default()
    }
}

/// A layer of native stack #7 in acme/widgets, `size` layers in all.
fn layer(number: u64, category: Category, position: Option<u64>, size: u64) -> BoardRow {
    let mut r = row(number, category);
    r.stack = Some(StackInfo {
        number: 7,
        size,
        base_ref_name: "main".into(),
        position,
        branch: None,
    });
    r
}

/// A PR of the branch tree rooted at #90, on `parent`'s head branch.
fn branch(number: u64, category: Category, parent: Option<u64>, depth: u64) -> BoardRow {
    let mut r = row(number, category);
    r.base_pr = parent;
    r.base_ref_name = Some(match parent {
        Some(p) => format!("feature/{p}"),
        None => "main".into(),
    });
    r.stack = Some(StackInfo {
        number: 90,
        size: 4,
        base_ref_name: r.base_ref_name.clone().unwrap(),
        position: Some(depth + 1),
        branch: Some(BranchLayer { parent, depth }),
    });
    r
}

fn computed(rows: &[BoardRow], mode: Mode) -> Vec<StackOrder> {
    stack_orders(rows, mode, |_| false)
}

/// The PR numbers marked Review first.
fn firsts(rows: &[BoardRow], orders: &[StackOrder]) -> Vec<u64> {
    rows.iter()
        .zip(orders)
        .filter(|(_, order)| order.review_first())
        .map(|(row, _)| row.number)
        .collect()
}

#[test]
fn the_lower_of_two_requested_layers_is_read_first() {
    let rows = vec![
        layer(43, Category::Todo, Some(2), 2),
        layer(41, Category::Todo, Some(1), 2),
    ];
    let orders = computed(&rows, Mode::Review);
    assert_eq!(firsts(&rows, &orders), [41]);
    assert_eq!(orders[1].review_before, [43]);
    assert_eq!(
        review_first_detail(&orders[1]).as_deref(),
        Some("Review this before #43.")
    );
    assert_eq!(review_first_detail(&orders[0]), None);

    // The same chain matched by branches.
    let rows = vec![
        branch(41, Category::Todo, None, 0),
        branch(43, Category::Todo, Some(41), 1),
    ];
    let orders = computed(&rows, Mode::Review);
    assert_eq!(firsts(&rows, &orders), [41]);
}

#[test]
fn several_later_reviews_get_one_sentence() {
    let rows = vec![
        layer(41, Category::Todo, Some(1), 3),
        layer(42, Category::Todo, Some(2), 3),
        layer(43, Category::Todo, Some(3), 3),
    ];
    let orders = computed(&rows, Mode::Review);
    assert_eq!(firsts(&rows, &orders), [41]);
    assert_eq!(orders[0].review_before, [42, 43]);
    assert_eq!(
        review_first_detail(&orders[0]).as_deref(),
        Some("Other requested reviews build on this one.")
    );
}

#[test]
fn a_lower_layer_outside_the_filter_still_comes_first() {
    // #41 → #43 → #45, all requested. A filter that hides #41 leaves #43
    // without the cue: the order is computed over every loaded row.
    let rows = vec![
        branch(41, Category::Todo, None, 0),
        branch(43, Category::Todo, Some(41), 1),
        branch(45, Category::Todo, Some(43), 2),
    ];
    let all = computed(&rows, Mode::Review);
    assert_eq!(firsts(&rows, &all), [41]);
    assert!(!all[1].review_first());
}

#[test]
fn a_snoozed_layer_takes_no_part_on_either_side() {
    let rows = vec![
        layer(41, Category::Todo, Some(1), 2),
        layer(43, Category::Todo, Some(2), 2),
    ];
    let snoozed: HashSet<&str> = ["PR_41"].into();
    let orders = stack_orders(&rows, Mode::Review, |r| snoozed.contains(r.id.as_str()));
    assert!(orders.iter().all(|order| !order.review_first()));
}

#[test]
fn siblings_and_a_standalone_request_get_no_cue() {
    // #41 and #43 both build on #40, which is not yours to review.
    let rows = vec![
        branch(40, Category::Done, None, 0),
        branch(41, Category::Todo, Some(40), 1),
        branch(43, Category::Todo, Some(40), 1),
        row(50, Category::Todo),
    ];
    let orders = computed(&rows, Mode::Review);
    assert!(firsts(&rows, &orders).is_empty());

    // With #40 requested too, the root comes first, before both.
    let mut rows = rows;
    rows[0].category = Category::Todo;
    let orders = super::stack_orders(&rows, Mode::Review, |_| false);
    assert_eq!(firsts(&rows, &orders), [40]);
    assert_eq!(orders[0].review_before, [41, 43]);
}

#[test]
fn independent_branches_each_have_their_own_start() {
    // #40 (not requested) → #41 → #42 and #40 → #43 → #44.
    let rows = vec![
        branch(40, Category::Available, None, 0),
        branch(41, Category::Todo, Some(40), 1),
        branch(42, Category::Todo, Some(41), 2),
        branch(43, Category::Todo, Some(40), 1),
        branch(44, Category::Todo, Some(43), 2),
    ];
    let orders = computed(&rows, Mode::Review);
    assert_eq!(firsts(&rows, &orders), [41, 43]);
    assert_eq!(orders[1].review_before, [42]);
    assert_eq!(orders[3].review_before, [44]);
}

#[test]
fn only_reviews_requested_from_you_take_part() {
    for other in [Category::Available, Category::Done, Category::Draft] {
        // Below: an optional or finished review does not come first.
        let rows = vec![
            layer(41, other, Some(1), 2),
            layer(43, Category::Todo, Some(2), 2),
        ];
        assert!(firsts(&rows, &computed(&rows, Mode::Review)).is_empty());
        // Above: nothing requested builds on the request.
        let rows = vec![
            layer(41, Category::Todo, Some(1), 2),
            layer(43, other, Some(2), 2),
        ];
        assert!(firsts(&rows, &computed(&rows, Mode::Review)).is_empty());
    }
    // A notification from a provider without standing review requests is
    // not a request.
    let unrequested = |mut r: BoardRow| {
        r.capabilities = crate::provider::Capabilities {
            reviewer_requests: false,
            ..crate::provider::Capabilities::GITHUB
        };
        r
    };
    let rows = vec![
        unrequested(layer(41, Category::Todo, Some(1), 2)),
        unrequested(layer(43, Category::Todo, Some(2), 2)),
    ];
    assert!(firsts(&rows, &computed(&rows, Mode::Review)).is_empty());
    // A thread returned to you makes a reviewed PR requested again; the
    // next computation, after the turns follow-up, sees it.
    let mut rows = vec![
        layer(41, Category::Done, Some(1), 2),
        layer(43, Category::Todo, Some(2), 2),
    ];
    assert!(firsts(&rows, &computed(&rows, Mode::Review)).is_empty());
    rows[0].category = Category::Todo;
    assert_eq!(firsts(&rows, &computed(&rows, Mode::Review)), [41]);
}

#[test]
fn review_first_is_the_review_queues_only() {
    for mode in [Mode::Authored, Mode::AllOpen] {
        let rows = vec![
            layer(41, Category::Todo, Some(1), 2),
            layer(43, Category::Todo, Some(2), 2),
        ];
        assert!(firsts(&rows, &computed(&rows, mode)).is_empty());
    }
}

#[test]
fn a_position_gap_orders_two_layers_but_says_nothing_of_the_missing_one() {
    let rows = vec![
        layer(41, Category::Todo, Some(1), 3),
        layer(45, Category::Todo, Some(3), 3),
    ];
    let orders = computed(&rows, Mode::Review);
    assert_eq!(firsts(&rows, &orders), [41]);
    assert_eq!(
        orders[1].builds_on,
        Some(BuildsOn {
            number: 41,
            kind: BuildsOnKind::Native
        })
    );
    assert_eq!(orders[1].unloaded_below, Some(2));
    assert_eq!(orders[0].unloaded_below, None);
    assert_eq!(orders[0].builds_on, None);
}

#[test]
fn an_ambiguous_position_proves_no_order() {
    // Two rows claim layer 1: neither is proven, and either could precede
    // layer 2, so no layer is first.
    let rows = vec![
        layer(41, Category::Todo, Some(1), 3),
        layer(42, Category::Todo, Some(1), 3),
        layer(43, Category::Todo, Some(2), 3),
    ];
    let orders = computed(&rows, Mode::Review);
    assert!(firsts(&rows, &orders).is_empty());
    assert_eq!(orders[2].builds_on, None);
    assert_eq!(orders[2].unloaded_below, None);

    // A requested layer without a position could be the lowest.
    let rows = vec![
        layer(40, Category::Todo, None, 3),
        layer(41, Category::Todo, Some(1), 3),
        layer(43, Category::Todo, Some(3), 3),
    ];
    let orders = super::stack_orders(&rows, Mode::Review, |_| false);
    assert!(firsts(&rows, &orders).is_empty());
    // ...and could sit in the gap, so the gap is not known to be empty.
    assert_eq!(orders[2].unloaded_below, None);

    // Layers above that prove no position give the first nothing to come
    // before.
    let rows = vec![
        layer(41, Category::Todo, Some(1), 3),
        layer(43, Category::Todo, Some(2), 3),
        layer(44, Category::Todo, Some(2), 3),
    ];
    let orders = super::stack_orders(&rows, Mode::Review, |_| false);
    assert_eq!(firsts(&rows, &orders), Vec::<u64>::new());
}

#[test]
fn an_ambiguous_layer_above_leaves_the_proven_start() {
    // Layers 2 claimed twice sit above layer 1: #41 is still first, before
    // the one proven layer above it.
    let rows = vec![
        layer(41, Category::Todo, Some(1), 4),
        layer(42, Category::Todo, Some(2), 4),
        layer(43, Category::Todo, Some(2), 4),
        layer(44, Category::Todo, Some(4), 4),
    ];
    let orders = computed(&rows, Mode::Review);
    assert_eq!(firsts(&rows, &orders), [41]);
    assert_eq!(orders[0].review_before, [44]);
}

#[test]
fn stacks_in_other_repositories_or_numbers_are_separate() {
    let mut other = layer(43, Category::Todo, Some(2), 2);
    other.repo = "acme/gears".into();
    let mut renumbered = layer(44, Category::Todo, Some(2), 2);
    renumbered.stack.as_mut().unwrap().number = 8;
    let rows = vec![layer(41, Category::Todo, Some(1), 2), other, renumbered];
    assert!(firsts(&rows, &computed(&rows, Mode::Review)).is_empty());
}

#[test]
fn a_branch_match_into_a_native_stack_stays_a_branch_fact() {
    let mut plain = row(50, Category::Await);
    plain.base_pr = Some(41);
    plain.base_ref_name = Some("feature/base".into());
    let rows = vec![layer(41, Category::Await, Some(1), 2), plain];
    let orders = computed(&rows, Mode::Authored);
    assert_eq!(
        orders[1].builds_on,
        Some(BuildsOn {
            number: 41,
            kind: BuildsOnKind::Branch
        })
    );
    assert_eq!(orders[1].merge_target.as_deref(), Some("feature/base"));
}

#[test]
fn the_nearest_proven_lower_layer_is_named() {
    let rows = vec![
        layer(41, Category::Await, Some(1), 3),
        layer(42, Category::Await, Some(2), 3),
        layer(43, Category::Await, Some(3), 3),
    ];
    let orders = computed(&rows, Mode::Authored);
    assert_eq!(orders[2].builds_on.unwrap().number, 42);
    assert_eq!(orders[2].merge_target, None);
}

fn approved(mut r: BoardRow) -> BoardRow {
    r.review_state = ReviewState::Approved;
    r.note = "🟢 approved — mergeable".into();
    r
}

#[test]
fn an_approved_upper_row_states_what_it_builds_on_without_a_verdict() {
    let rows = vec![
        layer(41, Category::Action, Some(1), 2),
        approved(layer(43, Category::Await, Some(2), 2)),
    ];
    let orders = computed(&rows, Mode::Authored);
    assert_eq!(
        builds_on_fact(Mode::Authored, &rows[1], &orders[1]).as_deref(),
        Some("Lower layer #41 is open")
    );
    // Only the Approved band says it.
    assert_eq!(builds_on_fact(Mode::Authored, &rows[0], &orders[0]), None);
    assert_eq!(builds_on_fact(Mode::Review, &rows[1], &orders[1]), None);

    let rows = vec![
        branch(41, Category::Action, None, 0),
        approved(branch(43, Category::Await, Some(41), 1)),
    ];
    let orders = super::stack_orders(&rows, Mode::AllOpen, |_| false);
    assert_eq!(
        builds_on_fact(Mode::AllOpen, &rows[1], &orders[1]).as_deref(),
        Some("Targets #41's branch")
    );
    // No loaded row proves an open lower layer: nothing is said.
    let alone = vec![approved(layer(43, Category::Await, Some(2), 2))];
    let orders = super::stack_orders(&alone, Mode::Authored, |_| false);
    assert_eq!(builds_on_fact(Mode::Authored, &alone[0], &orders[0]), None);
}

#[test]
fn a_failing_lower_layer_changes_neither_the_upper_note_nor_the_count() {
    use crate::status::{need_you_count, row_needs_you};
    let mut lower = layer(41, Category::Action, Some(1), 2);
    lower.ci = Ci::Fail;
    lower.blockers = vec![crate::board::Blocker::CiFailing];
    let upper = approved(layer(43, Category::Await, Some(2), 2));
    let rows = vec![lower, upper];
    let before: Vec<(String, Category, bool)> = rows
        .iter()
        .map(|r| (r.note.clone(), r.category, row_needs_you(r)))
        .collect();
    let orders = computed(&rows, Mode::Authored);
    assert!(orders[1].builds_on.is_some());
    let after: Vec<(String, Category, bool)> = rows
        .iter()
        .map(|r| (r.note.clone(), r.category, row_needs_you(r)))
        .collect();
    assert_eq!(before, after);
    assert_eq!(rows[1].note, "🟢 approved — mergeable");
    assert_eq!(need_you_count(&rows, |_| false), 1);
}

fn now() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-12-10T10:00:00Z")
        .unwrap()
        .with_timezone(&Utc)
}

fn stack_lines(row: &BoardRow, mode: Mode, order: &StackOrder) -> Vec<String> {
    RequestNoun::Pull
        .detail_items_ordered(row, mode, now(), 0, order)
        .into_iter()
        .filter(|item| item.kind == crate::detail::DetailKind::Stack)
        .map(|item| item.text)
        .collect()
}

#[test]
fn details_name_the_open_pr_once_with_its_state() {
    // Review first.
    let rows = vec![
        layer(41, Category::Todo, Some(1), 2),
        layer(43, Category::Todo, Some(2), 2),
    ];
    let orders = computed(&rows, Mode::Review);
    assert_eq!(
        stack_lines(&rows[0], Mode::Review, &orders[0]),
        [
            "Review this before #43.",
            "Stack #7 · Layer 1 of 2 · Base: main"
        ]
    );
    assert_eq!(
        stack_lines(&rows[1], Mode::Review, &orders[1]),
        [
            "Lower layer: #41 · Open",
            "Stack #7 · Layer 2 of 2 · Base: main"
        ]
    );

    // A native gap: the slot below is known to be empty.
    let rows = vec![
        layer(41, Category::Await, Some(1), 3),
        layer(45, Category::Await, Some(3), 3),
    ];
    let orders = super::stack_orders(&rows, Mode::Authored, |_| false);
    assert_eq!(
        stack_lines(&rows[1], Mode::Authored, &orders[1]),
        [
            "Lower layer: #41 · Open",
            "Layer 2 isn't loaded",
            "Stack #7 · Layer 3 of 3 · Base: main"
        ]
    );

    // A branch tree: the parent once, with the merge target; the tree line
    // no longer repeats it.
    let rows = vec![
        branch(41, Category::Await, None, 0),
        branch(43, Category::Await, Some(41), 1),
    ];
    let orders = super::stack_orders(&rows, Mode::Authored, |_| false);
    assert_eq!(
        stack_lines(&rows[1], Mode::Authored, &orders[1]),
        [
            "Based on #41 · Open. Merge target: feature/41",
            "Branch tree #90"
        ]
    );
    // Outside the Approved band, and in every view.
    assert_eq!(
        stack_lines(&rows[1], Mode::AllOpen, &orders[1]),
        stack_lines(&rows[1], Mode::Authored, &orders[1])
    );
    // The root keeps its line.
    assert_eq!(
        stack_lines(&rows[0], Mode::Authored, &orders[0]),
        ["Branch tree #90 · Root among loaded PRs · Base: main"]
    );

    // The two-column panel keeps "Lower layer" as a label.
    let fields = RequestNoun::Pull.detail_fields_ordered(
        &layer(43, Category::Todo, Some(2), 2),
        Mode::Review,
        now(),
        0,
        &StackOrder {
            builds_on: Some(BuildsOn {
                number: 41,
                kind: BuildsOnKind::Native,
            }),
            ..StackOrder::default()
        },
    );
    assert!(fields
        .iter()
        .any(|f| f.label == Some(LOWER_LAYER_LABEL) && f.value == "#41 · Open"));
}

#[test]
fn details_without_an_order_read_as_before() {
    let rows = [
        branch(41, Category::Await, None, 0),
        branch(43, Category::Await, Some(41), 1),
    ];
    let plain = RequestNoun::Pull.detail_lines(&rows[1], Mode::Authored, now(), 0);
    let empty = RequestNoun::Pull.detail_lines_ordered(
        &rows[1],
        Mode::Authored,
        now(),
        0,
        &StackOrder::default(),
    );
    assert_eq!(plain, empty);
    assert!(plain
        .iter()
        .any(|l| l == "Branch tree #90 · Based on #41 · Base: feature/41"));
}

#[test]
fn a_gap_is_known_only_when_every_loaded_layer_has_its_own_place() {
    // Positions 1, 1, 3 of 3: the duplicate could be layer 2, so the gap
    // below #45 is not known to be empty.
    let rows = vec![
        layer(41, Category::Await, Some(1), 3),
        layer(42, Category::Await, Some(1), 3),
        layer(45, Category::Await, Some(3), 3),
    ];
    let orders = computed(&rows, Mode::Authored);
    assert_eq!(orders[2].unloaded_below, None);
    assert!(!stack_lines(&rows[2], Mode::Authored, &orders[2])
        .iter()
        .any(|line| line.contains("isn't loaded")));

    // Positions 1, 3 of 3: layer 2 is known to be missing.
    let rows = vec![
        layer(41, Category::Await, Some(1), 3),
        layer(45, Category::Await, Some(3), 3),
    ];
    let orders = computed(&rows, Mode::Authored);
    assert_eq!(orders[1].unloaded_below, Some(2));
    assert!(stack_lines(&rows[1], Mode::Authored, &orders[1])
        .contains(&"Layer 2 isn't loaded".to_string()));
}

#[test]
fn the_tree_line_stays_short_only_when_the_line_above_names_its_target() {
    // A tree whose recorded base no longer matches the PR's merge target
    // keeps its whole line.
    let mut upper = branch(43, Category::Await, Some(41), 1);
    if let Some(stack) = upper.stack.as_mut() {
        stack.base_ref_name = "feature/old".into();
    }
    let rows = vec![branch(41, Category::Await, None, 0), upper];
    let orders = computed(&rows, Mode::Authored);
    assert_eq!(
        stack_lines(&rows[1], Mode::Authored, &orders[1]),
        [
            "Based on #41 · Open. Merge target: feature/41",
            "Branch tree #90 · Based on #41 · Base: feature/old"
        ]
    );
}
