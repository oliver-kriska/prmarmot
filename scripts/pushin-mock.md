# Pushin provider development (not a support announcement)

This adapter is based on the published API as read on 2026-11-21 and was run
against a Pushin account the same day (My PRs, Review queue, All open, `pr`,
`watch` and the app window, one repository with four test PRs). The fixtures
have the keys and nulls of those live responses; every value is invented. The
mock never forwards a request to Pushin. One account and one repository are
not support: see the end of this file for what is still unchecked.

## Run the actual clients on localhost

From the repository root, with the pinned Rust toolchain:

```sh
cargo build -p prmarmot -p prmarmot-cli
python3 scripts/pushin-mock.py --run cli -- mine --json
python3 scripts/pushin-mock.py --run cli -- review --format markdown
python3 scripts/pushin-mock.py --run cli -- all --json
python3 scripts/pushin-mock.py --run app
python3 scripts/pushin-mock.py --view review --run app
python3 scripts/pushin-mock.py --view all_open --run app
```

The runner binds an OS-assigned **127.0.0.1** port, writes temporary config and
state, disables automatic update checks, removes inherited PRMARMOT/GH/GITHUB
environment variables, and supplies the disposable `fixture-only` token. It
prints the dev app PID; it does not replace or control an installed app. Close
that test window to finish and remove its temporary config. Do not use real
tokens. Links in fixtures deliberately point to `pushin.invalid`. The runner's
`--view all_open` writes `view = "all"`, the desktop config spelling.

What the mock copies from the live service: `head.sha` is null on every PR, so
CI is found only by asking `commits/<branch>/status` with the branch's slash
encoded as `%2F` (unencoded, Pushin answers 404), and that response carries the
resolved `sha`; a branch no workflow ran on answers `pending` with no statuses,
which the board shows as no CI; rate-limit headers come with every success;
`Link` URLs name `https://pushin.eu/api/v1/...`, with `rel="next"` until the
last page and `rel="prev"` after the first.

The six examples cover approved (without claiming mergeability), failed CI and
open comments, an author's reply to your review, no submitted review, a draft,
and requested changes. They reuse `core/tests/fixtures/pushin.json`. To test
pagination/truncation or error handling:

```sh
python3 scripts/pushin-mock.py --rows 120 --run cli -- all --pages 5 --json
python3 scripts/pushin-mock.py --fail-status 401 --run cli -- mine
python3 scripts/pushin-mock.py --fail-status 403 --run cli -- mine
python3 scripts/pushin-mock.py --fail-status 404 --run cli -- mine
python3 scripts/pushin-mock.py --fail-status 429 --run cli -- mine
python3 scripts/pushin-mock.py --ci-fail-status 403 --run cli -- all --json
```

`--fail-status` refuses even sign-in; `--ci-fail-status` affects only PR #2's
status request, leaving the other rows and their CI results intact. The runner
prints the total HTTP request count, including the client's login read.

Without `--run`, it stays up as a standalone server. For example
`python3 scripts/pushin-mock.py --port 8765` serves the API under
`http://127.0.0.1:8765/api/v1`. An isolated client's config is:

```toml
repo = "demo-labs/atlas"
scope = "repo"
automatic_update_checks = false
[auth]
provider = "pushin"
host = "127.0.0.1:8765"
mode = "token"
store = "file"
```

Supply `PRMARMOT_PUSHIN_TOKEN=fixture-only`. The existing
`prmarmot-cli auth login --with-token` stdin path also works with the selected
provider. Tokens are stored under `pushin:<host>`, never a GitHub credential key.
The hosted adapter accepts `pushin.eu` or `api.pushin.eu` but **do not test those
without authorized access**. Other hosts are refused. GitHub's default host,
token precedence, device flow, `gh` requests and refresh behavior are unchanged.

## Published API gaps and capabilities

All of these capabilities except `success_rate_limit_headers` are **false for
Pushin** against the 2026-11-21 published spec; the endpoints behind the first
rows answered 404 live. A test asserts the provider never asks for them.
Multiple flags split gaps whose parts can become available independently.

| Published API gap | Capability flags |
| --- | --- |
| Requested reviewers | `reviewer_requests`, `team_requests` |
| Queries across repositories | `all_repositories` |
| Merge state | `mergeability` |
| Diff size and commit list | `change_size`, `commits_since_review` |
| Embedded detail facts or conditional requests | `embedded_details`, `conditional_requests` |
| Rate headers on successful responses (**true**: sent live, not in the spec) | `success_rate_limit_headers` |
| Review-request and ready-for-review times | `review_request_times` |
| Other owners' collaborator repositories | `collaborator_repositories` |
| PR assignees | `assignees` |
| Bot/app account types | `bot_identity` |
| Sign-in without a pasted token | `device_flow` |
| Outdated review threads | `outdated_threads` |

`merge_queue`, `native_stacks`, and `reports` also remain false. GitHub retains
these capabilities; `conditional_requests` describes its REST API, not a new
GraphQL request policy. Configured agent/bot names remain a manual fallback.
Repository discovery covers owned and organization repositories, not every
collaborator repository; other repositories must be configured explicitly.

## Bounds and deliberate limitations

- One provider and one repository per run/view; My PRs, All open, and a weaker
  Review queue. No all-repositories search or reports on Pushin.
- Review queue labels are provisional: **Review-request notifications** means
  a `review_requested` notification was found, including read/Done entries via
  `all=true`; it does not prove a standing assignment. Future-snoozed entries
  are absent. **No submitted review** means another author's open, non-draft
  PR with a complete review window and no submitted review.
- No reviewer/team requests, mergeability/conflicts, size, merge queue, native
  stacks, review-request times, or commits-since-review count. The API omits a
  head repository, so branch trees are not inferred across possible forks.
  `is:conflict` and `state:waiting` (`state:requested`) report that their
  facts are unavailable; a review-request notification is not a standing
  request. `is:stale` lacks request times. `is:agent` can match configured
  author patterns only; `is:human` cannot establish that an unclassified
  author is human. These filters and their CLI flags carry the same warning.
  The CLI's board JSON lists unsupported active terms under
  `filters.unavailable` only when present. Submitted review states, CI,
  and drafts can still be filtered.
- Up to three 30-PR pages (90 raw PRs), 200 reviews and 200 comments per PR,
  300 notifications, 20 tracked PRs, and 300 HTTP requests per read. At most
  ten repository pages total (1,000 repositories) plus ten organization pages.
  Caps are visible as truncation. `Link` indicates another page; its URL is
  never followed. HTTP responses are capped at 8 MiB; redirects are refused.
- A FIFO cache holds 384 entries and at most 8 MiB of serialized payload.
  Reviews/comments use PR identity + `updated_at` and revalidate after three
  provider reads even if the timestamp is unchanged. A reply advanced the
  timestamp live; whether thread resolution does is untested, so unresolved
  counts can lag until revalidation. CI has no cache: every refresh reads the
  SHA if supplied, otherwise the encoded branch. A rerun can change terminal
  CI without changing the SHA or `updated_at`. No persistent cache.
- HTTP 401 means the supplied token was rejected (invalid, expired, or revoked
  are possible); an unthrottled 403 means access was denied, so check token
  permissions/scopes; 404 cannot distinguish hidden from missing. A 403/404
  from the status endpoint alone shows as no CI on that row. Auth and rate
  errors from that endpoint still fail the read.
- `X-RateLimit-*` feeds the budget display. Pushin sends it on every successful
  response (live; the spec documents it on 429 only); without it the budget
  stays unknown and advance reserve protection is unavailable. When known,
  fetches preserve the shared reserve. HTTP 429, and 403 with a numeric
  `Retry-After` or exhausted budget, trigger throttling. Numeric `Retry-After`
  wins over the reset epoch; the existing caller clamps the actual wait to
  60–900 seconds. No background runtime or extra refresh timer. Per-PR requests
  are serial.
- Partial review windows cannot establish approval/availability. Partial
  comment windows cannot establish whose turn it is. A refused detail request
  fails the read instead of inventing missing facts.

## Loopback request measurements (2026-11-30)

The progressive provider read over `HttpTransport` used the Python mock, a
fresh provider instance per view, and the same provider for four refreshes.
The mock's HTTP counter agreed with the sum of the costs. These counts exclude
login, discovery and tracked PRs. Refreshes 2 and 3 were warm; refresh 4
revalidated details and returned to the cold cost in every case.

| Fixture PRs | View | Rows returned | Pages | Cold / warm HTTP requests |
| ---: | --- | ---: | ---: | ---: |
| 35 | All open | 35 | 2 | 108 / 38 |
| 72 | My PRs | 48 | 2 | 146 / 50 |
| 72 | Review queue | 24 | 3 | 76 / 28 |
| 72 | All open | 72 | 3 | 220 / 76 |
| 120 | My PRs | 80 | 3 | 243 / 83 |
| 120 | Review queue (truncated) | 30 | 3 | 94 / 34 |
| 120 | All open (truncated) | 90 | 3 | 274 / 94 |

The actual CLI `all --pages 5 --json` returned all 35 rows for 109 requests
and 90 of 120 rows for 275 requests (truncation shown, no fourth page). Those
totals include `GET /user`; the CLI's JSON `rate_limit.cost` is the last read's
cost, not a sum across Load more calls. Neither loopback probe measures hosted
latency or proves live permissions, review semantics, or app rendering.

## What still needs live evidence and Oliver's decisions

Review/comment interpretation is spec-only: the latest standing verdict per
reviewer wins; a later COMMENTED review does not revoke an approval or change
request. A root comment's `resolved` controls its replies; chronological replies
identify who spoke last. Verify these against the live UI.

Still unchecked live: a submitted review (reviews are web-only and the test
account has no second user), review-request notifications, thread-resolution
timestamps, a board longer than one 30-PR page through the app (the `Link`
format and the last page were checked by hand), organization repositories,
token expiry and the 403 a scoped token gets. Nothing reports a conflict. Approve the per-PR request budget and the
weaker section wording before publishing support. The sign-in UI and shared
legacy error vocabulary still have GitHub-specific copy; no Pushin option is
advertised there. The Swift transport already supports GET plus headers, so
there is no foreign-protocol change and no iPad provider selection here.

Checks: `make check`, `make verify`, and
`RUSTUP_TOOLCHAIN=1.85 cargo check --locked -p prmarmot-core -p prmarmot-local -p prmarmot-cli --all-targets`.
The core suite also drives the provider through a fake transport and tests the
real HTTP transport against an ephemeral loopback listener, including refusal
to redirect a bearer token. GitHub goldens and parity fixtures stay unchanged.
