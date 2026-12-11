#!/usr/bin/env python3
"""Write the fictional reader fixtures beside this script.

demo-labs/atlas#128 does not exist. Every file text, name, commit ID and
comment below was written by hand for PR Marmot's screenshots; nothing was
copied from a real repository, person or pull request. Run it again after
changing a text, then redraw (see README.md, "Reproduce the screenshots"):

    python3 scripts/demo/reader/make-atlas.py

It writes atlas-128/ (six files), atlas-128-kept/ (the same plus two
lock files the reader holds back) and atlas-128-markdown/ (the same
files, its thread written in the Markdown and HTML comments use, for the
comment renderer's scenes), each with pull.json, compare.diff,
threads.json and viewed.json, which scripts/demo/gh answers from. The
scenes are src/shots/reader_scenes.rs. Comment times show in the local
zone; the README's pictures are drawn with TZ=UTC.
"""
import json, os, copy

OUT = os.path.dirname(os.path.abspath(__file__))

def files():
    f = []
    f.append(("docs/turns.md", "new", None, """# Whose turn is it?

A pull request is on someone's turn: the author's, a reviewer's, or nobody's
while it is a draft. The board groups rows by that turn.
"""))
    f.append(("lib/atlas/board.ex", "mod",
"""defmodule Atlas.Board do
  @moduledoc "Groups pull requests by whose turn it is."
  alias Atlas.Pull

  def group(pulls) when is_list(pulls) do
    Enum.group_by(pulls, &turn/1)
  end

  defp turn(%Pull{draft: true}), do: :draft
  defp turn(%Pull{}), do: :action
end
""",
"""defmodule Atlas.Board do
  @moduledoc "Groups pull requests by whose turn it is."
  alias Atlas.{Pull, Review}

  @spec group([Pull.t()]) :: %{atom() => [Pull.t()]}
  def group(pulls) when is_list(pulls) do
    pulls
    |> Enum.reject(&Pull.closed?/1)
    |> Enum.group_by(&turn/1)
  end

  # A draft is nobody's turn yet.
  defp turn(%Pull{draft: true}), do: :draft

  defp turn(%Pull{reviews: reviews}) do
    if Review.pending?(reviews), do: :await, else: :action
  end
end
"""))
    f.append(("src/board/group.rs", "mod",
"""use crate::pull::Pull;

pub fn group(pulls: &[Pull]) -> Vec<(Turn, Vec<&Pull>)> {
    let mut out = Vec::new();
    for pull in pulls {
        out.push((turn(pull), vec![pull]));
    }
    out
}
""",
"""use std::collections::BTreeMap;

use crate::pull::Pull;
use crate::turns::{turn, Turn};

/// Rows grouped by whose turn it is, in the board's section order.
pub fn group(pulls: &[Pull]) -> BTreeMap<Turn, Vec<&Pull>> {
    let mut out: BTreeMap<Turn, Vec<&Pull>> = BTreeMap::new();
    for pull in pulls.iter().filter(|pull| !pull.closed) {
        out.entry(turn(pull)).or_default().push(pull);
    }
    out
}
"""))
    f.append(("src/lib.rs", "mod",
"""pub mod board;
pub mod pull;
""",
"""pub mod board;
pub mod pull;
pub mod turns;
"""))
    f.append(("src/turns.rs", "new", None,
"""use crate::pull::{Pull, ReviewState};

/// Whose move a pull request is waiting for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Turn {
    /// Someone asked you to review, or a review asked you for changes.
    Action,
    /// You are waiting on a reviewer or on CI.
    Await,
    /// A draft is nobody's turn yet.
    Draft,
}

pub fn turn(pull: &Pull) -> Turn {
    if pull.draft {
        return Turn::Draft;
    }
    let pending = pull
        .reviews
        .iter()
        .filter(|review| review.state == ReviewState::Requested)
        .count();
    if pending > 0 || pull.checks_running {
        Turn::Await
    } else {
        Turn::Action
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_draft_is_nobodys_turn() {
        let pull = Pull { draft: true, ..Pull::default() };
        assert_eq!(turn(&pull), Turn::Draft);
    }
}
"""))
    f.append(("web/src/board.ts", "mod",
"""export interface Pull {
  number: number;
  title: string;
}
""",
"""export interface Pull {
  number: number;
  title: string;
  draft: boolean;
}

// A draft is nobody's turn yet.
export function turn(pull: Pull, pending: number): "draft" | "await" | "action" {
  if (pull.draft) return "draft";
  return pending > 0 ? "await" : "action";
}

export const STALE_DAYS = 14;
"""))
    return f

def diff_for(path, kind, old, new, idx):
    nl = new.splitlines()
    if kind == "new":
        h = f"diff --git a/{path} b/{path}\nnew file mode 100644\nindex 0000000..{idx:07x}\n--- /dev/null\n+++ b/{path}\n@@ -0,0 +1,{len(nl)} @@\n"
        return h + "".join("+" + l + "\n" for l in nl)
    ol = old.splitlines()
    # whole-file hunk: old lines removed, new lines added, with shared prefix kept as context
    i = 0
    while i < min(len(ol), len(nl)) and ol[i] == nl[i]:
        i += 1
    body = "".join(" " + l + "\n" for l in ol[:i])
    body += "".join("-" + l + "\n" for l in ol[i:])
    body += "".join("+" + l + "\n" for l in nl[i:])
    return f"diff --git a/{path} b/{path}\nindex {idx:07x}..{idx+1:07x} 100644\n--- a/{path}\n+++ b/{path}\n@@ -1,{len(ol)} +1,{len(nl)} @@\n" + body

def lockfile(path, n, idx):
    h = f"diff --git a/{path} b/{path}\nindex {idx:07x}..{idx+1:07x} 100644\n--- a/{path}\n+++ b/{path}\n@@ -1,{n} +1,{n} @@\n"
    return h + "".join(f"-dep-{i}@1.0.0:\n" for i in range(n)) + "".join(f"+dep-{i}@1.1.0:\n" for i in range(n))


# Hand-written: only the fields the reader and the fake gh read.
pull = {
    "number": 128,
    "node_id": "PR_demoAtlas128",
    "title": "Group the board by whose turn it is",
    "body": "Adds Turn and groups rows by it.",
    "html_url": "https://github.com/demo-labs/atlas/pull/128",
    "state": "open",
    "draft": False,
    "merged": False,
    "merged_at": None,
    "closed_at": None,
    "user": {"login": "sam"},
    "head": {"ref": "board/turns", "label": "demo-labs:board/turns",
             "sha": "4d3b2a1c0f9e8d7c6b5a49382716051f2e3d4c5b"},
    "base": {"ref": "main", "label": "demo-labs:main",
             "sha": "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678"},
}

fs = files()
diff = "".join(diff_for(p, k, o, n, 0x1110000 + 16 * i) for i, (p, k, o, n) in enumerate(fs))
threads = [{
    "id": "PRRT_turns", "path": "src/turns.rs", "diffSide": "RIGHT", "line": 23, "originalLine": 23,
    "diffHunk": "@@ -0,0 +1,23 @@\n+    if pending > 0 || pull.checks_running {",
    "comments": [
        {"id": "PRRC_turns_1", "author": "alex", "createdAt": "2026-12-09T10:12:00Z",
         "body": "Should running checks really make it the author's wait? A failed check is their move.",
         "url": "https://github.com/demo-labs/atlas/pull/128#discussion_r1"},
        {"id": "PRRC_turns_2", "author": "sam", "createdAt": "2026-12-09T10:40:00Z",
         "body": "Good point. Failed checks go to Action in the next commit; running ones stay here.",
         "url": "https://github.com/demo-labs/atlas/pull/128#discussion_r2"},
    ]}]
# The same thread, its comments written in what comment bodies use beyond
# plain words: a template's HTML comment, raw HTML (a super- and a
# subscript too), bare addresses, task lists (one nested under an
# ordered item), an alert, two images side by side, a table and a details
# block.
markdown_threads = copy.deepcopy(threads)
markdown_threads[0]["comments"] = [
    {"id": "PRRC_md_1", "author": "alex", "createdAt": "2026-12-09T10:12:00Z",
     "body": "<!-- Review template: say what you checked. -->\n"
             "Could the board read checks once? Press <kbd>Cmd</kbd>+<kbd>R</kbd> to "
             "refresh, and see <b>Turns</b> in https://docs.example/atlas/turns.<br>"
             "A running check is <i>still</i> the reviewer's wait.\n\n"
             "<p align=\"center\">\n<sub>Measured on 2<sup>10</sup> rows<sup>*</sup>, "
             "<a href=\"https://bench.example/run/7\">run 7</a>.</sub>\n</p>",
     "url": "https://github.com/demo-labs/atlas/pull/128#discussion_r1"},
    {"id": "PRRC_md_2", "author": "sam", "createdAt": "2026-12-09T10:40:00Z",
     "body": "Plan for the next commit:\n\n"
             "- [x] Failed checks go to Action\n"
             "- [ ] Running checks stay here\n"
             "- [ ] Note it in the guide (https://docs.example/atlas/turns#running)\n\n"
             "> [!NOTE]\n> Running checks keep the row in *Waiting* until they finish.\n\n"
             "In order:\n\n1. [x] Read checks once\n2. Release notes\n"
             "   - [ ] Mention the *Waiting* row\n   - [ ] Link the guide",
     "url": "https://github.com/demo-labs/atlas/pull/128#discussion_r2"},
    {"id": "PRRC_md_3", "author": "alex", "createdAt": "2026-12-09T11:05:00Z",
     "body": "Thanks, that settles it.\n\n"
             "![Board before](https://example.invalid/before.png) "
             "![Board after](https://example.invalid/after.png)\n\n"
             "| Check | State | Whose turn |\n|:--|:-:|--:|\n"
             "| `lint` | running | reviewer |\n| build | failed | **author** |\n"
             "| docs, built from the guide at https://docs.example/atlas/checks with "
             "every page checked for broken links | passed | nobody |\n\n"
             "<details>\n<summary>Why <b>running</b> checks wait</summary>\n\n"
             "A check that is still running has not failed yet, so the next move "
             "stays with the reviewer.\n\n- queued\n- in progress\n</details>",
     "url": "https://github.com/demo-labs/atlas/pull/128#discussion_r3"},
]
# Files GitHub reports as viewed by the reader's account.
viewed = ["docs/turns.md"]


def write(name, diff, nfiles, threads=threads):
    d = os.path.join(OUT, name)
    os.makedirs(d, exist_ok=True)
    p = copy.deepcopy(pull)
    p["changed_files"] = nfiles
    p["additions"] = diff.count("\n+")
    p["deletions"] = diff.count("\n-")
    with open(os.path.join(d, "pull.json"), "w") as f:
        json.dump(p, f, indent=1)
        f.write("\n")
    with open(os.path.join(d, "threads.json"), "w") as f:
        json.dump(threads, f, indent=1)
        f.write("\n")
    with open(os.path.join(d, "viewed.json"), "w") as f:
        json.dump(viewed, f)
        f.write("\n")
    with open(os.path.join(d, "compare.diff"), "w") as f:
        f.write(diff)


write("atlas-128", diff, len(fs))
kept = diff + lockfile("Cargo.lock", 60, 0x2220000) + lockfile("web/yarn.lock", 90, 0x2230000)
write("atlas-128-kept", kept, len(fs) + 2)
write("atlas-128-markdown", diff, len(fs), markdown_threads)
