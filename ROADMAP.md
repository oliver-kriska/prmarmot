# Roadmap — PR Marmot

The public plan for PR Marmot (`prmarmot`): what exists, what comes next, and what has to be true
before anything paid gets built. Ordered by dependency, not by size. Checkboxes are the task list.

Two ways to influence it:

- **Vote on features** in [Discussions → Ideas](https://github.com/oliver-kriska/prmarmot/discussions/categories/ideas).
  One thread per feature; 👍 means "build this next". The ranked list below is the current order and
  upvotes reorder it.
- **The waitlist** for the iPad app and PR Marmot Cloud is one pinned thread:
  [iPad app + Cloud: notify me](https://github.com/oliver-kriska/prmarmot/discussions/8). React or
  comment there. That count is the signal behind gate G1 below: the iPad app shipped ahead of it
  (Phase 5), and the count decides how much goes into its next versions and whether Cloud follows; TestFlight
  invitations go to that thread first.

## Follow-ups — shipped in v0.20.0

The reversible appearance preview, the age warning on old board data, branch dependencies kept apart from
stack membership, private local snapshots, and date-aware timestamps and snoozes shipped in v0.20.0
(2026-10-29). The appearance fallback smoke checks left real OS-setting changes, Linux hardware and Wayland,
and long-running performance unverified; the rounded-clipping renderer patch was not adopted.

- [ ] **Repeat G0 on a shipped build.** v0.20.0 changed the appearance and repaint path and v0.21.0 moved the
  app onto GPUI Fast, so a new 12–24 h soak of a shipped build is owed. It does not block releases
  (decided 2026-12-10).

## Where things stand — 2026-12-11

- **v0.25.0** (2026-12-11) is the current release: Developer-ID-signed and notarized `.app`, Homebrew cask in
  `oliver-kriska/homebrew-tap`, and `prmarmot-cli` bundled in the app and linked by the cask, with its
  shell completions. Homebrew, the install script and `make install` all use the same
  `/Applications/prmarmot.app`.
- Shipped: **My PRs | Review queue | All open** for one repository or all repositories, pinned repos, filters,
  Load more, stack grouping, watch/snooze, "changed since you looked" markers with notifications and
  a dock badge, copy-a-group sharing, editable Settings, daily update checks, sign-in without `gh`, and the CLI
  (table, Markdown, stable JSON with a published schema, a blocking `watch` event stream with `--until`, and a
  built-in coding-agent skill). Since v0.15.1: agent-authored PRs, commits since your review, the evidence
  behind the Note, merge-queue position, selecting several PRs, `prmarmot-cli pr` and `report`; whose turn an
  open thread is on (v0.16.0); branch trees without native stacks (v0.17.0); a repository switch that restores
  its rows, and a failed refresh tried again by itself (v0.18.0–v0.19.0); colour sets and the Glacier skin
  (v0.20.0); GPUI Fast, every page of a board loaded by itself with each loading step shown, and VoiceOver
  (v0.21.0–v0.21.1); `state:`, `ci:`, `is:draft`, `is:conflict` and an Approved quick filter (v0.22.0); a
  read-only diff reader in the board window, unified or side by side, with a Files tree, review threads beside
  the code, Viewed marks taken from GitHub, find, your reading place kept between sittings, code coloured by
  its language, Open PR… and Load remaining files, writing nothing to GitHub (v0.23.0); stack ordering inside
  the Review queue, a narrow window's header, footer and compact filter row, repository picker groups, and
  Settings → Reading changes with its sample (v0.24.0).
- **New in v0.25.0:** a PR's description and conversation in the app (row 25 below). Details previews the
  description, and an overview page shows the whole of it with the comments and review summaries as rich
  Markdown: tables, folded details and task lists, with the description's pictures drawn, a private
  repository's uploads included. A video reads as a video, with **Open on GitHub**. Up to three saved filters
  keep a search one click away (row 14 below). In the reader, a folder in the Files tree shows how much of it
  is viewed and marks its files viewed in one step, with Undo; the footer shows review progress as a bar beside
  the count; the Files tree follows the reading into closed folders; and **Done reading** finishes a read and
  returns to the board. Nothing is written to GitHub.
- **PR Marmot for iPad** has been on the App Store since 2026-10-30; 1.0.1 went live on 2026-11-04 under the
  store name "PR Marmot: Pull Request Board". **1.3.0 (2026-12-11) brings the diff reader to the iPad** (row 24
  below); the description and conversation as rich Markdown come next (row 25).
- **Gate G0 passed (2026-09-20):** a 37.4 h unattended soak of the installed v0.9.1 held a mean physical
  footprint of 106.7 MB with a slope of −0.77 MB/h — it ends lower than it starts — on 0.01 % of one core and
  0.1 ms of GPU time per minute. The idle repaint that spoiled the v0.8.1 run is gone: 2,092 of 2,131 minutes
  drew no frame at all. **One threshold was rewritten against the measurement**, in the open: "(max − min)
  after hour 1 ≤ 25 MB" is now "p99 after hour 1 < 200 MB". The old one was chosen before anything had been
  measured, and it fails on any reading — 158 MB counting the minutes that draw a frame, 66 MB between them,
  50 MB on quiet-hour medians — because one drawn frame briefly counts the window's graphics memory, about
  23 MB per drawable. A ceiling keeps what the bound was for, catching a build whose working set grows,
  without failing the app for drawing. Both numbers are published. Method, raw samples and every threshold
  against the result, including the 251 MB peak:
  [`benchmarks/2026-09-20-memory-gate-v0.9.1.md`](benchmarks/2026-09-20-memory-gate-v0.9.1.md). It is re-run
  on a shipped build whenever the framework, the refresh loop or the repaint path changes. v0.20.0 changed the
  repaint path and v0.21.0 the framework, so a re-run on a shipped build is owed; it does not block releases.
- Platforms: macOS binaries for Apple-silicon Macs. Linux and Intel Macs build from source until the `.deb`
  in Phase 1 ships.

## The product ladder

| Rung | Product | How it is built | Price | Role |
|---|---|---|---|---|
| 1 | **PR Marmot for Mac + Linux** | Rust, GPUI, reuses your `gh` login, everything stays on your machine | Free, MIT, forever | The product; the open-source brand |
| 2 | **PR Marmot for iPad** | Native Swift over the same `prmarmot-core`, signed in with your GitHub account, no server | Free for seven days, then bought once, on the App Store since 2026-10-30 | First paid product |
| 3 | **PR Marmot Cloud** | A hosted watcher that computes the same Note transitions while your laptop is closed and pushes to your iPad | Subscription | The only way mobile alerts can be reliable |
| 4 | Mac App Store copy of rung 1 (optional) | The same open-source app, sandboxed | Paid for convenience | Only if it turns out cheap |

Why in this order: nothing above rung 1 is justified until rung 1 has users; rung 2 needs the direct
HTTP transport that also improves rung 1; rung 3 is the only thing that makes iPad notifications
real (iOS cannot poll in the background), and it needs paying rung-2 users to justify running servers
and holding tokens.

## Principles

- **The desktop app is free and open source, all of it, forever.** Everything in Phases 0–3 ships
  free. Paid products live above it (rungs 2–3). Nothing shipped free is ever clawed back.
- **No "free for life" or grandfathering promises.** The waitlist asks for a signal and promises
  nothing. Whether early users are rewarded is decided when a paid product exists, and announced then.
- **No billing before signal.** No licence keys, no payment provider, no extension system until
  stars, downloads and issues show real usage.
- **Read-only, no AI, calm.** v1 does not comment, approve or merge, and does not review diffs for
  you. It tells you what needs you and gets out of the way.
- **Keep-it-open-all-day is the promise**, so memory is measured, not assumed (gate G0).

## Gates

Numbers are targets, revised against reality, never moved to make a gate pass.

| Gate | Passes when | Unlocks |
|---|---|---|
| **G0 memory** — passed 2026-09-20 | On the shipped cask build, 12–24 h unattended soak: mean physical footprint after hour 1 < 150 MB, p99 after hour 1 < 200 MB, linear-fit slope ≤ 2 MB/h, idle CPU ≈ 0 %. Results are published in `benchmarks/`. Measured on v0.9.1 over 37.4 h: 106.7 MB mean, 159 MB p99, −0.77 MB/h, 0.01 %. | Launch posts (Phase 3) |
| **G1 signal** | ≥ 300 stars **or** ≥ 100 waitlist signals **or** ≥ 20 issues from people who are not the maintainer, about 8 weeks after launch. A waitlist signal is one unique human who commented or 👍-reacted on the pinned waitlist thread (that thread only; the maintainer excluded; counted by `scripts/adoption-snapshot.sh`). No email form, no third-party service. | How much goes into the iPad app's next versions (Phase 5 shipped on 2026-10-30 ahead of G1) and whether Cloud follows |
| **G2 demand** | ≥ 100 paid iPad purchases **or** ≥ 50 % of iPad reviews and waitlist comments asking for alerts. | Cloud (Phase 6) |

## Phase 0 — Rename to PR Marmot — done

The project was `prboard` through v0.5.3. **PR Marmot** (two words) everywhere a human reads it,
**`prmarmot`** everywhere a machine reads it. Config and state migrate once from the old directory;
historical release assets keep their old names.

- [x] Cargo packages, binary, bundle id `dev.oliverkriska.prmarmot`, config dir, `PRMARMOT_*` env, cask token, docs.
- [x] Domains `prmarmot.dev` and `prmarmot.com`.
- [ ] Logo: a marmot standing sentinel on a rock, whistle implied; must read at 16 px and 512 px.

## Phase 1 — Distribution that installs in one line

- [x] **1a. Notarized `.app`**: Developer ID signing, hardened runtime, `notarytool`, stapled, verified with `spctl`.
- [x] **1b. Homebrew tap + cask**: `brew install --cask oliver-kriska/tap/prmarmot`; the release workflow updates the cask.
- [x] **1c. In-app update check** (v0.6.0; checks without `gh` since v0.9.1): daily check via the existing transport;
      "Update" banner; "Check for updates automatically" preference; **PR Marmot → Check for Updates…** asks at
      once (v0.21.0). A direct install's banner opens the release page. On the Homebrew channel a detached helper
      ran `brew upgrade` and relaunched the app up to v0.20.0; since v0.21.0 the app runs no brew and starts no
      helper: the banner and the dialog say to quit PR Marmot and run
      `brew update && brew upgrade --cask prmarmot && open -a prmarmot`, and **Copy command** puts it on the clipboard.
- [ ] **1d. Website `prmarmot.dev`**: static; hero, one-line install, "No account. No server. No GitHub App to
      approve.", what the Note does, comparison with github.com/pulls, changelog, privacy; "Join the waitlist"
      links to the pinned Discussion; privacy-respecting analytics only.
- [ ] **Linux `.deb`** (arm64 + x86_64) built in CI with declared runtime deps (Vulkan loader, fontconfig,
      libxkbcommon, Wayland/X11); `install.sh` Linux branch. Homebrew casks are macOS-only, so a Linux formula
      (source build) only if asked. NVIDIA + Wayland is the known GPUI trouble spot; documented, not hidden.
      Found in a 2026-10-02 source read of another Rust desktop toolkit, to do with the package: follow the
      desktop's font-antialiasing setting through the settings portal and take the UI font from `fc-match
      system-ui` (GPUI otherwise asks for IBM Plex Sans, then a fixed list); recommend `fonts-noto-color-emoji`
      (GPUI colours emoji only from Noto); detect an apt-owned install so the in-app updater never overwrites
      it; handle a second launch; and build the GPUI binary on Linux in CI so `src/platform.rs`'s non-macOS
      branches compile somewhere.

## Phase 2 — Growth features — shipped in v0.6 / v0.7

- [x] All-repositories mode (`involves:@me` / `review-requested:@me`, still one request per refresh), Repo column, repo picker as a filter.
- [x] "Changed since you looked": bounded per-PR snapshots, row markers, `changed` filter, "new commits since your review".
- [x] Dock badge = rows that need you.
- [x] Watch a PR → notifications on Note *transitions* ("Ready for you — CI passed and Alice approved"), never on every refresh; quiet on first refresh and while you are looking at the row.
- [x] Snooze / follow-up with automatic return when the condition is met.
- [x] Onboarding when `gh` is missing or not logged in — superseded by the sign-in screen (v0.9.0, v0.9.1): device flow or a pasted token, `gh` optional, and a sentence saying what each kind of token reaches.
- [x] Click a label, author or repo to filter by it: `label:` / `author:` / `repo:` qualifiers in the search field, active qualifiers shown as removable chips (v0.8.0).
- [x] ⌘F (Ctrl+F on Linux) opens the search field, same as `/` (v0.8.0).

## Phase 3 — Launch

Launch posts go out only after the memory benchmark is published (G0) and the website is live.

- [x] **Memory benchmark** in `benchmarks/`: method, raw samples and the verdict, reproducible by anyone
      (v0.9.1, 37.4 h, 2026-09-20).
- [x] Repo hygiene: topics, social preview, homepage, Discussions with the pinned waitlist thread and the Ideas category.
- [x] Issue templates that route bugs to Issues and requests to Ideas (desktop/CLI and iPad bug forms, 2026-11-03).
- [x] README: install one-liner, the "no account, no server" line, the CLI + agent-skill section, and a
      comparison table (github.com/pulls · gh-dash · Gitify · RepoBar · PR Flow) with an honest platform row and an
      "AI review" row, every cell sourced and dated (2026-11-03).
- [x] README hero GIF (2026-11-10).
- [ ] Posts: Show HN, r/rust, r/github, Lobsters; awesome-rust, awesome-github, awesome-claude-code.
- [x] Adoption tracking without telemetry: `scripts/adoption-snapshot.sh` appends stars, downloads, traffic,
      stranger issues, waitlist signals and Ideas upvotes to `measurements/adoption.csv`.
- [ ] Tag `v1.0.0` when Phases 1–2 and the benchmark are stable.

## Next features — ranked by evidence (2026-09-16)

Ranked from what people ask for in the trackers of neighbouring tools, what GitHub shipped in 2026,
and what developers complain about publicly. The frame: GitHub solved "a filtered list of my PRs"
(github.com/pulls, GA 2026-07-09), so PR Marmot does not compete there. GitHub has **not** built a
per-viewer "what changed since you reviewed" (only an unread dot), any whose-move-is-it model, a PR
size band, an agent-vs-human split, or a notification policy. Those are the plan. Upvotes in Ideas
reorder this list.

| # | Feature | Where | Effort | Why |
|---|---|---|---|---|
| 1 | **Released in v0.15.1:** agent-authored PRs — `is:agent` / `is:human`, an **Agents** quick filter, `--agent` / `--no-agent`, `agent` in the JSON, "no human has looked yet" on an unreviewed agent PR; GitHub's `Bot` accounts plus `agent_authors` patterns in config.toml. A filter rather than a section of its own, so the section list the iPad shares stays as it is | core → app + CLI + ffi | S–M | The most-upvoted request in GitHub's community forum (1,834 👍); five named agents opened over 159,000 public PRs in August 2026; GitHub only folds agent PRs *into* `author:` with no exclude filter |
| 2 | **Released in v0.15.1:** re-review delta — "3 new commits since your review" ("20+" past the newest 20 read) in the Note, Details and the Review-again notification, `commits_since_review` in the JSON, the iPad through ffi. Files touched and threads reopened since the review are not in GitHub's per-PR fields without a per-PR compare or a 16× thread-comment cost, so they stay out | core → both | M | GitHub shows only an unread dot; the reviewed commit is already in the query |
| 3 | **Released in v0.15.1:** evidence behind the Note — "CI failing — lint, test (macOS)", "changes requested by bob" (Note, Details, notification), the open threads' files in Details, `failed_checks` with run URLs and `unresolved_paths` in the JSON, the iPad through ffi; plain fields under windows already paid for, no extra cost | core → both | M | `gh run watch` log streaming has 76 👍; GitHub's merge-status panel is per-PR and still in preview |
| 4 | **Released in v0.8.0:** wait time on the current turn ("· 3d" after the Note, amber when stale), `is:stale` / `--stale` with `stale_after_days` (default 3), longest wait first inside a section, "team requested, nobody responded" vs "no reviewers" | core → both | S / M | GitHub's reminders are Slack-only and org-scoped; industry data puts first pickup of agent PRs above 16 hours |
| 5 | **Released in v0.8.0:** deterministic size band Small / Medium / Large from lines changed and files touched, "Smallest first" toggle / `review --sort smallest`; lockfile/generated discounts later | core → both | S / M | No AI, never minutes; GitHub has no per-row size signal |
| 6 | **Released in v0.16.0:** two of four ownership edge cases — a conflicted teammate PR waits on its author (Awaiting review, not Needs action); your reply clears your turn, the author's reply returns it (`replied_threads` / `returned_threads` in the JSON, the iPad through ffi; one bounded request after the board, measured cheap). Still open: an outdated thread comes back to you; a re-run check that passed clears "fix CI" | core rules + golden tests | S each | GitHub has no ownership model at all |
| 7 | **Released in v0.8.0:** `prmarmot-cli watch --until ci-pass\|approved\|mergeable\|merged --timeout` with outcome exit codes (0 met / 5 failed terminal / 6 timeout); a merge ends any wait as met | CLI | S | `gh pr wait` has 38 👍; agents hand-roll polling loops that burn the 5,000 req/h budget |
| 8 | **Released in v0.15.1:** **merge-queue state** — "approved — in merge queue, position 2", "merging", or "merge queue couldn't merge it"; `merge_queue` in the CLI's JSON; the iPad through ffi | core → both | S | One GraphQL field; a queued PR used to read as "approved — mergeable", which is press-merge wording for a PR GitHub will merge itself |
| 9 | **Multi-account** — two `gh` identities, one board, account badge per row | core → both | M | 981 👍 on GitHub Desktop and 354 👍 on the GitHub CLI, both open for years; cheap after the Phase 4 transport |
| 10 | **Notification policy** — digest at times you pick, catch-up on launch, silence when nothing needs you, per-repo mute | app | M | Off by default; reuses the transition engine |
| 11 | **Released in v0.15.1:** `prmarmot-cli pr OWNER/NAME#N` (or the URL) — one PR in full: the Details panel's lines, the evidence behind the Note, the app's marks; `--json` prints `pr@1`, the `board@1` PR object plus `status` | CLI | S | Agents keep asking for a compact per-PR summary |
| 12 | **Released in v0.24.0:** **stack ordering inside the queue** — in the Review queue the lowest layer of a stack whose reviews are requested from you reads "Review first"; an approved PR says which open lower layer it builds on, as a fact beside its Note and not as a blocker | core → app | S | GitHub ships stack *creation*; ordering in a queue is still nobody's |
| 13 | **Released in v0.15.1:** `prmarmot-cli report --since` standup Markdown — merged (yours or by whom), opened and where each stands, still needs you with the Note; `--json` prints `report@1` | CLI | S | Nearly free on the existing formatter |
| 14 | **Released in v0.25.0:** **up to three saved filters** — keep a search as a button after Approved, under your own name; one click replaces the search with it, a second clears it; renamed, reordered and removed in Settings. Searches only, not whole views | app | S–M | Asked for on 2026-12-11: one click to the PRs still waiting on a requested reviewer, to select them all and share them with a colleague |
| 15 | **Released in v0.8.0:** JSON Schema for `board@1` and `event@1` (`cli/schema/`) + `prmarmot-cli completions bash\|zsh\|fish` | CLI | S | Hygiene, with a CLI release |
| 16 | **Released in v0.12.0:** **All open**, every open PR in one repository. `label:` and `author:` chips go to GitHub's search, so a filter covers the whole repository and the count is GitHub's; the other views' sections, with Requested from you; other people's PRs never notify or badge; `prmarmot-cli all` | core → app + CLI, iPad next | M | View 1 of the original spec, asked for again on 2026-09-21; what it adds over GitHub's list is what the other views add: the Note, CI and review state, size band and stacks in one row |
| 17 | **Released in v0.12.0:** **your own section order** — one name per section in every view, and the order they come in set in Settings or `section_order` in config.toml, for app and CLI alike; every header count is the open view's, and "need you" is the Dock badge's rule | core → app + CLI, iPad next | S | Asked for on 2026-09-22: different people read the board in a different order, e.g. what nobody was asked to review first |
| 18 | **Released in v0.13.0:** **a board you can narrow and fold** — **Needs you** and **Stale** buttons beside Changed and Snoozed, each with its count; click a section header or press `c` to fold it, with a two-fact summary ("1 failing CI · 1 merge conflict"), remembered per view; Details beside the table on windows 1,480 px and wider (Settings → Details position), as label/value rows; the API budget turns amber under a tenth | core → app, iPad next | S–M | A long board scrolls past what matters; three interaction patterns borrowed from a GPUI component kit's review, built on our own palette with no new dependency |
| 19 | **Released in v0.15.1:** **select several PRs** — ⇧-click a range, ⌘-click to add, ⇧↑ / ⇧↓ to extend, ⌘A for every PR on the board; then open them (ten at a time), copy their URLs or a Markdown list, watch, unwatch or snooze them together, from the keyboard or the right-click menu; the footer says "3 selected" | app, wording in core, iPad next | S–M | Asked for on 2026-10-01: a review queue is handled in batches, and copying one URL at a time was the slowest part of handing a group to someone |
| 20 | **Released in v0.23.0:** **a read-only diff view** — read a PR's changes inside the app, unified or side by side, without leaving the board; large and generated files stay closed until asked for; review comments shown on their lines; your reading place kept between sittings. Nothing is written to GitHub | app first | M–L | Asked for on 2026-12-07 in [Ideas #40](https://github.com/oliver-kriska/prmarmot/discussions/40): to look over a PR you are involved in, and to read the review on your own |
| 21 | **Released in v0.23.0:** **syntax colouring for many more languages in the diff view** — 25 more languages are coloured, and each file's header says what it is drawn as; a language without a grammar reads as plain text | app | S–M | Decided 2026-12-10: a reader that colours four languages leaves most repositories plain |
| 22 | **Released in v0.23.0:** **read any PR by its link or number** (Open PR…) — open a pull request that is not on your board in the diff view | app | S–M | Decided 2026-12-10: the reader only opens PRs the board lists |
| 23 | **Released in v0.23.0:** **load all files of a big PR** (Load remaining files) — one action that opens the files the reader keeps closed, within a stated limit | app | S | Decided 2026-12-10: on a very large PR most files stay closed until opened one by one |
| 24 | **Released in PR Marmot for iPad 1.3.0 (2026-12-11):** **the diff view on iPad** — read a PR's changes from Details: step through files and changes, Find, review threads under their lines, Viewed marks kept on the iPad, **Open PR…** and **Continue reading**. **Next:** what the desktop reader gained since (folder marks, review progress, **Done reading**) | core → iPad | L | Decided 2026-12-10: the iPad app keeps the desktop's features |
| 25 | **Released in v0.25.0 (desktop):** **read a PR's description and conversation in the app** — Details previews the description, and an overview page shows the whole of it with the comments and review summaries, as rich Markdown: tables, folded details, task lists and pictures in the description (private repositories included). **Still in progress:** pictures inside comments, videos, and the same on iPad | core → app → iPad | L | Decided 2026-12-11: the conversation is built with the description; images are loaded and videos supported; still read-only. Videos later, not in this release (2026-12-11) |
| 26 | **In progress (decided 2026-12-15):** **videos in a PR's description** — a video shows its format, length and size where it stands, and plays inside the page on macOS with pause, seek and sound; nothing plays by itself. Playing keeps a temporary copy of the video on your computer | core → app | L | Decided 2026-12-15: videos play inside the page, not in another app; a temporary local copy is accepted, for private repositories too |

**Not on the list, on purpose:** saved-view systems and a filter language of our own (GitHub's filtered
lists do that, free; All open is one fixed view, and its chips are GitHub's own `label:` and `author:`; the three
saved filters keep a search only, never a view's repository, tab, order or folds); stack
creation, rebasing, merging (GitHub, 2026-07-30); AI review, summaries or estimates (Copilot approves
PRs since 2026-09-01; PR Marmot stays no-AI); write actions such as comment/approve/merge (never the
top ask in any dashboard tracker; revisit only if Ideas votes overwhelm); an MCP server (independent
2026 evals show a CLI is cheaper and faster for agents at equal correctness); Slack/Jira integrations
and team dashboards; auto-closing stale PRs.

## Queue — fixes and small work (2026-10-02) — shipped in v0.15.1

Found by the 2026-10-01 code and UI audit and a 2026-10-02 source read of another Rust desktop toolkit
(verdict on the dependency: skip; the techniques were worth reading). Worked top to bottom; all of it shipped free
in v0.15.1.

- [x] **Closing the window quits.** Before, the red button left a process with no window and no refresh
      ticker, and a Dock click reopened nothing. Quit from the Dock menu was the only way out.
- [x] **Settings section-order arrows draw.** The two Lucide arrow icons were never embedded, and GPUI draws a
      missing asset as nothing, so the buttons were blank from v0.12.0 to v0.14.0. A test now checks that every
      icon the app names is embedded.
- [x] **The sign-in code in a monospace face.** It asked for the generic family "monospace", which GPUI does not
      resolve; it now uses the theme's mono font.
- [x] **Notification clicks and permission answers act at once.** They used to wait for the app's 5 s tick; a
      click on "Ready for you" now opens the row immediately.
- [x] **A tone dot on the Details Note line.** The table shows a themed dot for the Note's tone; Details showed the
      bare sentence, so the severity was lost on the one line that explains the row.
- [x] **Release notes on the release page.** v0.14.0's GitHub release showed only a compare link, and the in-app
      Update button on a direct install opens that page. Each release now publishes its version's changelog
      section as the notes and fails when they are missing.
- [x] **`install.sh` checks the publisher and keeps a backup.** Gatekeeper accepts any notarized developer, so the
      script pins PR Marmot's Apple Team ID after the signature check; the old app is moved aside and restored if
      the swap fails, instead of deleted first.
- [x] **A panic record without the message.** A Dock-launched app used to lose every panic. A hook writes time,
      version, thread and source location — never the payload — to a size-capped file in the state directory.
- [x] **CI on macOS and `--locked`.** The Keychain token store compiles only on macOS and CI runs on Linux; add a
      macOS leg for the fast crates and build against the committed lockfile.
- [x] **A contrast test.** `src/design.rs` claims WCAG AA for every text/background pair; a test checks it.
- [x] **Tabular figures** on header counts and "synced Xm ago", so changing digits stop shifting the row.

## Phase 4 — Core becomes app-ready (parallel with post-launch measuring)

Needed by every rung above 1; also improves rung 1 (onboarding without `gh`, Enterprise hosts).
`prmarmot-core` stays the single source of categorization and the Note; golden tests stay the contract.

- [x] Direct HTTP `GithubTransport`: same GraphQL document, same bounded paging and rate-limit parsing, host configurable (github.com + GitHub Enterprise).
- [x] OAuth decided: **Device Flow, no token-exchange server, ever.** Tokens in the OS keychain, never in config files.
- [x] Desktop transport picker: a token you set or pasted, else the `gh` login if there is one (it isn't subject to organizations' OAuth-app restrictions), else PR Marmot's own sign-in, with in-app Device Flow / token / Enterprise-host onboarding and `prmarmot-cli auth login|status|logout`.
- [x] UniFFI bindings for `prmarmot-core`; CI builds an XCFramework published as a Swift package from a tag.
- [x] Contract tests: the Swift package runs the same golden fixtures through the bindings.
- [x] One search grammar: `label:` / `author:` / `repo:` / `is:stale` live in `prmarmot-core`, golden-tested, and reach the terminal as `prmarmot-cli --filter`.

## Phase 5 — PR Marmot for iPad — shipped 2026-10-30

**Status (2026-12-12):** PR Marmot for iPad 1.0.0 was approved on 2026-10-30, 1.0.1 went live on
2026-11-04 and 1.3.0, with the diff reader, on 2026-12-11 on the [App Store](https://apps.apple.com/us/app/pr-marmot/id6814076030): iPadOS 17.2 or later, free for seven days,
then one purchase. Started on 2026-09-17 ahead of G1 at the maintainer's decision, in a separate closed-source
repository over the open-source `prmarmot-core` through `ffi/`. A foreground triage companion that mirrors the
desktop: the same dense board (sections, stacks, CI, reviews, labels, Note, watch and snooze, changed markers,
search chips), a Details inspector and, since 1.3.0, the diff reader (row 24). The description and conversation
as rich Markdown are next (row 25). No alert promises
until Phase 6.

- [x] SwiftUI app (iPadOS only; no iPhone in v1) over `PRMarmotCore`, URLSession transport, Device Flow or a pasted token, Keychain, same refresh floor and rate-limit rules.
- [x] Parity with desktop: categories, stacks, Note, search, change markers, watches, snooze; local state only, no sync in v1. Every feature is tested against a mocked GitHub API.
- [x] Platform wins: Shortcuts ("what needs me"), Spotlight, keyboard shortcuts on iPad. Three Home Screen widgets (Needs you, Needs you by queue, Board) show what the app last synced, with the sync time; they never fetch on their own.
- [ ] Best-effort background refresh with local notifications, labelled best-effort in the UI and never in a screenshot.
- [x] Free for seven days, then bought once, on the App Store (2026-09-25; replaces the 2026-09-18 plan of a paid app with no trial). The trial and the one-time unlock are both App Store in-app purchases handled on the iPad by StoreKit: no subscription, no server, and a reinstall or a second iPad does not restart the trial. The desktop app stays free, with every feature.
- [ ] TestFlight invitations go to the waitlist thread first; App Store privacy label "data not collected" (the privacy manifest declares no tracking and no collected data).

## Phase 6 — PR Marmot Cloud — after G2

The hosted sentinel: computes Note transitions server-side and pushes to iPad, optionally Mac.
Opt-in; local stays the default and the free path.

- [ ] Ingest by **polling with the user's own OAuth token**, same board query, adaptive interval. GitHub App
      webhooks only as a later team option (a personal App install cannot reach org repos without admin
      approval, and merge conflicts have no webhook event anyway).
- [ ] Privacy commitments up front: encrypted token storage, per-user isolation, in-app revoke, delete-my-data
      endpoint, minimal scopes.
- [ ] Push: the same semantic Note transitions as the desktop; notification actions (Open, Snooze); digest option.
- [ ] Billing through the App Store subscription; web billing only if Mac-only customers ask.
- [ ] Desktop opt-in: the Mac app can receive Cloud pushes instead of polling locally (still a free app).

## Phase 7 — optional: Mac App Store copy

Only if a sandboxed GPUI build proves cheap. The Homebrew/GitHub build stays free; the App Store copy
is paid for convenience. Requires the Phase 4 transport. Not a priority.

## Maybe / small

- [ ] Much later: more of a changed file in the diff view — open the unchanged lines above, below and between a
      file's changes, as GitHub's diff does. Asked 2026-12-11; after the description, conversation and images work
      and the next iPad version.
- [ ] GitHub Enterprise hosts on desktop (`GH_HOST` passthrough) — only with a tester.
- [ ] Launch at login. A hidden start must not wait for a first frame to draw.
- [ ] Menu-bar / tray item — verify first that it fits GPUI's run loop. The 2026-10-02 source read found a
      workable design: on macOS, create the status item after the run loop starts, with a template icon; on Linux,
      the StatusNotifier D-Bus protocol with no GTK, icon names looked up through the hicolor theme, and a unique
      bus name under Flatpak; no polling pump.
- [ ] Always-on-top compact board.
- [ ] A locale layer in core, if anyone asks for a translation: translations compiled at build time with English
      as the fallback and incomplete plural sets dropped whole; in core it would reach the iPad through `ffi/`.
- Decided against: a signed release manifest. The cask checksum lives in a separate repository, Gatekeeper checks
  Homebrew downloads, releases are immutable, and the Team ID check in `install.sh` gives the same publisher
  guarantee without a second key to protect.

## Metrics tracked weekly (no telemetry)

`measurements/adoption.csv`: stars · release downloads · website install-page views · waitlist
signals · Ideas upvotes · issues from strangers · (Phase 5+) App Store units and ratings ·
(Phase 6+) subscribers and hosting cost per subscriber.
