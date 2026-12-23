# PR Marmot features

This is the complete list of what the PR Marmot desktop app and `prmarmot-cli` do. The README summarises it.
Each id (`F-board-3`) is stable and never reused, so other documents (the site, the iPad app's parity list) can point at one.

Each entry gives the version it first shipped in. `unreleased` marks work that is on `main` but not yet released,
with the version once it is chosen. An entry that names no platform works on both macOS and Linux. Limits are the
values in the code. New features get the next free number in their area.

## Board and queues

- **F-board-1** Two queues, switched from the title bar, with `1` / `2`, or with `v`: **Involving me** (**My PRs**
  when one repository is selected) and **Review queue**. _since v0.1.0_ A third, **All open** (`3`), lists every open
  PR in the selected repository (F-board-14); `v` skips it while All repositories is selected. _since v0.12.0_
- **F-board-2** **Involving me** is the zero-config default: open PRs involving your GitHub login across all
  repositories. Your own PRs get actionable Notes, and other people's get status Notes ("alice's PR · approved").
  It never widens to PRs that don't involve you. _since v0.6.0_ Across all repositories the most recently updated PRs
  come first, so the first page holds the ones with fresh activity rather than the newest opened. _since v0.14.0_
- **F-board-3** **My PRs** in one repository lists the PRs you opened there. _since v0.1.0_
- **F-board-4** **Review queue** splits PRs that request your review (**Requested from you**) from other people's
  PRs with no pending user or team reviewer request (**Available to review**), an optional pool rather than an
  assignment. Your own PRs never appear, and it goes by review requests, not issue assignees. _since v0.1.0;
  Available to review since v0.3.0_ An empty Review queue says what it looked for. In one repository it offers
  **Show all repositories**, and while GitHub has more to load it offers **Load more**, because the next page can
  hold PRs the first did not. _since v0.15.1_
- **F-board-5** Sections come in one order, the same in every view, and empty ones are left out. By default:
  - My PRs: Approved, Needs action, Awaiting review, Drafts.
  - Involving me: Approved, Needs action, Available to review, Awaiting review, Drafts. _since v0.12.0_
  - Review queue: Requested from you, Available to review, Reviewed, Drafts.
  - All open: Approved, Requested from you, Needs action, Available to review, Awaiting review, Drafts.
    _since v0.12.0_

  A section has one name in every view. Where other people's PRs sit beside yours, one that nobody was asked to
  review and nobody has reviewed is under Available to review, as in the Review queue, rather than under Awaiting
  review, where it would wait on nobody. _since v0.12.0_

  Snoozed PRs follow in their own group. Any section folds (F-board-15). Within Needs action, approved PRs come first. _since v0.2.0; Approved since
  v0.5.1_ Hover a section's title for one sentence on what puts a PR there; the CLI's JSON carries the same sentence
  as each section's `explanation`. _since v0.12.0_ You can put the sections in your own order (F-settings-8).
  _since v0.12.0_
- **F-board-6** GitHub's native stacks are grouped inside each section and ordered by layer from the base up.
  - Each row carries a layer marker (`├─ 2/3`, `└─ 3/3`).
  - The stack header reads "3 layers", or "2 of 3 layers shown" when part of the stack is elsewhere.

  Native grouping uses GitHub's stack data, never labels. _since v0.3.0_
  Without native metadata, exact base/head branch matches among loaded PRs in the same repository
  form a **Branch tree**. Its rows carry the same layer markers as a native stack (`├─ 2/3`), in
  parent-first order, so a chain reads the same whichever way GitHub knows it; two PRs on the same
  branch take consecutive layers, and Details and the hover name the parent. Native stacks take
  precedence. Fork branch names, ambiguous parents and cycles are not
  inferred. Counts cover loaded PRs only, and Load more or refresh rebuilds the relationships.
  Sections and filters still apply. _since v0.17.0_
  A dependency can cross a native-stack boundary: Details says **Based on #N**, and `base_pr` in the CLI's
  JSON carries that loaded parent, without changing GitHub's stack size, order or membership. _since v0.20.0_
- **F-board-18** Which requested review in a stack to read first. In the Review queue, when two or more layers of one
  stack or branch tree ask for your review, the lowest of them reads **Review first** after its layer marker, in
  muted text; Details says "Review this before #43." (or "Other requested reviews build on this one."), and the
  hover and a screen reader say the same. Where the words would crowd the title, they are left out and the title
  keeps the space. Only layers requested from you count: a snoozed layer, one Available to
  review, one you reviewed and a draft take no part, siblings get no cue, and a layer a filter hides still holds the
  cue back from the one above it. In My PRs and All open, an approved upper layer's Note ends with "Lower layer #41
  is open" (a native stack) or "Targets #41's branch" (a branch tree), muted, its tone unchanged; when the Note's
  own words leave no room for it whole, it is left out rather than cut. Details names that
  layer ("Lower layer: #41 · Open", or "Based on #41 · Open. Merge target: feature/base") with **Show #41**, which
  selects it on the board as filtered and sorted and unfolds its section if it is folded; when a filter hides it,
  Details says "Outside this filter". "Layer 1 isn't loaded" appears only when the layer below is known to be
  missing. Sort, sections, counts and the Dock badge do not change. `prmarmot-cli` shows the same words, and its
  JSON carries `review_first`, `builds_on` and `stack.unloaded_below`. _since v0.24.0_
- **F-board-7** Columns fit the table's width.
  - Below 1,120 px wide the Labels column is hidden; from 1,360 px it gets wider.
  - The width is the table's, so with Details beside it (F-board-16) the columns fit what is left. _since v0.13.0_
  - With All repositories, Title and Note may narrow to 168 and 224 px to leave room for the Repo column, so the
    columns never run past the table's edge. _since v0.13.0_
  - A width you drag is kept for that queue and width class until you quit.
  - Columns can't be sorted or reordered.

  _since v0.2.0_
- **F-board-21** The board switches to compact columns below 1,120 points of table width, with no new setting.
  CI symbols, short repository names and review summaries leave more room for the title and Note. Repositories
  with the same name stay distinct even when a filter hides one. **Diff** or
  **Resume** appears only when it fits beside the whole title, so hovering or selecting a row never shortens it.
  Below 850 points, each PR takes two lines: the Note sits below the title and CI below the PR number. One press
  of `↓` still moves to the next PR. Tooltips and VoiceOver keep the full text. _since v0.29.0_
- **F-board-8** Ways to open and select a PR:
  - `↑` / `↓` selects a row.
  - `Enter`, `o`, or a double-click opens the PR in the browser.
  - A single click on the blue PR number opens the PR, and on a linked-issue id opens the issue.

  _since v0.1.0; single-click links since v0.2.0_ Only a web address is ever opened: a PR or check link GitHub
  sent with another scheme is left out at the source, in every front end and the CLI's JSON alike. _since v0.16.2_
- **F-board-17** Several PRs at once: `Shift`-click selects every PR between the last selected row and the clicked one,
  `⌘`-click (`Ctrl` on Linux) adds or removes one, `Shift+↑` / `Shift+↓` extends by one, and `⌘A` / `Ctrl+A` selects every PR
  on screen (folded sections stay out). The footer counts them, and the row keys, the right-click menu and the
  footer's count (**3 selected ▾**, the same menu; _since v0.24.0_) act on all of them: `Enter` / `o` opens them on GitHub (the first 10 of a larger selection), `y` copies their URLs, `Shift+Y` copies
  them as a list, and the menu offers the four copy formats under the heading "Pull requests (N)", **Watch**,
  **Unwatch**, **Snooze…** (one choice for all; "Waiting on" is not offered), and **Cancel snooze**. `Esc` returns to
  one row. The selection survives a refresh; a PR that leaves the board leaves it. Details shows the row the caret
  is on. _since v0.15.1_
- **F-board-9** Right-click a row for **Open on GitHub**, **Show details**, copy actions (URL, number,
  `owner/name#N` reference, title, all details), **Watch** / **Unwatch**, **Snooze…**, and **Cancel snooze**. The
  binoculars icon in the PR cell toggles watch. _since v0.3.0; watch and snooze since v0.6.0_ The icon is drawn
  for a watched PR, and for any other PR only while the pointer is on its row, it is the selected row, or it is
  part of a multi-selection; a board with nothing watched shows no icons. Each row and each icon has a name for
  the screen reader ("Pull request #415", "Watch #415"). _since v0.20.0_ A screen reader reads a row as its
  cells in order, each cell's words whole ("#415, demo-labs/atlas, DEMO-415 Introduce workspace search, CI pass,
  alex approved, feature, resolve 1 comment"); a header row keeps its section name. Details' facts are read as
  text ("Author: demo-user"), its label and run chips as buttons and links, and every toolbar and Settings control
  has a name (the pinned repositories, Search, Details, Needs you, the section-order arrows, the On/Off switches by
  their setting). On macOS these are the names VoiceOver reads; screen readers on Linux are untested.
  The menu also offers **Read overview** and **Read changes** (**Continue reading** on a row with a saved place)
  after **Show details**, for the right-clicked PR even when another row is selected; the selection and Details
  stay as they were for Back. With several rows selected the menu is the selection's, without these. _since v0.25.0_
  _since v0.21.1_
- **F-board-10** **Details** (`Space` or the Details button) shows the selected PR's loaded data:
  - labels, Note, author, CI, and size;
  - the latest commit's checks counted by state, for example "1 failed · 12 passed · 3 skipped". _since v0.15.1_
  - reviewers and reviews (your own review in the Review queue);
  - when the wait for a reviewer started;
  - stack layer and base branch;
  - whether it is changed, watched, or snoozed.

  It makes no extra request, and `Esc` closes it. _since v0.3.0_ It sits below the table or beside it
  (F-board-16). _since v0.13.0_ Each PR's Details open at the top, with no scroll position or text selection carried
  over from the last PR. The Note line carries the same tone dot as the table's Note cell. _since v0.15.1_ When
  the facts go on below the pane, a fade over the last line says so. _since v0.20.0_
  Historical timestamps in Details, copied details and CLI output use the local offset at that instant,
  rather than today's, so a daylight-saving change does not shift the displayed time. _since v0.20.0_
- **F-board-11** Switching queues keeps each queue's rows, selection, and scroll position, and refreshes it in the
  background. _since v0.2.0_ A queue synced in the last 30 seconds, or still refreshing, is shown without a new
  request. _since v0.15.1_ Switching repositories keeps rows the same way: a pin, a picker choice, or **All
  repositories** shows the rows it had at once and refreshes them in the background, for the last thirteen scopes
  opened (the twelve pins and All repositories), the least recently shown going first. _since v0.18.0_ A
  repository switch keeps the selection the same way, so a pin brings back the PR you were on, and a refresh
  still running when you switch, to another view or another repository, lands in that queue's cache when it
  answers instead of being thrown away. _since v0.19.0_
  Switch back during a first load and you can open the PRs already fetched, including pages that arrived
  while you were away. The app waits for the completed board before saving it or sending notifications.
  When rows arrive, the board keeps your selected PR in place where scrolling allows. If it disappears,
  selection moves to another selected PR, then the next surviving PR or the previous one. Releasing a click
  over a replacement never opens that PR.
  _since v0.29.0_
- **F-board-12** The header counts:
  - PRs this view has loaded.
  - How many of them need you, counted over the view on screen; snoozed PRs never count. _since v0.8.1_ It is the
    Dock badge's rule in every view: your own PRs under Needs action plus Requested from you. Other people's PRs
    under Needs action (Involving me, All open) and Available to review (optional: nobody asked you) never count.
    _since v0.12.0_
  - How many PRs in this view you watch or snoozed. The explanation says how many of every PR you follow, in any
    view, each refresh checked (up to 50 at a time). _since v0.12.0_

  Hover it for the explanation. While search or **Changed** filters rows, the toolbar shows "N of M loaded".
  _since v0.8.1_ The "N need you" words are the **Needs you** filter itself (F-search-8): a capsule, amber, or red
  while one of those PRs has a blocking problem, that narrows the board to those PRs when clicked and shows a mark
  while it is on; with nothing needing you it is plain text, still clickable while the filter is on so it can be
  cleared. The toolbar no longer repeats the number as a third button. _since v0.20.0_ In All open the header says how many of GitHub's total are loaded ("60 of 759 open"), and "40
  match" while a label or author filter narrows the search. _since v0.12.0_ In a narrow window the header gives up
  the loaded count first, then "partial results" (a short "Partial" stays beside the capsule, so an incomplete
  board still says so, All open's "60 of 759" included), then the watched count, each whole with its separator;
  then it narrows the repository picker to 140 points (the whole name on hover and in its accessible name); then
  the three view tabs take their names' widths instead of equal ones; then **Continue #N** gives way: on macOS the
  Recent reads chevron goes first (View → **Recent reads** has them), then it reads **Continue**, then it leaves
  the header for View → **Continue Last Read**; without a menu bar it keeps its chevron and only shortens. If the
  row still has no room, the sync time and API budget move together to a quiet line below the header. The "need
  you" capsule (with "Partial" beside it on a partial board), the sync time and the API budget stay whole, and the
  explanation on hover keeps every number. _since v0.24.0_
- **F-board-13** Draft rows are dimmed. Statuses use coloured dots with text or compact symbols (F-board-21).
  The only emoji is 🐛 on a `bug` label. _since v0.1.0_
- **F-board-14** **All open** lists every open PR in one repository, whoever opened it.
  - It needs one repository: with All repositories selected its tab is disabled and says why.
  - When there is no saved board, the desktop asks for 15 PRs first, then continues with the usual page size.
    Refreshing a board already on screen starts at its usual size. _since v0.29.0_
  - Its sections are Involving me's, anyone's PRs in each (F-board-5), plus **Requested from you**, which holds the
    same PRs as the Review queue's section of that name, team requests included.
  - Your own PRs keep their My PRs Note, a PR asking for your review gets its Review queue Note, and anyone else's
    gets a status Note ("approved", "merge conflict · CI failing"). The Author column says whose it is, and copied
    text reads "by alice · approved".
  - The Note ends with the size band (F-note-7). The Review column is hidden below 1,120 px. From 1,360 px it widens
    to at most 320 px, taking room the Note doesn't need and never the Title's.
  - A label more than half of at least ten rows carry, such as `cla-signed`, is drawn after the row's other labels,
    so the chip that fits tells rows apart. **+n** still lists every hidden label as a filter.
  - It loads 60 PRs per page and goes on to the next pages by itself, up to 300 PRs, like the other views
    (F-refresh-4).
  - Other people's PRs stay quiet: changed markers and notifications cover only PRs you watch, your own, those
    asking for your review, and ones another view already follows, and the Dock badge never counts this view.

  _since v0.12.0_
- **F-board-15** Click a section's header, or press `c`, to fold it. A folded section keeps its header and count
  and says what it holds in at most two facts, such as "1 failing CI · 1 merge conflict", "longest wait 4d", or "1
  needs you".
  - `c` folds the selected PR's section. A folded header can be selected with `↑` / `↓`, and `c` there unfolds it.
  - Folding never changes a count, a filter, or what notifies.
  - What is folded is remembered for each view (My PRs, Involving me, Review queue, All open) as
    `[collapsed_sections]` in config.toml. By default only **Snoozed** is folded, and it too is remembered.

  _since v0.13.0_
- **F-board-16** Settings → **Details position** puts Details below the table or beside it on the right.
  - **Automatic** (the default) puts it on the right when the table keeps at least 1,120 px beside it, so from a
    1,480 px window; narrower windows keep it below.
  - **Bottom** or **Right** always put it there.
  - Both list each fact as a label and a value (Author, CI, Unresolved comments, Requested reviewers, Reviews,
    Waiting, Size, Issue, Stack), under the PR's title and label chips. Beside the table it is 360 px wide and one
    column; below it keeps 210 px and puts who is involved and how the PR stands in two columns, scrolling inside.
    Below, the title gives way before the buttons (the whole title on hover), and when it must, the label chips
    leave its line for a **Labels** row of the pane, still filtering on click. _since v0.24.0_
  - Saved as `details_position` = `"auto"`, `"bottom"` or `"right"` in config.toml.

  _since v0.13.0_
- **F-board-19** Where the window is narrow, the footer drops whole key hints, never a bare key or half a label,
  and every key still works and is listed under **Shortcuts**: with one row or none selected it drops watch,
  snooze, refresh, details and select, in that order; with several, the "Shift+↑↓ extend" beside the count, then
  copy list, watch, snooze and copy URLs. **Settings**, **Shortcuts**, `Enter`, `Esc`, the reader's button and the
  selection's count stay. _since v0.24.0_
- **F-board-20** An open Search takes the room the filter row's buttons leave, up to its full width; a chip that
  doesn't fit scrolls inside it, so adding one while typing doesn't change the row. Where the buttons don't fit
  beside Search at its least width, the row turns compact, with the search's words, caret and chips as they were:
  **Search**, **Changed**, **Filters**, **Sort**, Load more and **Details** stay. **Filters** holds **Stale**,
  **Agents** and **Approved** as checked choices and says how many are on ("Filters 2"); the search's chips remain
  the place to remove them. **Sort** offers **Default order**, **Recent first** and, in the Review queue,
  **Smallest first**; choosing the order already in force changes nothing, and a chosen order names the button
  where it fits. The pin shortcuts and **Pin** leave the row (the repository picker's **Pinned** group has them),
  and so does **Snoozed**, whose section folds on its own chevron. Once compact, the row needs some room to spare
  before it turns wide again, so a count changing by a digit never switches it. _since v0.24.0_

## Categorization and notes

- **F-note-1** Every PR is sorted into a category from its CI, reviews, review requests, unresolved comments,
  conflicts, and draft state: needs action, awaiting review, or draft for your PRs; requested, available, reviewed,
  or draft in the Review queue. The rules are pinned field for field against the original shell prototype by
  golden tests. _since v0.1.0_
- **F-note-2** Every row has a plain-language **Note** that leads with the exception: a merge conflict, then a
  branch GitHub can't rebase in a repository that allows only rebase merges, then failing CI, then requested
  changes, then unresolved comments, then "no reviewers". Only a conflict, a branch that can't be rebased there,
  failing CI, or requested changes turns it red; routine steps stay muted. Hover the Note for the full text. _since
  v0.2.0_
- **F-note-3** In the Review queue, a Note starts with "new commits since your review" when the PR has moved past
  the commit you reviewed. _since v0.6.0_
- **F-note-4** When one of your non-draft PRs has no reviewer requested and no qualifying review, its Note
  suggests reviewers ("assign alice + bob"). The list comes from `[repo_reviewers]` for that repository, then for
  its owner, then from `default_reviewers`; an empty list suggests nobody. PR Marmot never assigns them. _since
  v0.1.0; per repository and owner since v0.7.0_
- **F-note-5** **Pickup age:** the Note ends with how long the PR has waited for a reviewer (`· 16h`, `· 3d`).
  It turns amber at `stale_after_days`, which defaults to 3.
  - A PR requested from you counts from your latest request, or your team's.
  - Your own PR counts from its oldest pending request.
  - An available PR, or yours with nobody requested, counts from when it opened.
  - A wait never starts before the last "ready for review".
  - Drafts and reviewed PRs show no age; in the Review queue, only your own review counts.
  - The age reads each PR's latest 10 review-request and ready-for-review events; a request older than those
    counts from when the PR opened.

  _since v0.8.0_
- **F-note-6** When only a team was asked and nobody has reviewed, the Note says "team requested, nobody
  responded". _since v0.8.0_
- **F-note-7** In the Review queue, the Note ends with a **size band**. **Small** is at most 100 changed lines
  and at most 10 files, **Large** is more than 400 lines or more than 30 files, and **Medium** is everything
  between. Changed lines are additions plus deletions as GitHub counts them. A PR GitHub gave no counts for shows no
  band. The band is never turned into a time estimate. _since v0.8.0_
- **F-note-8** Requested from you, Available to review, and Awaiting review list the longest wait first. In the
  Review queue, **Smallest first** sorts Requested from you and Available to review by size band, then changed lines,
  then wait, with unsized PRs last. _since v0.8.0_ **Recent first**, in the tools bar of every view, lists the most
  recently updated PR on GitHub first inside each section, Snoozed too, ahead of approved-first, the wait and the
  size. Section order stays. A stack or branch tree stays whole, in layer order, where its most recently updated
  member falls, and a PR without an update time goes last. In the Review queue, Recent first and Smallest first turn
  each other off, and the one that is on is remembered for each view as `[sort]` in config.toml (`updated`, or
  `smallest` for `review`). _since v0.21.3_
- **F-note-9** The Review column shows each reviewer's standing review. A later comment doesn't cancel an approval
  or a change request, but a later change request or a dismissal does. _since v0.8.0_
- **F-note-10** Reviews from the `github-actions` and `chatgpt-codex-connector` bots never count. _since v0.1.0_
- **F-note-11** A merge conflict stays marked while GitHub briefly reports mergeability as unknown after a push to
  the base branch, so the marker doesn't flicker between refreshes. _since v0.7.0_
- **F-note-12** Optional issue links: `[issue_link]` gives a regular expression matched in PR titles and a URL
  template with `{id}`. No tracker or prefix is built in. When links are set up, a leading `[ID]` is dropped from the
  title, as is a leading `WIP`. _since v0.1.0_
- **F-note-13** Labels show as chips, up to 20 per PR, with a `bug` label always first. **+n** opens a menu of the
  labels that didn't fit. _since v0.1.0_
- **F-note-14** An approved PR's Note says "mergeable" only when GitHub's merge state is clean. Otherwise it names
  the reason:
  - "waiting for CI" while checks run.
  - "checks not passing" when GitHub says a check hasn't passed.
  - "blocked by branch rules" when a rule such as a required review or check isn't met.
  - "branch out of date" when the branch must be updated first.
  - A plain "approved" while GitHub is still working out the merge state.

  When the repository allows rebase merges and GitHub can't rebase an approved PR's branch, the Note adds "can't
  rebase" and the PR stays in Approved. If rebase is the only merge method the repository allows, your PR whose
  branch can't be rebased is in Needs action with "can't rebase — rebase locally", and someone else's gets "can't
  rebase" in its Note. `watch --until mergeable` also waits for a clean merge state. _since v0.14.0_
- **F-note-19** "New commits since your review" counts them: "3 new commits since your review", "1 new commit",
  or "20+" when the commit you reviewed is older than the newest 20 read (a rebase that rewrote them counts them
  all). The count ends Details' "Your review" line and the "Review again" notification, and the CLI's JSON carries
  `commits_since_review` (count and whether it is a lower bound). One more point per 30 rows, measured.
  _since v0.15.1_
- **F-note-20** Whose turn an open comment is on. Your reply clears your turn: an unresolved thread on your own PR
  whose newest comment is yours no longer counts against you, so a PR where you answered every comment moves from
  Needs action to Awaiting review with "replied to 3 comments — waiting for the reviewer", and one where you
  answered some keeps the rest ("2 unresolved comments"). The author's reply returns it: a PR you reviewed whose
  author answered one of your threads comes back to Requested from you with "the author replied to 2 of your
  comments — your turn". GitHub's own count stays as it was; `replied_threads` and `returned_threads` sit beside
  `unresolved_threads` in the CLI's JSON and the iPad's ffi record. The answer comes from one more request after
  the board, for at most 30 of its PRs with open threads (two points each, 0.7–1.0 s for 9, measured); a refused
  answer leaves the board as GitHub counted it. _since v0.16.0_ A PR the answer moved keeps its place within its
  new group, so the CLI's report and anything reading rows in order see it where its group is; and in the Review
  queue the returned turn keeps what else the row says: "1 new commit since your review · the author replied to 2
  of your comments — your turn", a conflict carried forward included. _since v0.16.1_ Red CI or a conflict on a
  returned PR follows the turn as a fact — "the author replied to your comment — your turn · CI red: lint" — and
  the row is still red for it; and a PR the answer moved takes the place its group's own order gives it (newest
  first in My PRs, oldest first in the Review queue), not the group's edge. _since v0.16.2_ A returned PR has
  waited for you since the author's newest reply: its Note ends with the wait like any other request ("your turn
  · 4d"), it goes stale by the same rule, Details' Waiting line and the CLI's `waiting_since` carry the moment,
  and the iPad gets it as `returned_at` through ffi — the follow-up reads that one timestamp with the author, at
  no extra cost, measured. _since v0.17.0_
- **F-note-21** A merge conflict on someone else's PR waits on its author. In Involving me and All open it reads
  "merge conflict — waits on its author" under Awaiting review, not Needs action, because only its author can fix
  it; the same for a branch GitHub can't rebase. Failing CI, requested changes or open comments on it stay facts a
  reviewer may be wanted on, so with those it is still Needs action and the conflict leads: "merge conflict · CI
  failing". Your own conflict is yours as before. _since v0.16.0_ Open comments on someone else's PR are the
  author's too, once the turns follow-up (F-note-20) says none of them is the author's answer to you: a bot's
  review threads or another reviewer's read "3 unresolved comments — waits on its author" under Awaiting review,
  and the author's reply to your own comment is your turn — "alice's PR · the author replied to 2 of your comments
  — your turn" under Needs action. Until the follow-up answers, or when it is refused, the comments are the fact
  they were. The follow-up asks about your own PRs and the ones you reviewed before anyone else's, within the same
  30. _since v0.17.0_
- **F-note-18** The Note says what is behind it. "CI failing" names the failing checks ("CI failing — lint, test
  (macOS)"; the Review queue's "CI red: lint — maybe wait for green"), "changes requested" names who asked
  ("changes requested by bob"), and the notification does too. Details' Checks line ends with the failed checks'
  names and its Unresolved comments line with the files the open threads are on ("3 in src/app.rs, README.md").
  The CLI's JSON carries `failed_checks` (name and run URL, at most 10, from the newest 30 contexts) and
  `unresolved_paths` (at most 20) on every PR, and the iPad gets the same through ffi. All from plain fields
  under windows the query already pays for: no extra cost, measured. _since v0.15.1_ A failed check with a run
  page opens it: Details' Checks line carries each such check as a link named as the line names it (core's
  `DetailField.links` and `DetailItem.links`, the ffi's `DetailLine.links` and `DetailField.links` for the iPad),
  and the desktop shows them as "lint ↗" chips under the Checks value that open the run in the browser.
  _since v0.17.0_
- **F-note-17** An agent's PR that no person has reviewed says "no human has looked yet": after the Review queue's
  "needs your review" or "available for review", on its own in All open, and after the author's name in Involving
  me ("copilot's PR · no human has looked yet"), so the first human pickup is one glance. A review from a `Bot`
  account (a CI integration, another agent's reviewer) does not count as a person's look, and a plain comment is not
  a review; each review carries `bot` (the CLI's JSON and the iPad's ffi record too) so the Reviews column can tell.
  A person's review, a conflict, failing CI, a change request or an unresolved comment is the fact as before.
  Review authors' account type comes with the reviews the query already reads: no extra cost, measured. _since v0.15.1_
  The same rule reaches your own PRs: a bot's comments are not a reviewer's response, so a PR whose only review is
  Copilot's still reads "awaiting review" — "team requested, nobody responded" when only a team was asked — until a
  person comments; a bot's approval or change request is a verdict and counts like anyone's. _since v0.16.0_
- **F-note-16** A PR in its repository's merge queue says so instead of "mergeable": "approved — in merge queue,
  position 2" while it waits or the queue runs its checks, "approved — merging" once the queue has it, and
  "approved — merge queue couldn't merge it" when the queue gave up. GitHub merges a queued PR in its turn, so
  nothing asks you to press merge. The CLI's JSON carries `merge_queue` with the state and position, null for a
  PR not in a queue. _since v0.15.1_
- **F-note-15** A cancelled check doesn't make CI fail. GitHub's combined check status reads failing when any check
  was cancelled, even one no rule requires, so PR Marmot counts the latest commit's checks by state: a failed,
  timed-out, action-required or start-up-failure check, a failing commit status, or a state PR Marmot doesn't
  recognise makes CI fail. When every other check passed or was skipped, CI shows as passing (running while a check
  still runs). This applies to the CI column, the Note, the section a PR lands in, notifications and
  `watch --until`. _since v0.14.0_

## Search and filters

- **F-search-1** Search the loaded PRs with **Search**, `/`, `⌘F` / `Ctrl+F`, or **Edit → Find**.
  - Words match the PR number (`#123` too), repository, title, author, labels, linked issue, and Note.
  - Every word must match, quotes keep a phrase whole, and matching ignores case.
  - A count shows how many loaded PRs match. Search never makes a request.

  _since v0.3.0; `⌘F` and Edit → Find since v0.8.0_
- **F-search-2** `label:NAME`, `author:LOGIN`, and `repo:OWNER/NAME` keep PRs whose label, author, or repository is
  exactly that, ignoring case. Quote a value with spaces (`label:"help wanted"`). A term becomes a chip after a
  space or `Enter`; the box holds up to 8 chips, and all of them must match. _since v0.8.0_ Several `author:` or
  `repo:` chips keep PRs matching any one of them, as GitHub's search does; words, labels, and `is:stale` must all
  match. _since v0.12.0_
- **F-search-3** `is:stale` keeps PRs that have waited `stale_after_days` or longer for a reviewer. _since v0.8.0_
  `is:agent` keeps PRs a coding agent or bot opened, and `is:human` the ones a person opened; `stale`, `agent`, and
  `human` are the `is:` values. _since v0.15.1_
- **F-search-4** Clicking a label, author, or repository in the table or in Details adds it as a chip. _since
  v0.8.0_
- **F-search-5** A chip's × removes it, `Backspace` in an empty box removes the last chip, the × at the right
  clears the search, and an empty search closes when you leave it. _since v0.8.0_
- **F-search-6** The desktop search box and `prmarmot-cli --filter` share one grammar, pinned by a golden test, so
  a saved query means the same in both. _since v0.9.0_
- **F-search-7** In All open, `label:` and `author:` chips are sent to GitHub's search, so they filter every open PR
  in the repository, not only the loaded ones.
  - A test pins that GitHub's reading and the local one keep the same PRs.
  - `author:dependabot` also finds the bot's PRs (`author:app/dependabot`).
  - A changed filter costs one request, sent after typing pauses; refresh timing is unchanged.
  - Words, `is:`, `state:`, `ci:`, and anything past 8 labels or 8 authors check only the loaded PRs. While more are left to
    load, a line under the header names those terms and offers Load more.

  _since v0.12.0_
- **F-search-8** Two buttons beside **Changed** and **Snoozed** narrow the board with one click. Each shows how
  many loaded PRs it would keep, and its tooltip says what it does.
  - **Needs you** keeps the PRs the header counts as needing you (F-board-12); its number is the header's.
    It is the header's "N need you" capsule itself, not a toolbar button. _since v0.20.0_
  - **Stale** adds or removes the `is:stale` chip (F-search-3), as if typed.

  _since v0.13.0_
  - **Agents** adds or removes the `is:agent` chip (F-search-3), as if typed, and counts the loaded PRs a coding
    agent or bot opened. _since v0.15.1_
  - **Approved** adds or removes the `state:approved` chip (F-search-10), as if typed, and counts the loaded PRs
    whose review state is approved, your own approvals included. _since v0.22.0_
- **F-search-9** A PR counts as agent-authored when GitHub says its author is a `Bot` account (Copilot, Claude,
  Dependabot and the like), or when its author matches `agent_authors` in config.toml: whole logins or `*`
  patterns (`copilot*`, `*[bot]`), ignoring case, for a person's account that an agent opens PRs from. The CLI's
  JSON carries `agent` on every PR, and PR Marmot for iPad gets the same rule and settings field. _since v0.15.1_
- **F-search-10** `state:approved`, `state:changes`, `state:commented`, `state:waiting`, and `state:none` keep
  PRs in that review state, in My PRs, the Review queue, and All open alike. A change request outweighs approvals,
  and an approval outweighs comments; your own standing approval or change request counts, so `state:approved`
  also finds the PRs you approved, while a comment-only review of yours changes nothing. Each PR has one review
  state, so several `state:` chips keep PRs matching any one of them. `state:changes_requested` is the same as
  `state:changes` and `state:requested` the same as `state:waiting`. The state is checked on the loaded PRs
  only, also in All open: GitHub's `review:approved` follows the repository's merge rules and leaves out PRs whose
  approval PR Marmot shows.
  - Details shows "Your review: approved" (or "changes requested") in All open too, on PRs you approved or asked
    changes on, so a match the Review column does not show is explained. The Review column is unchanged.

  _since v0.22.0_
- **F-search-11** `ci:pass`, `ci:fail`, `ci:running`, `ci:none`, and `ci:hidden` keep PRs whose CI column says
  that; each PR has one, so several `ci:` chips keep PRs matching any one of them. `is:draft` keeps drafts and
  `is:conflict` the PRs GitHub reports a merge conflict on (not ones whose mergeability GitHub has not worked out
  yet); like every `is:` term they must all match. Checked on the loaded PRs, in every view. _since v0.22.0_
- **F-search-12** **Save filter…** beside the open search keeps the current search as a button after **Approved**,
  up to three, under a name you choose (`state:requested` is offered as "Requested"). The name and the exact
  search are kept in config.toml as `[[saved_filters]]`, in every view and repository.
  - A click replaces the whole search, chips and text, with the saved one; it never adds to it. The button reads
    pressed while the search is exactly that, and a second click clears the search. Edit the search and the button
    comes up; the next click applies the saved search again.
  - The same search can't be saved twice, and no two filters share a name. A fourth says "3 of 3 filters saved"
    and offers **Manage saved filters…**.
  - **Settings → Saved filters** renames, reorders and removes them; a removal waits for Save, and Cancel brings
    it back. Removing a filter never clears the search it applied.
  - Where the row is tight, **Save filter…** shows its bookmark alone first, then long names are shortened, the
    longest first, never below ten characters. Where they still don't fit, or two would read the same, they move
    into **Filters** with the quick filters, named in full. The row keeps room for the check mark a filter shows
    when pressed, so clicking one never rearranges the row. The full name, the search and what a click does are
    in the tooltip and the name VoiceOver reads.
  - A filter with a term this board can't check is shown unavailable, says why, and applies nothing.
  - To share a group: click the filter, select every PR with `⌘A`, and copy; folded sections and PRs the filter
    leaves out are not copied. _since v0.25.0_

## Change tracking

- **F-track-1** A blue marker flags a PR that changed since you last looked. It survives restarts until you select
  the PR. Hovering it says what changed:
  - new commits, or draft and ready-for-review changes;
  - CI, merge conflicts, and the review decision;
  - reviews and review requests, and unresolved comments;
  - "Updated on GitHub (a comment, edit, or label)", or "changed, then changed back".

  PR Marmot remembers the last state of the 1,000 most recently seen PRs. _since v0.6.0_ "You reviewed" is a
  reason only on someone else's PR: your reply in a thread on your own is a review to GitHub, not a commit you
  reviewed, so your own PR never carries a reviewed commit or a "You reviewed" reason (the one time this drops
  that stored fact, the PR is marked changed once, with the plain "Updated on GitHub" reason). _since v0.17.0_
- **F-track-2** **Changed** filters the loaded rows to changed PRs and shows how many match the search. A
  selection restored at launch doesn't clear a marker. _since v0.6.0; the count since v0.8.0_ The count is every
  changed PR loaded, whatever the search, and so is **Snoozed**'s: every button counts the loaded PRs. _since v0.13.0_
- **F-track-3** **Watch** (`w`) follows a PR even outside the current view. Up to 50 watches are kept; a 51st drops
  the oldest, and the footer says which. Watched and snoozed PRs refresh in the same request as the board, at most
  50 per refresh, taking turns when there are more. _since v0.6.0_ A watched PR already seen merged is no longer
  fetched. _since v0.14.0_
- **F-track-4** **Snooze** (`s`) moves a PR to a collapsed **Snoozed** group, where it adds no alerts or counts
  until it wakes. **Snoozed** shows or collapses the group, which stays as you left it across launches.
  _since v0.13.0_
  - **One hour**.
  - **Until tomorrow**, which is 09:00 the next calendar day in your time zone (it was 24 hours from now; the
    desktop resolves tomorrow's date and offset, including daylight-saving changes). Timed snooze labels also
    use the offset at their deadline, while One hour remains one elapsed hour. _since v0.20.0_
  - **Waiting for CI** wakes when checks change to passing or failing. It is offered only while the PR's checks
    are running (for several PRs, while any of them are), since a snooze on checks that already finished could
    never wake; the dialog's title names the PR ("Snooze #415 · Introduce workspace search"). _since v0.20.0_
  - **Review again when changed** wakes on a new commit, review, review request, review decision, unresolved-comment
    count, or draft change.
  - **Waiting on** the PR's author wakes when the author submits a newer review. It isn't offered on your own PRs,
    where it could never wake. _since v0.9.1_

  The dialog's choices are numbered: `1`, `2`, `3` … picks one from the keyboard, as its button would, and
  `Esc` closes the dialog. _since v0.20.0_

  A conditional snooze wakes only when PR Marmot sees the PR, and missing data never wakes one. Snoozing again
  replaces a snooze, and **Cancel snooze** ends it. Up to 200 snoozes are kept; a 201st drops the oldest. _since
  v0.6.0; the Snoozed count since v0.8.0_ A snooze ends when PR Marmot sees the PR merged or closed. _since v0.15.1_
- **F-track-5** Desktop notifications for these changes:
  - merge conflict, changes requested, review again after new commits;
  - CI passed (with "and is approved" when it is);
  - pull request changed;
  - a watched PR merged, closed, or became unavailable.

  By default only watched PRs notify. **Notify for every PR entering Needs action** adds your own PRs. Snoozed PRs,
  the row you have selected, and the first refresh after launch never notify. Clicking a notification selects the
  PR, or opens a watched PR that isn't loaded on GitHub. Notifications and their sound can be turned off, and they
  arrive only while the app runs. _since v0.6.0_ Clicking one for any PR the board isn't showing opens it on GitHub.
  _since v0.9.1_ A watched PR's merged, closed, or unavailable notification names the PR (`owner/name #N · title`).
  Notifications nobody clicked no longer stop new ones after the 32nd. A click, and the answer to the permission
  prompt, act the moment they arrive instead of on the app's next 5-second tick. _since v0.15.1_
- **F-track-6** The Dock badge counts, across both views, your PRs that need action plus review requests. It can
  be turned off. _since v0.6.0 · macOS only_
- **F-track-7** Watches, snoozes, and change history are stored apart from preferences under
  `$XDG_STATE_HOME/prmarmot` (or `~/.local/state/prmarmot`), separately for each GitHub host and account. Writes are
  bounded, batched, and atomic. A corrupt file, or one written by a newer version, is kept and reported rather than
  overwritten. _since v0.6.0_ They are written as compact JSON; pretty-printed files from earlier
  versions still read. _since v0.15.1_
  On macOS/Linux, board and attention snapshots and their temporary files are owner-only (`0600`). Desktop
  startup restricts existing regular snapshot files too, leaving symlinks and unrelated files alone. These are
  file permissions, not encryption. _since v0.20.0_
  **Disconnect…** in Settings (F-auth-7) and `prmarmot-cli auth logout` (F-cli-13) delete an account's files, one
  they can't read included. _since v0.30.0_

## Sharing

- **F-share-1** Copy a whole section from its header (hover and click **Copy**, or right-click). The copy respects
  the active search. _since v0.6.0_
  - **Copy list for Slack & docs** pastes titled links into Slack, Teams, Google Docs, email, Notion, Linear, and
    Jira.
  - **Copy Markdown for GitHub** is for GitHub, Discord, and editors.
  - **Copy as table** is for docs and slides.
  - **Copy URLs** gives one link per line.
- **F-share-2** `Shift+Y` copies the selected PR's section as a list. _since v0.6.0_
- **F-share-3** `y` copies the selected PR's URL, and the footer confirms it. _since v0.1.0_
- **F-share-4** In Details you can select text and copy it with `⌘C` / `Ctrl+C`. Its **Copy** menu copies the PR
  URL, number, `owner/name#N` reference, title, or all details. _since v0.5.3_

## Repositories and scope

- **F-repo-1** **All repositories** is the default scope and always first in the repository picker. _since v0.6.0_
- **F-repo-2** Choosing one repository makes a fresh request scoped to it. It never filters the partial
  all-repositories page and passes that off as complete. _since v0.1.0_
- **F-repo-3** The picker is searchable and fills from your accessible repositories. It lists up to 1,000
  repositories, read in 10 pages of 100, plus configured, pinned, and current ones. If discovery fails, those three
  still show, and **Retry repositories** beside the footer's error looks again, the whole reason on hover.
  However narrow the footer, "Repo discovery failed" and **Retry repositories** stay whole; the reason after them
  may elide. _since v0.24.0_
  Organization SSO and GitHub permissions decide what's visible. _since v0.3.0_
  Discovery starts once the first board has loaded, or when you open the picker, so it never competes with the
  board's first request. _since v0.15.1_ The footer shows discovery's status only while it is working or failed;
  how many repositories it found heads **Refresh repositories** at the end of the picker, which looks again.
  The footer has no **Repos** button. _since v0.24.0_
- **F-repo-4** **Pin** adds a repository shortcut to the toolbar, and **Pinned** removes it. Up to 12 pins are kept
  in order. Pins never fetch in the background. _since v0.4.0_ The repository picker lists the pinned repositories under
  **Pinned**, in pin order, right after **All repositories** and before the rest, and offers **Pin current
  repository** / **Unpin current repository** under its count (not in All repositories); at 12 pins it says to
  unpin one first. _since v0.24.0_
- **F-repo-5** A repository that doesn't exist, or that the account can't see, gets its own error instead of an
  empty list. _since v0.7.0_
- **F-repo-6** The starting scope comes from `--repo owner/name` or `--all-repos`, then `PRMARMOT_REPO` /
  `PRMARMOT_SCOPE`, then the config file, then the current checkout's GitHub remote. _since v0.1.0_

## Sign-in and hosts

- **F-auth-1** PR Marmot uses your GitHub CLI (`gh`) login when there is one. _since v0.1.0_ In `auto`, the
  default, a token you chose comes first (`PRMARMOT_TOKEN`, then a pasted personal access token), then the `gh`
  login, then a device-flow sign-in, then the sign-in screen. The GitHub CLI is exempt from organizations'
  OAuth-app restrictions, and PR Marmot's own app isn't. _since v0.9.1_
- **F-auth-2** **Sign in with GitHub** uses GitHub's device flow with PR Marmot's own registration, so there is
  nothing to set up. You type an eight-character code at github.com/login/device. It asks for `repo` and
  `read:org`, and there is no client secret and no server of ours. _since v0.9.0_ The code screen says that an
  organization which restricts OAuth apps hides its repositories until an owner approves PR Marmot, and that
  GitHub offers the request when you authorize. _since v0.10.0_ While it waits, the code screen says so in still
  text, in one sentence core owns for both front ends: open the page, sign in, enter the code, and PR Marmot
  continues on its own. Nothing on the screen moves: the wait is on you, in a browser. _since v0.11.0_ The code
  is letters, digits and hyphens, and the page an https address with nothing hidden in it, or the sign-in does
  not start. _since v0.16.2_ A request declined at GitHub says so and names both ways on: start again, or sign in
  with a token (one core sentence, exported for the iPad). _since v0.20.0_
- **F-auth-3** **Use a token** takes a personal access token. A classic one with `repo` and `read:org` reaches
  every organization you belong to and shows CI. A fine-grained one needs Pull requests: read and Metadata: read
  and covers one owner. The token is never displayed. _since v0.9.0_ The sign-in screen names the classic token
  first, says what it reaches — every organization, their private repositories, ones that restrict OAuth apps,
  and CI — and says what a fine-grained one cannot: an organization's private repositories, absent with no
  error. _since v0.11.0_
- **F-auth-4** A fine-grained token still loads the board. CI it may not read shows as "hidden", and one line under
  the header explains why. _since v0.9.1_ When a pasted fine-grained token carries the board and the GitHub CLI is
  signed in to the same host, a second line says the `gh` login would also reach organization private
  repositories. _since v0.11.0_
  Loading a file's unchanged lines (F-reader-35) in a private repository also needs Contents: read. Without it the
  file keeps showing only its changes, with **Try again**, and its header says "Couldn’t load this file’s unchanged
  lines." _since v0.31.0_ If GitHub answers 403, it says "This sign-in can’t read this repository’s files, so its
  unchanged lines aren’t shown." _unreleased_
- **F-auth-5** GitHub Enterprise Server: set `[auth] host`, `PRMARMOT_HOST`, or `GH_HOST`. Sign in with a token, or
  with the device flow once `[auth] client_id` names that instance's own registration. _since v0.9.0_ A host typed
  in the sign-in screen's **Enterprise host** field is used right away and saved as `[auth] host`. _since v0.9.1_ On the
  `gh` path every `gh` call names that host, so an Enterprise host set here is the one queried, whatever `gh`'s own
  default; a host is only ever a host name — a scheme, path, `user@` or query typed around it is dropped.
  _since v0.16.1_ The host is the app's as soon as the field is submitted, before any sign-in, so a
  `gh auth login --hostname` for it followed by **Retry** finds the app already pointed there; and with no
  `GH_HOST` in the environment at all, `auto` asks `gh` about that host rather than reading it as signed out —
  only a `GH_HOST` naming a different host still does. _since v0.16.2_
- **F-auth-6** A stored token lives in the login keychain on macOS (service `dev.prmarmot.auth`) and in
  `$XDG_STATE_HOME/prmarmot/auth.json` with mode `0600` on Linux. `[auth] store = "file"` uses the file on macOS
  too. _since v0.9.0_ A keychain or token file that can't be read or written is reported as that, with the
  system's reason, instead of "GitHub could not be reached". _since v0.15.1_
- **F-auth-7** Settings shows the host and the signed-in account. **Disconnect** removes a stored token from this
  machine; revoking the grant at GitHub is a separate step. _since v0.9.0_
  **Disconnect…** asks first, then removes all PR Marmot keeps for that account: watches and snoozes, reading
  places and Viewed marks, saved boards, and the stored token when it is the one in use. Settings, themes and
  other accounts stay. _since v0.30.0_
  - The board empties at once and the sign-in screen opens. An answer still on its way brings nothing back, and
    **Open PR…** and the search for repositories wait for a sign-in. _since v0.30.0_
  - A GitHub CLI login or `PRMARMOT_TOKEN` stays: **Retry**, or opening the app again, uses it. _since v0.30.0_
  - If something can't be removed, the account stays connected and Settings names what is left. _since v0.30.0_
- **F-auth-8** Settings and `prmarmot-cli auth status` name the sign-in in use, including `PRMARMOT_TOKEN`, and
  point out a stored token that goes unused while the GitHub CLI is signed in. _since v0.9.1_ **Remove unused
  token…** removes it alone, with its own account's files if that is another account. The account in use keeps
  everything. _since v0.30.0_
- **F-auth-9** `[auth] mode` or `PRMARMOT_AUTH` picks `auto`, `gh`, `device`, or `token`. `PRMARMOT_TOKEN` supplies a
  token for one run and is never stored. It comes before a GitHub CLI login, so it suits CI. _since v0.9.0_

## Refresh, limits and rate budget

- **F-refresh-1** Refresh runs automatically every 5 minutes by default, and `r` refreshes now. The interval can't
  go below 30 seconds. _since v0.1.0_
- **F-refresh-2** The header shows "synced Xm ago" and the live GraphQL rate-limit budget, updated once a minute.
  _since v0.1.0_ The budget turns the warning colour when less than a tenth of it is left, well before refreshes
  pause (F-refresh-5). _since v0.13.0_ Hover it for what the figure is: GitHub's hourly points, what a refresh
  spends, and the reserve refreshing stops at (one core sentence, exported for the iPad). The Review queue's
  unresolved-thread column is headed "Threads". _since v0.20.0_
  While a refresh runs, the status line (and the empty board on a first load) names the request it waits for and
  counts the seconds: "Loading review requests (1 of 2)… 4 s", "Loading PRs available to review (2 of 2)… 7 s",
  "Checking who answered last on open threads…", or that GitHub took too long and fewer PRs are being asked for. It
  repaints once a second only while a request is out. On a view's first load, the rows already known appear before
  the rest: the Review queue across all repositories shows "Requested from you" when the first search lands, about
  half-way, and every view shows its rows before the follow-up about open threads. A board already on screen stays as
  it is until the whole answer replaces it. _since v0.21.0_
  During a refresh, the header shows how old the saved rows are. You can open them while the update runs.
  On first load it counts the rows already in, and a search with no matches says when more may arrive. _since v0.29.0_
- **F-refresh-3** Each refresh is one GraphQL request.
  - My PRs and Involving me return up to 60 PRs and cost about 4 points.
  - The Review queue returns up to 60 requested and 60 candidate PRs and costs about 8 points.
  - Nothing is fetched separately for each PR.

  _since v0.1.0_ All open returns up to 60 PRs plus the ids of up to 100 that request your review, and costs about
  4 points. _since v0.12.0_ The Review queue's second search leaves out the PRs that request your review, which the
  first search already returns, so no PR is fetched twice and Load more no longer offers pages that add nothing
  (measured: 26 of 39 candidates were duplicates). Across all repositories the Review queue sends its two searches
  as two requests, one after the other: both in one request ran at 85–100 % of GitHub's 10-second cut-off and
  failed one run in three; each alone takes about half of it. Followed PRs ride on the first. _since v0.16.0_ Its
  Load more page goes the same way, one request per search. _since v0.16.1_
- **F-refresh-4** When GitHub says there is more, a **partial results** notice appears. **Load more** fetches the
  next page, up to five pages for each search: 300 authored results or 600 review candidates. A refresh returns to
  page one, and a failed page keeps what's already loaded. _since v0.3.0_ The new rows join their sections, and the
  footer says how many arrived ("60 more PRs loaded, sorted into their sections"). _since v0.12.0_ The app no
  longer waits for you to ask: after page one, every view loads the next pages by itself, one request after
  another, until every PR is in or the search holds 300 (also when GitHub answers only 30 at a time). The header
  says "Loading more PRs (60 of 119 so far)…" meanwhile, and a refresh loads as many pages again. Only past 300,
  or when GitHub refuses a page, does the partial-results notice stay, with **Load more** to retry. The CLI still
  loads the pages `--pages` asks for. _since v0.21.0_
- **F-refresh-5** Refreshes pause while fewer than 50 points remain, leaving the rest of the hourly budget to your
  own tools, and the header says so. A rate-limit wait is always between 60 seconds and 15 minutes, never until a
  far-off reset. _since v0.1.0_ When GitHub refuses a request, the wait is the `retry-after` it asked for, or else
  until a spent budget resets, rather than always the one-minute floor. _since v0.12.1_ Both pauses say when the next
  try is and count down to it ("GitHub API budget low (42 left) — retrying in 3m"). _since v0.15.1_
  Where the header has no room for the sentence, the state stays whole instead: "Paused · retry in 3m", or
  "Refresh failed" for a failed refresh, with the whole reason on hover and in the accessible name. _since v0.24.0_
- **F-refresh-6** Each PR's data is capped: 20 labels, 15 review requests, 60 reviews, 100 review threads (so the
  unresolved count stops at 100), and the latest commit's CI rollup. _since v0.1.0_ The reviews and threads read are
  the newest ones, and a PR with more than 100 threads shows its unresolved count as a minimum ("5+ unresolved
  comments"). _since v0.14.0_
- **F-refresh-7** If the first load fails, **Retry** tries again. A watched PR you can no longer see is reported as
  unavailable, and the refresh still succeeds. _since v0.5.0; unavailable PRs since v0.7.0_ Through the GitHub CLI,
  an HTTP error GitHub explains in its response body (bad credentials, a rate limit, a timed-out query) gets its own
  message and handling instead of "unexpected GitHub response". _since v0.15.1_
- **F-refresh-8** An idle window repaints at most once a minute, with no animated spinner, so the GPU stays idle.
  _since v0.9.0_ Scrollbars still show while you scroll and hide when idle, but without the fade, which drew about
  80 frames after every scroll or arrow key. _since v0.15.1_
- **F-refresh-9** GitHub stops a request after about 10 seconds, and a page of 60 PRs spread over many
  repositories can take longer. When GitHub gives up, PR Marmot asks again at once for 30 PRs, and that view keeps
  loading 30 at a time, Load more included, until you quit or change the repository. `prmarmot-cli watch` does the
  same between polls. A smaller page shows like any other partial page, with the **partial results** notice and
  Load more (F-refresh-4); nothing says why it is smaller. _since v0.14.0_ The `gh` path now recognizes GitHub's
  cut-off when it arrives as an HTTP 502 or 504 with a body, and a view that timed out at both sizes, or whose All
  open filter changed, stays on 30-row pages. One-shot `prmarmot-cli` runs remember a view that needed small pages
  for an hour (`small-pages.json` beside the attention files), so the next run doesn't pay the timeout first.
  _since v0.15.1_ A 30-row request GitHub gives up on is sent once more unchanged before the refresh fails: a
  request that normally takes 4–5 seconds still ran into the cut-off once in ten, so its size is not what failed.
  One retry only. When a refresh does fail this way, the status line, `prmarmot-cli`'s error and the iPad all say
  the same sentence — "GitHub gave up on this request before it finished — it stops answering after about 10
  seconds. Try again in a moment." — instead of `gh: HTTP 502`. _since v0.16.0_ An answer GitHub cut short with
  no status, which `gh` reports as "unexpected end of JSON input", counts as the same cut-off, so it gets the
  30-row retry and the same sentence. _since v0.18.1_
- **F-refresh-10** A refresh that fails on the way — GitHub's cut-off, a server error, the network — is tried
  again by itself after 15, 30 and 60 seconds, the status line and the empty board counting down ("… — retrying
  in 15 s"); the rows already on the table stay. After the third try the next one is the refresh timer's or
  yours (**Retry**, `r`). A refresh of any kind or a switch to another queue replaces the scheduled try; a
  refused sign-in, a rate limit (which has its own pause) or a missing repository is never retried. _since v0.18.1_
- **F-refresh-11** At launch the board shows the rows it had when the app last quit — every queue it had loaded,
  each with the time it was synced — while the first refresh runs, instead of an empty table or an error over
  one. Nothing restored notifies; "changed since you looked" marks still come from the attention file. The rows
  are kept in `board-<host>-<account>.json` beside the attention files, written a second after each answer by
  the build that reads them; a file another version or another account wrote is ignored, and the first launch
  of a new version starts empty. _since v0.19.0_
  A file an older version wrote is read too, so the first launch after an update shows the board instead of every
  view's first search on an empty table; a row field the older version did not write takes its default, and a file
  of another shape or another account is still ignored. _since v0.21.0_ When a view has no saved board, the first
  board of a run is followed by one background load of the other of My PRs and the Review queue, after the open
  view's answer rather than beside it, so the first switch shows rows at once. _since v0.21.0_
  With **All open** of one repository open, a switch to **My PRs** or the **Review queue** shows rows as recent as
  All open's last refresh at once, each sorted into that view's own sections with its own Notes, and the view's own
  refresh still follows and replaces them. These rows notify nothing, count nothing in the Dock badge and are not
  saved. When All open did not load every open PR, or a filter narrowed it, nothing is reused. _since v0.30.0_
  Once a snapshot is one configured refresh interval old, **Showing older data** appears above the table with
  its age and updating, paused or failed status. It warns that PRs may have changed or merged and stays until a
  successful refresh, even for an empty snapshot. **Refresh now** is offered when not updating or rate-limited.
  _since v0.20.0_
  The app saves only unfiltered **All open** boards. The first time you upgrade from v0.28.0 or earlier,
  **All open** loads again because older files didn't record whether a filter limited the results.
  **My PRs** and **Review queue** still restore from those files. _since v0.29.0_

## Settings, theme, shortcuts

- **F-settings-1** **Settings** edits these and applies them without a restart:
  - reviewer suggestions, the refresh interval, and the theme;
  - notifications and their sound;
  - the Dock badge and automatic update checks;
  - the section order. _since v0.12.0_
  - where Details sits (F-board-16). _since v0.13.0_
  - the colours and the skin (F-settings-9, F-settings-10). _since v0.20.0_

  Settings opens from the footer, from the PR Marmot menu, and with `⌘,` / `Ctrl+,`. _since v0.20.0_
  **Advanced** holds issue links, whether every PR entering Needs action notifies, and the config file's path.
  **Save** checks each field and puts any error beside it, and **Cancel** discards your edits. Reviewer names must
  be valid GitHub logins, and an issue URL must be `http(s)` and contain `{id}`. A field set by an environment
  variable is disabled and names that variable. Settings also shows the version. _since v0.5.0; notification,
  badge and update switches since v0.6.0_
- **F-settings-2** Every setting lives in an optional TOML file at `$XDG_CONFIG_HOME/prmarmot/config.toml` or
  `~/.config/prmarmot/config.toml`. The app writes changes back and keeps your comments. A file it can't parse is
  never overwritten, and the app starts with defaults. _since v0.1.0_ A banner says the file was ignored and why,
  until you dismiss it or a Settings save succeeds. _since v0.9.1_ The same banner lists, one line each, every
  single value that is ignored (a bad issue-link pattern, a `[repo_reviewers]` key that isn't `owner` or
  `owner/name`, `stale_after_days = 0`, an unknown `[auth]` `mode` or `store`, and _since v0.12.0_ a `section_order`
  entry that is not a section; _since v0.13.0_ a `[collapsed_sections]` view or section it doesn't know, and a
  `details_position` other than `auto`, `bottom` or `right`; _since v0.21.3_ a `[sort]` view or word it doesn't know,
  and `smallest` outside `review`), from the file or the environment.
  It shows four lines at most; the last counts the rest and lists them in its tooltip. _since v0.10.0_ A file it
  can't read is left alone too, and so is a key of the wrong kind (`window = 900`), which no longer stops the app
  when it saves. Each write goes through a temporary file and a rename, so a crash never leaves half a config, and
  a symlinked config is still written through to its target. _since v0.15.1_
- **F-settings-3** Settings are applied in this order: command-line options, then environment variables
  (`PRMARMOT_REPO`, `PRMARMOT_SCOPE`, `PRMARMOT_REFRESH_SECS`, `PRMARMOT_THEME`, `PRMARMOT_DEFAULT_REVIEWERS`,
  `PRMARMOT_ISSUE_PATTERN` with `PRMARMOT_ISSUE_URL_TEMPLATE`), then the file. _since v0.1.0_
- **F-settings-4** The theme is system, light, or dark, and `t` cycles through them. System follows the OS
  appearance live. _since v0.1.0_
- **F-settings-5** The window opens at 1440 × 860 and can't be made smaller than 900 × 560. Across launches the app
  remembers the scope, the last repository, the theme, the starting view, the window size, and pins. _since v0.1.0_
- **F-settings-6** Keyboard shortcuts work from any dashboard control, but never while you type in search, the
  repository picker, or Settings. The footer opens the full list. _since v0.1.0; the list since v0.5.0_ The list
  names the views as the board does ("Involving me / Review queue / All open", or "My PRs" with one repository),
  shows search grammar (`label:`, `is:stale`) as words rather than keycaps, and scrolls inside the window instead
  of running off it. _since v0.20.0_ Choosing a
  repository in the picker gives the keyboard back to the board, and the footer names `Space` for Details.
  _since v0.15.1_ The footer says `⏎` opens in the browser. _since v0.24.0_
  Type an action or key in **Filter shortcuts** to narrow the list. `Enter` in the field never runs a shortcut.
  `Esc` clears the filter, then closes the list. _since v0.27.0_
- **F-settings-7** Quit from the app menu or with `⌘Q` / `Ctrl+Q`, which works everywhere, even in text fields.
  _since v0.5.0_ Plain `q` no longer quits: it was one stray key away from losing the board (critique 2026-10-21).
  _since v0.20.0_ Closing the window (the red button, `⌘W`)
  quits too; before, the app kept running with no window and no refresh until Quit from the Dock menu.
  _since v0.15.1_
- **F-settings-8** **Section order** in Settings puts the sections in your own order: one list for every view,
  each section moved with its up and down buttons, and **Reset to default**. The list says which views show each
  section; each view shows the ones it has, in that order. Snoozed stays last and stacks stay inside their
  section, and nothing is hidden or counted differently. It is saved as `section_order` in config.toml, written
  with the JSON section keys (`section_order = ["available", "await"]`); sections left out follow in their
  default order. `prmarmot-cli` prints its views in the same order. _since v0.12.0_ The up and down buttons show
  their arrows; from v0.12.0 to v0.14.0 the icon files were not in the app and the buttons were blank.
  _since v0.15.1_
- **F-settings-9** **Colours** picks the colour set the board draws with, apart from the appearance: Classic (the
  default, the colours the app has always had), Studio (cool, layered) or Mineral (warm stone and paper), each
  with a light and a dark side whose text meets WCAG AA on every surface it is drawn on. A theme file in the
  `themes` folder beside config.toml (gpui-component's JSON theme format, a light and a dark theme of one name
  in one file) is listed by its name; its colours are used even when its contrast is poor, which Settings says,
  and a file that can't be read is named in the config banner. Type size and corner radii never come from a
  theme. Saved as `colors` in config.toml; an unknown value is reported and Classic is drawn. _since v0.20.0_
- **F-settings-10** **Skin** decides how the elements are drawn, with any colour set: Classic (the default, the
  full-width table as it has always been) or Glacier, which sets the table and Details on an inset sheet with
  rounded corners and a shadow, gives every section a rail and a count capsule in its tone, parts rows with a
  hairline instead of zebra striping, marks the selected row with a rail (and an outline while the window is
  active), and puts a blocking note (a merge conflict, failing CI) in a capsule of its tone. Outside the compact
  layouts, failing CI gets a capsule too. Approved, routine and waiting states stay a dot and a word; an approved section's rail
  and count are muted. The current repository, Pin, the quick filters, Load more and the selected view say "on"
  one way: a tint of the link colour under the text, a step bolder, with a mark on the toggles; Search and
  Details keep their keycaps. A hovered row is a breath of the text colour, a selected row a stronger tint of
  the accent that stays under the pointer, and section headers take no hover. Label chips keep an opaque fill
  with an edge on any row. From 1,120 points of table width, Title gets the room its longest title needs, up to the
  table's width less the widest Note's first phrase, which is never cut; the Note column takes the rest, to the
  table's edge, and shortens its tail. A dragged column width still wins. The "N need you" badge is amber, and
  red only while one of those PRs has a blocking problem. The counts, shortcuts and row heights are the same in
  both skins. Saved as `skin` in config.toml. _since v0.20.0_ Classic shares the structure:
  every section header carries a band and a rail in its tone (an approved section's muted), the toolbar's filters
  are plain words that fill only when on, the current repository and Pin say "on" the same way, Pin is shown
  only with one repository, and Classic's primary buttons are blue rather than neutral; Classic dark's table is
  drawn in the palette's own dark rather than the framework's. Glacier's Search and Details buttons keep an
  outline with their keycap. _since v0.20.0_
- **F-settings-11** In every look, the selected segment of a Settings control (Appearance, Skin, Details
  position, each On/Off) is filled with a tint of the link colour, edged in it and set bolder, with the others
  muted; the edge reads at 3:1 or better in every built-in set and mode. Group headings are bolder than the
  labels under them, each caption sits under the control it explains, and a hairline above Cancel and Save says
  when the form scrolls on under them. With Studio, Mineral or a theme file, Save and the other primary buttons
  take the set's own accent, and plain buttons at rest keep the set's quiet border rather than the text-field
  boundary. _since v0.20.0_ The Skin and Colours captions say what each choice does in a sentence, and **Show
  folder** beside Colours opens the themes folder in the Finder. A dialog (Settings, Snooze, Shortcuts) dims the
  board behind it. _since v0.20.0_
- **F-settings-12** Appearance, Colours and Skin preview immediately. Classic and Glacier have visual choices;
  **Preview on board** moves the same Settings draft to a compact panel so the board is visible. Selection,
  filters and unsaved fields survive moving back to Settings. **Cancel** restores the original look without
  writing config or starting a fetch; only **Save** persists the draft. _since v0.20.0_
- **F-settings-13** Glacier's window chrome uses native macOS blur and a small static grain tile, with opaque
  surfaces on Linux or when Reduce Transparency is enabled. Tables and dialogs keep their theme backgrounds.
  Details and the appearance preview have short entrance transitions, disabled with Reduce Motion; no animation
  loops run while idle. Rounded sheets retain inset containment rather than rounded subtree clipping.
  _since v0.20.0_
- **F-settings-14** The Dock icon follows the appearance the board is drawn in: a pale slate tile when it is light,
  the slate tile when it is dark, and with Appearance set to System it changes when macOS does. Finder and
  Launchpad keep the slate icon. _since v0.21.0 · macOS_
- **F-settings-15** The menu bar has **About PR Marmot** and **Check for Updates…**; a **View** menu with the three
  views (`⌘1` `⌘2` `⌘3`, the open one ticked, All open greyed across all repositories) and **Refresh** (`⌘R`); a
  **Window** menu (Minimize `⌘M`, Zoom); and **Help** with the keyboard shortcuts, the website, the release notes
  and a link to report a problem. _since v0.21.0 · macOS_
- **F-settings-16** Settings opens without waiting on the system keychain. The Account block names the sign-in the
  board is already using, and the keychain is read in the background only to correct it. Changes to the window,
  section order and appearance are written to disk off the UI thread. They are flushed when you quit, and
  **Save** waits up to a quarter of a second for them before it writes. _since v0.21.0_

## Updates and install

- **F-install-1** Prebuilt releases are signed with a Developer ID and notarized. The installer checks the
  published checksum, the signature, the notarization ticket, and Gatekeeper acceptance before installing. _since
  v0.6.0 · macOS on Apple silicon_ It also checks that the app is signed by PR Marmot's own Apple team, since
  Gatekeeper accepts any notarized developer, and it moves the installed app aside rather than deleting it, so a
  failed install leaves the previous version in place. _since v0.15.1_
- **F-install-2** Homebrew: `brew install --cask oliver-kriska/tap/prmarmot`. The cask also links `prmarmot-cli` and
  its shell completions. _since v0.6.0; the CLI since v0.7.0, completions since v0.8.0 · macOS_
- **F-install-3** Every install path uses one `/Applications/prmarmot.app`, and the installer removes an older
  `~/Applications` copy. _since v0.7.1 · macOS_
- **F-install-4** `install.sh` has these options:
  - `--repo` sets the first repository;
  - `--dir` and `--bin-dir` choose where the app and the CLI go;
  - `--from-source` builds on your machine.

  It writes a config file only when it can resolve a repository you can reach, and never overwrites an existing
  one. _since v0.1.0_
- **F-install-5** The GitHub CLI is optional: the cask doesn't depend on it, and without it the installer tells you
  the app will ask you to sign in. _since v0.9.1_
- **F-install-6** On launch, and at most once a day after that, the app checks for the latest stable release and
  shows a banner when there is one.
  - For a direct install, the banner opens the release page.
  - For a Homebrew install, the banner gives the Homebrew command (below). Up to v0.20 a helper process upgraded
    the cask after the app quit and reopened it. Since v0.21.0 the app starts no helper; on its first launch it
    only reports a failure that an older version's helper left behind.

  The check can be turned off. _since v0.6.0_ It asks through the GitHub CLI when that can answer, and otherwise
  asks GitHub directly without a token. _since v0.9.1_ **PR Marmot → Check for Updates…** asks right away, even
  with the automatic check off or already done today, and answers in a dialog: up to date, a newer version with
  **Download** (direct install) or the Homebrew command, or why the check failed. _since v0.21.0_ A Homebrew install
  is no longer upgraded by the app: the banner and the dialog say to quit PR Marmot and run
  `brew update && brew upgrade --cask prmarmot && open -a prmarmot` in Terminal, and **Copy command** puts it on
  the clipboard. `brew update` comes first because Homebrew refreshes its index only once a day on its own and
  would call a release from the last day "already installed". _since v0.21.0_
- **F-install-7** The first PR Marmot launch copies the former `prboard` app's config and state once and leaves the
  originals alone. If the copy fails, the app stops with an error instead of starting empty. _since v0.6.0_
- **F-install-8** Linux and Intel Macs build from source, and `install.sh --from-source` puts the binaries in
  `~/.local/bin`. There are no prebuilt Linux packages yet. _since v0.1.0_
- **F-install-9** Nix: the repository has a flake. `nix develop`, or direnv, gives the build environment, and
  `nix build` or `nix run` builds the app from source. Only Apple silicon has been tried; Linux and Intel Macs are
  untested. _since v0.10.0_

## Terminal and agent CLI

- **F-cli-1** `prmarmot-cli mine` and `prmarmot-cli review` print the app's My PRs and Review queue. They use the
  same query, categories, Notes, sections, stacks, config file, and sign-in. The CLI reads the app's watches and
  snoozes but never changes them, and never clears a changed marker. _since v0.7.0_ It no longer asks GitHub who
  you are on every run: it uses the login saved at sign-in, or on the `gh` path `gh`'s own ten-minute cache, which
  is kept per token. _since v0.14.0_ What GitHub sends is printed as text only: a control character or escape
  sequence in a title, label, login, branch or check name becomes a space in the table, text and Markdown output,
  so a PR cannot write to your terminal; the JSON keeps the strings as they are. _since v0.16.1_ An error GitHub
  worded is cleaned the same way on stderr. _since v0.16.2_
- **F-cli-2** It is bundled inside the app and linked by every installer. It has no GPUI dependency, so it builds
  without Metal (`cargo install --locked --git https://github.com/oliver-kriska/prmarmot prmarmot-cli`), with Rust
  1.85 or newer. _since v0.7.0_
- **F-cli-3** Scope and view options:
  - `--repo owner/name` or `--all-repos` choose the scope, and `--authored` keeps only PRs you opened.
  - `--changed` keeps changed PRs and says what changed, and `--watched` keeps watched PRs.
  - `--snoozed` expands the Snoozed group.
  - `--pages N` loads up to five pages.

  _since v0.7.0_
- **F-cli-4** `--stale` keeps PRs that have waited too long. `--sort smallest` or `--sort wait` orders the pickup
  sections, and Notes end with the wait and the size band. _since v0.8.0_ `--sort updated` lists the most recently
  updated PRs first inside each section, as Recent first does (F-note-8), in `mine`, `review` and `all`; `smallest`
  stays the review queue's, and `--json` says `"sort": "updated"`. _since v0.21.3_ `--agent` keeps only PRs a coding agent or
  bot opened and `--no-agent` only a person's (F-search-9); `--json` says which in `filters.agent`. _since v0.15.1_
- **F-cli-5** `--filter "<query>"` runs the desktop search grammar over the loaded PRs. _since v0.9.0_
- **F-cli-6** Output formats: a width-aware table on a terminal, Markdown when piped, `--format markdown`, and
  `--json`. The table follows `COLUMNS`, and `--no-color`, `NO_COLOR`, or `TERM=dumb` turn colour off. _since v0.7.0_
  The table and Markdown take each cell's words from the app's table: no checks show as "—", a PR nobody was asked
  to review as "Not requested", and an empty Review queue says what it looked for. `--json` is unchanged.
  _since v0.15.1_ A stack or branch tree's sub-header is a bold row of the Markdown table above its first layer,
  as the table draws it ("Branch tree #12 · 2 loaded PRs"). _since v0.19.0_
- **F-cli-7** `--json` follows the versioned `prmarmot-cli/board@1` contract.
  - Sections have stable keys.
  - Each PR carries its categorization facts, pickup age, size, and attention state.
  - Within `@1`, fields are only added. A field's values can grow: `ci: "hidden"` arrives in 0.9.1.

  _since v0.7.0_
- **F-cli-8** JSON Schemas (draft 2020-12) for the board and for watch events live in `cli/schema/`. The CLI's tests
  check real output against them. _since v0.8.0_
- **F-cli-9** `prmarmot-cli watch [mine|review]` streams changes, one line each: text on a terminal, NDJSON
  (`prmarmot-cli/event@1`) when piped.
  - It polls at `refresh_secs`, one request per poll for the view's first page. `--interval` overrides it but never
    goes below 30 seconds.
  - Events: `ready`, `changed`, `added`, `removed`, `rate_limited`, and `error`.
  - A removed PR costs one small extra request to learn whether it merged or closed, for up to 50 removals per
    poll; the rest are reported as `unknown`. That request asks for their state alone, about one point.
    _since v0.14.0_
  - `--events N` exits after N events.

  _since v0.7.0_
- **F-cli-10** `watch --pr owner/name#N`, or the PR's URL, follows one pull request in any repository. The stream
  ends when it merges, closes, or becomes inaccessible. _since v0.7.0_
- **F-cli-11** `--until` turns a `--pr` follow into a wait whose exit code is the answer. Several conditions can be
  given, and a merge always counts as met. `--timeout` (`90s`, `30m`, `1h30m`) gives up with exit 6.
  - `ci-pass`, `approved`, `mergeable`, and `merged`.
  - Exit 0 when a condition is met, 5 when none can hold any more.

  _since v0.8.0_
- **F-cli-12** Exit codes:
  - 0 ok
  - 1 GitHub, network, or file error
  - 2 usage error
  - 3 not signed in
  - 4 rate limited
  - 5 `--until` unmet
  - 6 `--timeout` reached

  Errors go to stderr, and stdout carries only the view or the events. _since v0.7.0; 5 and 6 since v0.8.0_
- **F-cli-13** `prmarmot-cli auth login`, `status`, and `logout` handle signing in from the terminal. `login` can
  use the device flow, `--with-token` on stdin, `--host` for Enterprise, or `--client-id`. _since v0.9.0_
  `logout` removes what PR Marmot keeps for the account in use, not only its stored token: watches and snoozes,
  reading places and Viewed marks, saved boards, and its entries in `small-pages.json`. _since v0.30.0_
  - It names the account and what goes, says it can't be undone, and asks. With no terminal it removes nothing and
    exits 2 unless `--yes` is given. It exits 1 when you decline or something stayed. _since v0.30.0_
  - Settings, themes, and other accounts and hosts stay. A GitHub CLI login stays signed in, and so does
    `PRMARMOT_TOKEN`; only the files of that account go. _since v0.30.0_
  - A stored token that is unused beside a GitHub CLI login is removed alone, with its own account's files if that
    is another account. The account in use keeps everything. _since v0.30.0_
  - The token goes last: if a file can't be removed, the token stays and `logout` lists what is left. If it can't
    find out whose token it is, it removes the token, keeps the files, and says so. _since v0.30.0_
  - Quit the app first: while it is open, it writes the files again. `logout` says so. _since v0.30.0_
- **F-cli-14** `prmarmot-cli skill` prints an embedded skill for coding agents.
  - `skill install` installs it for Claude Code; `--agent agents` targets `~/.agents/skills` (Codex, Copilot,
    Cursor, Gemini CLI, OpenCode, Amp), and `--agent all` does both.
  - It won't overwrite an edited copy without `--force`.

  _since v0.7.0_
- **F-cli-15** `prmarmot-cli completions bash|zsh|fish` prints a completion script for commands, flags, and flag
  values. The cask installs all three. `install.sh` and `make install` link the bash or fish script for your login
  shell and print the zsh line. _since v0.8.0_
- **F-cli-16** `prmarmot-cli all --repo owner/name` prints All open (F-board-14) with an Author column.
  - `--filter` sends its `label:` and `author:` terms to GitHub like the app does, and the status line reads "60 of
    762 open" or "40 match". A footer names the terms that checked only the loaded PRs.
  - `--json` adds `total` and `mode: "all"`.
  - Without a repository it exits 2 before any request. `watch` doesn't take `all`, and `--sort smallest` and
    `--authored` don't apply (`--sort updated` does, _since v0.21.3_).

  _since v0.12.0_

- **F-cli-17** `prmarmot-cli pr OWNER/NAME#N` (or the PR's URL) prints one pull request in full: its title and
  URL, its status and section, every line of the app's Details panel (the Note and the evidence behind it, CI,
  checks, threads, reviewers, reviews, your review, the wait, size, labels, issue, stack), and what PR Marmot
  marks it as (watched, snoozed, changed, stale). Plain lines on a terminal, Markdown when piped, and `--json`
  prints `pr@1` (`cli/schema/pr-v1.schema.json`): the `board@1` PR object plus `status` — open, merged, closed, or
  inaccessible, which exits 1. One small request after the id lookup, as `watch --pr` does. _since v0.15.1_

- **F-cli-18** `prmarmot-cli report [--since 1d]` prints a standup: PRs involving you that merged since the moment
  (yours, or by whom), PRs you opened since it and where each stands now (its section, merged, or closed), your
  open PRs that still need you with the Note, and your open PRs in Awaiting review with how long each has waited
  ("waiting 4d · stale") and what the board says. `--since` takes `12h`, `3d`, `1w`, or a date (that day's local
  midnight); the default is one day, and the title shows the moment in local time. Markdown when piped (ready to
  paste) and plain lines on a terminal list at most 10 PRs under Still need you and under Awaiting review and count
  the rest; `--json` prints `report@1` (`cli/schema/report-v1.schema.json`), whose `blocked` and `waiting` entries
  are `board@1` PR objects. One plain two-alias search (1 point measured, 100 rows per list, `truncated` past that)
  plus the My PRs fetch, whose first page is all the report reads: `open_truncated` and a footer say when your open
  PRs filled more than it. _since v0.15.1_

## Reading changes

- **F-reader-1** **Read changes** shows a pull request's changes inside the app, read-only: nothing is written to
  GitHub, and there is no commenting, replying, resolving, approving or Viewed write-back. **Open in browser** opens
  the PR on GitHub. _since v0.23.0_
- **F-reader-2** Ways in: **Diff** beside a hovered or selected row's title where it fits (F-board-21), `d` with one row
  selected, `⌘⏎` / `Ctrl+Enter`, **Read changes** in Details and in the footer, and View → **Read Selected PR's Changes** (_since v0.24.0_; was **Read Changes**). With a
  saved place they read **Resume** and **Continue reading**, and a book icon marks the row. With nothing selected the
  footer's button is disabled and says "Select one PR to read its changes." (where the footer is narrow, "Select
  one PR", the whole sentence on hover; _since v0.24.0_); it is hidden while several rows are selected. Details also offers **Read threads** when the PR has unresolved threads, opening at the first one that is
  your turn. Opening fetches nothing until you click, and hovering marks nothing. **Back to board** or `Esc` returns
  to the row you came from; `Esc` first closes Find and the file filter. _since v0.23.0_
- **F-reader-3** Opening asks GitHub for the changes, the first page of review threads and your Viewed marks, all
  reads. A PR with up to 300 files is read as one comparison; a larger one is listed 100 files a page, up to 3,000
  files ("Only the first 3000 files are available here."). **Reload changes** (`⌘R` / `Ctrl+R`) reads them again,
  and the threads too if the head commit moved. When the PR changes while you read, a notice says which commit you
  are reading and offers **Load latest changes**. A failed open says why ("The request timed out. Try again in a
  moment.", "This sign-in can't read changes for this repository.", …) with **Try again** or **Check sign-in**, and
  **Open in browser**. _since v0.23.0_
  A board refresh checks the head commit and target branch without moving your place. If the refreshed board
  doesn't include the PR, a visible reader asks GitHub for its revision and state at most once per refresh
  interval. The footer keeps the commit you're reading visible until a verified reload, even after a failed
  attempt. **Load latest changes** moves from the toolbar to the footer when space is tight. _since v0.28.0_
- **F-reader-4** **Unified** or **Split**, switched in the toolbar and kept as `reader_layout`. Syntax colouring
  (Astro, Bash and other shell files, C, CMake, CSS, diffs, EJS, Elixir, ERB, Go, HTML, Java, JavaScript, JSON, Lua,
  Make, Markdown, PHP, Protocol Buffers, Python, Ruby, Rust, SQL, Svelte, Swift, TOML, TypeScript (TSX only in
  part), YAML and Zig; Kotlin, C#, Scala and C++ read as plain text for now; Vue, XML and property lists borrow
  HTML's colours and Dockerfiles Bash's) is on by default; Settings → **Reading changes** → **Syntax colouring** or
  `reader_syntax = false` turns it off, and files over 2,000 lines or 256 KB are drawn without it. Changed words
  within a line are highlighted. In a window narrower than 1,100 points, the file list becomes a picker over
  the code. _since v0.23.0_ As the toolbar runs out of room, **Recent reads**, **Open in browser**,
  **Reload changes** and **Description** move into **More**, in that order. _since v0.28.0_
  When a nearby insertion or deletion shifts an edit in a small block, word highlights follow the edit.
  With as many lines added as removed, the reader pairs lines by position unless another line matches better.
  If a shift is ambiguous or would highlight unrelated words opposite each other, the reader highlights only
  the changed lines. _since v0.26.0_
- **F-reader-5** The footer shows the line count when it fits. It adds "26 of 28 files shown" only when the
  list is incomplete or the reader can't show every file. The footer has Previous/Next file with Previous/Next
  change (or thread); narrow windows keep the second pair. **More** holds Find, every step, the comment modes,
  **Collapse loaded files** / **Expand loaded files**, **Reading settings…** and **Keyboard shortcuts**; a step at
  its end is greyed out. _since v0.23.0_ The steps sit under a **Navigate** heading and the comment modes under
  **Comments**, in the same menu; **Open PR…** comes before **Reading settings…** and **Keyboard shortcuts**, which
  are last, and a menu taller than the window scrolls. _since v0.24.0_
- **F-reader-6** **Files** shows the changed files as a tree. Chains of single folders are joined
  (`crates/hir-ty/src`); folders come first, then files, in natural order. Each file has its Viewed mark (or
  "changed since you viewed it"), its name, its unresolved-thread count and its change letter: **A**dded,
  **M**odified, **D**eleted, **R**enamed, **C**opied. A long name is cut in the middle and keeps its ending; hover
  shows the full path. A closed folder counts its files and says "Reading" when the file you are reading is inside.
  PRs with up to 200 files open with every folder open; larger ones open the folders leading to the first file.
  "Find file by path" filters by any part of a path, old names included; **Unviewed only** hides the files you
  have viewed. The count beside the filter shows matches, even zero, and says "loaded" for a partial list.
  A complete list with no filter doesn't repeat the file total. Keys in the list: ↑ ↓, Home, End, → and ← to
  open, close or move between folders, Enter to open a folder or read the file. The order of the code never
  changes: the tree is a map of it. _since v0.23.0_
- **F-reader-7** The current file, for the tree and for `v`, `,` and `.`, is the one whose header is readable at the
  top of the code. Its tree row has a thin stroke at the list's edge over a quiet tint, and its header carries the
  same stroke; hovering a row only shades it, and keyboard focus draws a ring. A file you pick (in the tree, with
  `,` `.`, a thread or a Find match) stays current even when the code can't bring it to the top, until you scroll
  the code yourself or step with `[` `]`. _since v0.23.0_
- **F-reader-8** File headers show the path (with the distinguishing parent folder when two files share a name; the
  full path on hover), "Renamed from …" or "Copied from …", the line counts and a **Viewed** checkbox. A file with no
  content change says so ("No content changes.", "File permissions changed."). _since v0.23.0_
- **F-reader-9** **Viewed** (the checkbox, or `v` with the code focused) marks the current file and folds it;
  unmarking unfolds it. Marks are kept on this computer with the reading place, and are
  never sent to GitHub. A file whose content changes loses its mark and says "Changed since viewed.". Files you
  marked Viewed on GitHub are read when the PR opens and ticked here; a file you unticked here stays unticked. When
  that read fails the footer adds "Viewed marks from GitHub unavailable". _since v0.23.0_ Marks are kept for up to
  1,000 files per PR; with that many kept, unticking a file holds for this visit only, and the footer says so.
  _since v0.25.0_
- **F-reader-10** Lockfiles, minified and generated files, and any file over 2,000 lines or 256 KB or with a line
  over 1,000 bytes stay closed until you click **Load file**, and so does every file once those shown reach 20,000
  lines or 2 MB. Binary files, files over 4 MB or 50,000 lines or with a line over 64 KB, and files that would take
  the reader past 8 MB or 100,000 lines offer **Open file in browser** instead. _since v0.23.0_
- **F-reader-11** Review comments sit under the line they are about, or under the file header for a file-level
  comment, expanded, collapsed to one line, or hidden: **More** changes it for this visit, `reader_comments` and
  Settings set how each visit starts. A card can be collapsed, expanded, or hidden on its own, its replies shown or
  hidden, and its conversation opened in the browser. Labels say "Your turn", "You replied last", "Resolved", "New
  since last thread visit". Comment text is drawn from Markdown (paragraphs, emphasis, lists, quotes, code, links,
  suggested changes); images are never loaded and links open in the browser. _since v0.23.0_
  - When **Open thread in browser** is available, **Thread actions → Copy thread link** copies that same link
    without leaving your place. _since v0.27.0_
- **F-reader-12** **Threads** lists the review threads, with **Include resolved**
  (`reader_resolved`) and **Load more threads**. A thread whose line can't be verified is listed with the reason
  ("This thread's line couldn't be verified.", "This thread is in a file that hasn't been loaded.", …), never placed
  on a guessed line; threads on an earlier version are grouped under "Earlier versions". _since v0.23.0_
  **Your turn only** limits the list and previous/next thread controls to open threads marked "Your turn" for
  this visit. Inline cards stay visible. Clear the filter to return to your **Include resolved** choice. _since v0.27.0_
- **F-reader-13** Keys in the code: `[` / `]` previous and next change, which say "First change" or "Last change"
  when they wrap and "No other change" when there is nowhere to go; `,` / `.` previous and next file; `Shift+P` /
  `Shift+N` previous and next thread; `p` / `n` the previous and next layer of a stacked PR; `v` Viewed; `e` unchanged lines (F-reader-35); `/` find a
  file by path; `⌘F` / `Ctrl+F` find in loaded changes, then Enter and `Shift+Enter` for the next and previous
  match; `Esc` closes Find, the picker, or the reader. More → **Keyboard shortcuts** lists them. _since v0.23.0_
  **Previous file** and **Next file** (keys, More and footer) follow the path and **Unviewed only** filters.
  If marking a file Viewed hides it, you can still step from its place in the list. _since v0.26.0_
  After you follow a thread into the code, **Jump back** (`⌘[` on macOS, `Alt+←` on Linux, More → Navigate
  or the footer when it fits) returns once to the line you left. Following more threads keeps that first line.
  Choosing a different file, change or Find match, reloading or leaving the comparison clears it. _since v0.26.0_
- **F-reader-14** **Find in loaded changes** matches literal text, ignoring case, in loaded code, including folded
  files, but skips headers and review comments: "Match 3 of 41", up to 1,000 matches. Revealing a match unfolds
  its file, keeps its Viewed mark and fetches nothing. _since v0.23.0_
- **F-reader-15** A PR in a stack or a branch tree has a bar with its layer ("Stack #S · Layer 2 of 4" or "Branch
  tree") and **Previous layer** / **Next layer** (or **Parent** / **Child**), built from the PRs the board has
  loaded. _since v0.23.0_
- **F-reader-16** The reader keeps your place after you move, pick a thread or tick Viewed (opening and looking
  saves nothing): up to 32 PRs per account, for 30 days, in `$XDG_STATE_HOME/prmarmot/` (default
  `~/.local/state/prmarmot/`). It holds paths, line numbers, commit ids and Viewed marks, never code, comment text,
  titles or URLs. **Resume** returns to the same line only when the commits prove it, and otherwise says where it
  went ("This pull request changed since you stopped.", "Your line is no longer in the diff. Showing a nearby
  change in …"). `Shift+D` (View → **Continue Last Read**, _since v0.24.0_) continues the last place. View → **Recent reads** and the header's **Continue #N** list
  your places; **Forget this place** and **Clear reading history for this account…** remove them. A merged or
  closed PR leaves both lists once confirmed, after you leave if you're reading it. Viewed marks stay until their
  normal expiry. GitHub checks remaining places in one batch after launch and at most hourly. _since v0.28.0_
  **Disconnect…** in Settings (F-auth-7) and `prmarmot-cli auth logout` (F-cli-13) remove the account's places and
  Viewed marks at once. _since v0.30.0_
  The submenu is now **Forget reading position and viewed marks**,
  in **More**, beside **Continue #N** and in View → **Recent reads** alike. In **More** and beside **Continue #N**
  each row still reads `owner/repo #N`, and its tooltip and spoken name say "Clear the saved reading position and
  viewed marks for owner/repo#N on this computer." _since v0.25.0_
  Inside a long deletion, **Resume** keeps the removed line you were reading instead of jumping back to the
  last unchanged line above it. _since v0.26.0_
- **F-reader-17** Settings → **Reading changes** → **Diff colours** colours only the reader: **Use app colours**
  (default), **Review**, **Blue/orange** (added in blue, removed in orange, for red–green colour vision), or your own
  scheme, `reader_colors` = `app` | `review` | `blue-orange` | `user:<file name>`. A scheme is a JSON file in
  `~/.config/prmarmot/themes/diffs/` (**Open schemes folder** creates it; up to 32 files of 64 KB) with a `name`, a
  `light` and/or `dark` variant, an optional `inherits` (`review` or `blue-orange`), a `palette` for `$name`
  references, line and word fills, and syntax colours by highlight name with `color`, `font_style` and
  `font_weight`. Colours below 4.5:1 are adjusted on screen, never in the file; problems are listed under the
  picker, and a scheme named like a built-in choice is not loaded. The preview shows the choice before **Save**;
  **Cancel** restores the previous one. _since v0.23.0_
- **F-reader-18** When files wait behind **Load file**, the footer offers **Load remaining files (N)** beside its "519
  of 571 files shown"; in a narrow window the count opens **Files**, which offers it at the top. N is what fits now
  in the reader's 8 MB / 100,000-line allowance, in diff order (its tooltip says the limit), and one click loads
  them: a file that no longer fits is skipped for later, smaller ones, the line at the top stays at the top, and
  Viewed or folded files stay folded. It says the outcome ("Loaded 8 files. 3 can only be opened in the
  browser."), fetches nothing, and is gone when nothing more fits. _since v0.23.0_
- **F-reader-19** **View → Open PR…** (`⌘O` / `Ctrl+O`), from the board or the reader, opens one pull request by
  link or reference: a link on the signed-in GitHub host (a `/files` link or one with a fragment too),
  `owner/repo#123`, or `#123` when one repository is named (the board's single repository, or the PR on screen).
  Search offers the same as **Open a PR by link or number…**, prefilled when what you typed is already one PR, and
  the reader's **More** has it beside **Recent reads**. **Open** stays off until the text is one PR on this host,
  with the reason under the field; the PR is read once, by name ("Loading owner/repo#123…"), and opens without
  changing the board, its repository or its refresh. When it can't be read the sheet says so and offers **Edit
  link**, **Check sign-in**, **Open in browser** (and **Try again** after a timeout); nothing else changes. A
  closed or merged PR says **Closed** or **Merged** beside its name, and **Back to board** returns where the first
  reader came from. Nothing reads the clipboard. GitHub only. _since v0.23.0_
- **F-reader-20** Details shows the pull request's title exactly as written and, under the Note, the start of its
  description: the first paragraph, list or code block (a leading heading skipped; a leading folded block shows its
  summary, and a leading picture reads "Image: " and its description, or "Image attachment" without one), up to 4
  lines beside the table and 2 below it, with **Read overview**. The description is asked for when the selection
  rests for 400 ms with Details open and one row selected, or at once when Details or the overview opens: one
  request at a time, at most 20 a minute, nothing while arrowing through rows or with Details closed. A rate-limited
  answer stops every description request until GitHub's reset (one to fifteen minutes): Details and the overview
  say "GitHub rate limited — try again in 4m" with **Try again** and **Open on GitHub**, and nothing is asked
  again by itself; a selection that rests meanwhile is read at the reset. Each answer is kept in memory (64
  descriptions, 8 MB, a body cut at 256 KB with a note) until the pull request is edited. Until it comes the line
  says "Loading description…"; a failure says "Couldn't load description." with **Try again** and **Open on
  GitHub**, is never kept as an empty description, and is not asked again by itself. **Read overview** opens the
  pull request's page in the same window: **Back to board**, its title, state and author, the Note, **Read
  changes** / **Continue reading** and **Read threads**, a folded **PR facts**, and the whole description in a
  660-pixel column, its pictures drawn as F-reader-27 says. **Jump to conversation** beside the actions goes down
  to it (F-reader-22). **Back to board** (or Esc) returns to the same row, filters and scroll. On the board, `i`
  or View → **Read Selected PR's Overview** opens it for the one selected row, Details open or not, and Back
  leaves Details as it was. When a refresh shows the pull request changed, the description on screen is asked for
  again; while that answer is slow the line says "Updating description…" after a second, and if it fails the last
  loaded version stays under "Couldn’t refresh the description. Showing the last loaded version." with **Try
  again**. Details' preview keeps the same line. GitHub only. _since v0.25.0_
- **F-reader-21** Comments and descriptions read more of what people write in them, in the reader's thread cards,
  Details' preview and the overview. HTML comments, such as a template's hints, are not shown. Raw HTML reads for
  what it means where the reader has it (`<br>` a line break, `<b>` bold, `<i>` italic, `<code>` and `<kbd>` code,
  `<a href>` a link), and other tags are left out with their text kept; no attribute but a link's address is ever
  used. A bare web address is a link, showing the address it opens. Task lists show an empty or a ticked box,
  read-only, standing where the bullet would be; a numbered task keeps its number. An item indented under another
  sits inside it as a nested list. Superscripts and subscripts read in line as `^` and `_` (2^10, H_2O), a raised
  footnote mark stays on its word (rows*), and small print set that way reads as its plain words. Alerts (`> [!NOTE]`, Tip, Important, Warning, Caution) name their kind over the quote. `<details>`
  folds under its summary, closed until clicked. Tables draw as a grid with their header and alignment, a long
  cell wrapping in its column; past 50 rows or 12 columns a line says how many more there are. Images load only in
  the overview (F-reader-27); elsewhere they read as their words. _since v0.25.0_
- **F-reader-22** The overview shows the pull request's conversation under its description: comments and review
  summaries, oldest to newest, as cards with the time, the author, a review's decision ("approved", "changes
  requested", "commented", "dismissed") with its coloured dot, "edited" when the text was changed, and the text as
  rich Markdown (F-reader-21). Pending reviews and reviews with neither a decision nor words are left out. A bot's
  post, a post by a login `agent_authors` in config.toml names (F-search-9), and a comment hidden on GitHub start
  folded as one line. A hidden comment's line says who and why it was hidden ("hidden on GitHub" when GitHub gives
  no reason) and none of its words; a bot's line also carries its first words, unless GitHub hid it too. A click
  or Enter opens it, and nothing in it is loaded until it opens. A review's decision and a person's reply are
  never folded. The newest 30 entries come first; **Load earlier**, at the right of the heading, reads the 30
  before them. While it reads it says "Loading earlier…", and the heading stays where it was on screen. A review
  with comments on lines offers **View inline thread**, which opens Read changes at that review's thread. When that
  thread isn't among the threads read, it opens where Read threads would and says "That review’s thread isn’t among
  the threads loaded here." The conversation says "Loading conversation…", "No comments yet.", "Couldn’t load the
  conversation." or "Couldn’t load earlier comments." (each failure with **Try again**, keeping what was read). It
  says "Earlier entries aren’t shown here." when the bound stops Load earlier, and "Conversation history may be
  incomplete." when GitHub didn't say. **Open conversation on GitHub** sits under the list, and "Deleted user" or
  "Author unavailable" stands for a missing author. It costs one request when the overview opens and one per **Load
  earlier** or **Try again**. After a refresh that changed the pull request, the conversation on screen is asked for
  once more: that request counts toward the description's 20 a minute and waits out the same rate-limit pause.
  Nothing is asked for a row that is only selected. Kept in memory: 4 conversations, 10 pages each, 8 MB in all, a
  post cut at 256 KB. A page GitHub finds too large is asked again as 10 entries. Nothing in it can be acted on; it
  is read-only like the rest. GitHub only. _since v0.25.0_
  - When **Load earlier** or **Try again** brings entries in, VoiceOver isn't told; the keyboard moves to the first
    new entry (or to **Try again** when a page fails), but nothing is announced.
  - At most the newest 300 entries (30 a page, 10 pages), fewer once 8 MB is held; past that, "Earlier entries
    aren’t shown here." and GitHub has the rest.
  - On a page too short to scroll it to the top, **Jump to conversation** leaves the conversation in view lower
    down.
  - **View inline thread** finds the thread only among the threads Read changes has read.
- **F-reader-23** A folder in **Files** marks its files at once: right-click it, use its **⋯** button or
  `Shift+F10`, and choose "Mark 2 files as viewed" or "Mark 1 file as unviewed"; `v` on a folder marks the rest
  viewed, or all unviewed when every file is. Under a filter only the files it shows are marked, and the command
  says so ("Mark 3 matching files as viewed"). The footer reports the change with **Undo**; nothing above
  it moves. A closed folder shows a mark for none, some or all of its files viewed and
  "3 files · 1 viewed" (where room is short, "3 files", then no count, before its name is cut). Marks stay on this
  computer, for up to 1,000 files per PR. _since v0.25.0_
  Marking a folder viewed closes it in the current list without moving the code. **Undo** reopens a folder
  the mark closed unless you changed it by hand. Ticking the last file also closes its immediate folder if
  every file inside is known to be viewed and you haven't reopened it yourself. If `v` in **Files** closed
  the folder this way, pressing `v` again before another command undoes only the last tick and returns
  the cursor to that file. _since v0.28.0_
- **F-reader-24** Review progress shows "2/6 viewed" with a thin bar when it fits.
  The total includes binary and unavailable files. A file changed since you viewed it no longer counts as viewed.
  Filtering the tree or loading deferred files doesn't change the count. An incomplete list shows "2 viewed among
  40 loaded" without a bar. _since v0.25.0_ Viewing the last file replaces the bar with a circled check and
  "All 6 files viewed". This leaves open threads and **Done reading** alone. _since v0.27.0_
  Progress appears once, beside **Files** and **Threads** in the file list, the picker or the buttons that open
  it (beside **Threads** alone for one file). The footer no longer repeats it. _since v0.28.0_
- **F-reader-25** **Files** follows the code as you scroll: a closed folder holding the file you are reading opens,
  and closes again once you read past it; folders you opened or closed yourself stay as you left them, and one you
  closed while reading inside it shows "Reading". While the pointer or a menu is on the tree, or your last click or
  key went to it, it waits, then catches up once; scrolling the code catches it up at once. When a filter hides the
  file being read, Files says "Current file hidden by filter" with **Clear filters**. _since v0.25.0_
- **F-reader-26** **Done reading**, in **More** at any width and on the menu of a board row with a saved place,
  returns to the board and takes the pull request out of **Continue**
  and **Recent reads**, at any progress and without asking. The board says "Removed #128 from Continue and Recent
  reads." ("Removed demo-labs/atlas#128 …" when it shows all repositories) with **Undo**, which puts it back where
  it was without opening it. Its Viewed marks are kept, and opening it again starts at the first file. Nothing is
  sent to GitHub. _since v0.25.0_ **Done reading** sits beside **Back** in the toolbar at every width. The button
  highlights when all files are loaded and viewed on a verified comparison with no known newer revision.
  Its tooltip and **More** explain which marks you keep. _since v0.28.0_
- **F-reader-27** The overview and the reader's Description sheet show pictures. GitHub uploads and repository images load by
  themselves once they are near the part of the page being read (never inside a folded section until it opens), each
  at most 660 × 360 points and never enlarged or cropped. Pictures of one paragraph sit side by side when they fit and
  otherwise wrap in their order; pictures in separate paragraphs stack. A tall, narrow picture has its words and
  **Open on GitHub** beside it. A click, or Return or Space once Tab reaches it, opens a picture on GitHub, or opens
  the link the author put around it. A picture from any other site asks first with **Load image from** its site and
  says what loading it tells that site; the answer holds for that picture until the overview or sheet closes and is never
  saved. A GIF shows its first frame. An SVG says "SVG preview unavailable" with **Open on GitHub**. A picture over 10
  MB, over 24 megapixels or over 12,000 pixels on a side says "Image too large to preview". A private repository's
  uploads load as F-reader-28 says. A failure that may pass offers **Try again** and is otherwise asked again only
  when the board refreshes. While a picture loads its place is kept, and one that takes its size above the part being
  read does not move the page. Comments in the diff and Details' preview keep images as words. GitHub only. _since v0.25.0_ The overview's
  comments and review summaries show their pictures and videos the same way; one page draws at most 80, the first
  down the page, and the rest read as their words. _unreleased_
- **F-reader-28** A private repository's uploads show in the overview and the Description sheet too. GitHub gives them only to a
  signed-in browser, so when an upload's own address is refused, PR Marmot asks GitHub once for the description as
  GitHub draws it (one request, 1 point) and loads each upload through the short-lived address that answer names; a
  public repository's pictures load by their own addresses and send no such request, unless one of its uploads was
  deleted (that costs one such request per visit, two if GitHub still names an address for it that it then refuses,
  and the upload says "Couldn't load image" with **Open on GitHub**). The addresses are kept in memory only and
  dropped when the overview or sheet closes. PR Marmot sends no GitHub sign-in token, cookie or referrer to the picture's host. An
  address is used only while it lasts (five minutes): a picture that has to be fetched after that (shown for the first
  time, in a folded section just opened, or scrolled back to after it was let go), or one whose address is refused,
  asks GitHub once more. Once all pictures are visible, no timer or board refresh asks for another address.
  While GitHub is asked the picture says "Loading image…"; if the
  request fails it says "Couldn't load image" with **Try again**, and only that or opening the description again asks
  once more. A file GitHub cannot draw as a picture or video says "Couldn't load image" with **Open on GitHub**
  when written as a picture. A private repository's own files (not uploads) still say "Couldn't load image".
  GitHub only. _since v0.25.0_ Uploads in the overview's comments and review summaries load the same way: one request
  (1 point) reads up to 30 of them together, at most 12 such requests a visit. _unreleased_
- **F-reader-29** While reading changes, press `i` or choose **Description** (under **More** in a narrow window)
  to read the current PR's description over the diff. It scrolls separately and stays open until you press `i`
  again, press `Esc`, click **Done** or click outside. The reader keeps your place and selection. The sheet shares
  the description with Details and the overview and never asks for comments. _since v0.26.0_
  The sheet shows pictures as in F-reader-27 and F-reader-28. Reopening it on the same diff reuses GitHub pictures
  still in memory. Pictures from other sites ask again. With a video open (F-reader-31), `Esc` closes the player
  first. Press `i` to close both at once. _since v0.28.0_
- **F-reader-30** When a GitHub upload comes into view in the overview or Description sheet, PR Marmot checks for video
  details. A video shows its format, duration and size when known, with **Open on GitHub**. A link on its own or
  alone in a table cell can become a video row. Other links stay links. A row that changes above you keeps your
  place unless you're scrolling or dragging. GitHub only. _since v0.28.0_
- **F-reader-31** On an Apple-silicon Mac, **Play** downloads an MP4 or MOV up to 100 MiB and starts it muted in
  the overview or Description sheet. The player fits the recording, including portrait videos, without cropping it.
  When available, the first frame appears behind **Play**. PR Marmot allows up to five seconds and 1 MiB
  per preview, with 4 MiB for the whole page. A missing frame leaves Play available.
  The whole area above the caption is one Play button. The player replaces
  it in place. A video in a table plays below it and the cell offers **Close player**. A notice below the overview toolbar or
  above the sheet footer explains that playing a video saves a temporary copy, even for private uploads.
  **Close**, `Esc` or leaving the description removes the copy. Scrolling the video out of view or
  switching windows pauses it until you resume. Only one video plays per window.
  WebM and larger files keep **Open on GitHub** instead of **Play**.
  GitHub only. _since v0.28.0_
- **F-reader-32** Click the PR reference in the reader toolbar to copy its URL, or either branch to copy its
  full name. Right-click the reference or press `Shift+F10` for the URL, number (`#128`), full reference
  (`demo-labs/atlas#128`) and any branch names that don't fit in the toolbar. _since v0.28.0_
- **F-reader-33** Follow a GitHub PR or Files link in a description or comment, then use **Back** to return
  to the previous read. **Done reading** finishes only the linked PR and returns to the same place.
  Comment, commit and check links stay in the browser. On macOS, other apps can open a PR with
  [`prmarmot://`](docs/pr-links.md). _since v0.28.0_
- **F-reader-34** **Find** in the overview (⌘F or Ctrl+F) searches the description and loaded conversation.
  Enter and Shift+Enter move between matches, opening folded bot posts and details as needed. Comments
  hidden by GitHub stay out of results until you open them. Esc leaves the current passage open.
  **Load earlier** adds older comments to the search without changing the selected match. _since v0.29.0_
- **F-reader-35** **Load unchanged lines** in a shown file's header (or `e` with the code focused, for the current file)
  reads that file once at the pull request's latest commit. Rows then fold the unchanged lines above, below and
  between its changes: an arrow opens 20 more at a time, and the row's count opens the whole gap. Threads stay on
  their lines, Find also searches the folded lines and opens the one it finds, and Viewed marks and review progress
  don't change. The lines count against the reader's limit, and a file that would pass it is refused before anything
  is read. A file over 2,000 lines once they are in is shown without colours, as the header says. If the read fails,
  the header says why and offers **Try again**. At most 16 files keep their unchanged lines at once; opening a
  seventeenth puts the oldest back to its changes. GitHub only. _since v0.31.0_

## Platform notes

- **F-platform-1** Prebuilt, signed releases are for Apple-silicon Macs. Intel Macs and Linux build from source.
  There is no Windows build. _since v0.6.0_
- **F-platform-2** Linux needs a working Vulkan stack plus fontconfig, xkbcommon, and X11 or Wayland libraries.
  _since v0.1.0 · Linux_
- **F-platform-3** Shortcuts use `⌘` on macOS and `Ctrl` on Linux. _since v0.1.0_
- **F-platform-4** On macOS, the section list and table copy as rich text with a plain-text fallback. On Linux they
  copy as plain text. _since v0.6.0_
- **F-platform-5** On macOS, the system permission prompt appears only after you click **Enable notifications…** in
  the footer and confirm in its dialog. Until permission is granted, nothing is sent and nothing prompts. On Linux
  notifications go to the desktop notification service directly, with no permission step. _since v0.6.0_
- **F-platform-6** The Dock badge exists only on macOS. On Linux an available update opens the release page.
  _since v0.6.0_ The macOS-only Homebrew upgrade helper is gone; a Homebrew install is shown the command
  instead (F-install-6). _since v0.21.0_
- **F-platform-7** A stored token uses the login keychain on macOS and a `0600` file on Linux (F-auth-6).
  _since v0.9.0_
- **F-platform-8** If the app ever panics, it writes one line to `$XDG_STATE_HOME/prmarmot/panics.log`
  (default `~/.local/state/prmarmot/panics.log`): the time, the version, the thread, and the source location, never
  the panic's message, since that can carry a PR title or an error body. The file stays under 64 KiB; the oldest
  lines go first. A Dock-launched app has no terminal, so without this a panic leaves no trace. _since v0.15.1_

## Not in the app, by design

- No AI and no summaries.
- Read-only: PR Marmot opens PRs and issues in the browser, copies links, and shows a PR's changes (F-reader-1). It
  never merges, assigns reviewers, comments, submits or dismisses reviews, or changes anything on GitHub.
- No Windows build.
- No PR Marmot account and no server between you and GitHub, and the app sends no telemetry.
- No custom key bindings and no custom shell actions.

## Planned

What comes next, and in what order, is in [ROADMAP.md](ROADMAP.md), under "Next features". It isn't repeated here,
so the two can't disagree.
