#!/usr/bin/env python3
"""Run a client against a loopback-only, handwritten GitLab board.

Example: scripts/gitlab-mock.py --run cli -- review --repo group:forge/tools --json
"""
import argparse
import copy
import json
import os
import re
import subprocess
import sys
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REQUESTED = json.loads((ROOT / "core/tests/fixtures/gitlab.json").read_text())
PROJECT = REQUESTED["project"]["fullPath"]
VIEWER = "lee"


def unreviewed(iid, author, title):
    row = copy.deepcopy(REQUESTED)
    row.update(id=f"gid://gitlab/MergeRequest/{100 + iid}", iid=str(iid),
               webUrl=f"https://gitlab.example.test/{PROJECT}/-/merge_requests/{iid}",
               title=title, author={"username": author, "bot": False},
               detailedMergeStatus="UNCHECKED", approved=False, approvalsLeft=1,
               sourceBranch=f"change/{iid}", targetBranch="main", stack=[],
               resolvableDiscussionsCount=0, resolvedDiscussionsCount=0, headPipeline=None)
    for key in ("approvedBy", "reviewers", "changeRequesters"):
        row[key] = {"nodes": []}
    return row


REVIEWED = unreviewed(10, "ash", "Document review states")
REVIEWED["detailedMergeStatus"] = "NOT_APPROVED"
REVIEWED["reviewers"]["nodes"].append({"username": VIEWER, "bot": False,
                                     "mergeRequestInteraction": {"reviewState": "REVIEWED", "updatedAt": "2026-02-02T10:00:00Z"}})
CLEAR = unreviewed(9, "kit", "Add export tests")
CLEAR.update(detailedMergeStatus="MERGEABLE", approved=True, approvalsLeft=0, approvalsRequired=0)
ROWS = [REQUESTED, unreviewed(8, VIEWER, "Simplify release checks"),
        CLEAR, REVIEWED]


def answer(op, variables, authenticated):
    meta = {"enterprise": True, "version": "19.3.0"} if authenticated else None
    if op in ("Viewer", "Version"):
        return {"metadata": meta, "currentUser": {"username": VIEWER} if authenticated else None}
    if op in ("Size", "Resolve"):
        project = None
        if variables.get("path") == PROJECT:
            if op == "Size":
                iids = {v for k, v in variables.items() if k.startswith("iid")}
                project = {"mergeRequests": {"nodes": [
                    {"id": r["id"], "diffStatsSummary": {"additions": 17, "deletions": 3, "fileCount": 2}}
                    for r in ROWS if r["iid"] in iids]}}
            else:
                project = {"mergeRequest": next(({"id": r["id"]} for r in ROWS
                                                 if r["iid"] == variables.get("iid")), None)}
        return {"project": project}
    if op in ("Turns", "Tracked", "Status"):
        by_id = {r["id"]: r for r in ROWS}
        return {f"mr{k[2:]}": (dict(by_id[v], notes={"nodes": []}) if v in by_id else None)
                for k, v in variables.items() if k.startswith("id")}
    if op not in ("AllOpen", "Authored", "Requested", "Available"):
        raise ValueError(f"No fixture for Gitlab{op}")
    if op != "AllOpen" and not authenticated:
        return {"scope": None}
    path = variables.get("path")
    if path is not None and path != PROJECT and not PROJECT.startswith(path + "/"):
        return {"scope": None}
    rows = ROWS
    if op == "Authored":
        rows = [r for r in rows if r["author"]["username"] == VIEWER]
    elif op == "Requested":
        rows = [r for r in rows if any(u["username"] == VIEWER for u in r["reviewers"]["nodes"])]
    elif op == "Available":
        rows = [r for r in rows if not r["draft"] and r["author"]["username"] != VIEWER and not r["reviewers"]["nodes"]]
    if "author" in variables:
        rows = [r for r in rows if r["author"]["username"] == variables["author"]]
    labels = {v for k, v in variables.items() if k.startswith("label")}
    rows = [r for r in rows if labels <= {n["title"] for n in r["labels"]["nodes"]}]
    return {"scope": {"prs": {"count": len(rows), "nodes": rows,
                              "pageInfo": {"hasNextPage": False, "endCursor": None}}}}


class GraphQL(BaseHTTPRequestHandler):
    def do_POST(self):
        if self.path.rstrip("/") != "/api/graphql":
            return self.send_error(404)
        auth = self.headers.get("Authorization")
        if auth not in (None, "Bearer fixture-only"):
            return self.send_error(401)
        try:
            n = int(self.headers.get("Content-Length", "0"))
            if not 0 < n <= 65536:
                return self.send_error(413)
            request = json.loads(self.rfile.read(n))
            op = re.match(r"\s*query\s+Gitlab(\w+)", request["query"])
            if not op:
                raise ValueError("Expected a named GitLab board query")
            body = {"data": answer(op[1], request.get("variables", {}), auth is not None)}
        except (ValueError, KeyError, TypeError) as err:
            body = {"errors": [{"message": str(err)}]}
        data = json.dumps(body).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("RateLimit-Limit", "100")
        self.send_header("RateLimit-Remaining", "87")
        self.send_header("RateLimit-Reset", str((int(time.time()) // 60 + 1) * 60))
        self.send_header("RateLimit-Policy", "100;w=60")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--run", required=True, metavar="app|cli|BINARY",
                        help="debug app, debug CLI, or the path to a built client")
    parser.add_argument("args", nargs=argparse.REMAINDER, help="client arguments after --")
    options = parser.parse_args()
    binary = {"app": ROOT / "target/debug/prmarmot", "cli": ROOT / "target/debug/prmarmot-cli"}.get(
        options.run, Path(options.run).resolve())
    if not binary.is_file():
        parser.error("Build first: cargo build -p prmarmot -p prmarmot-cli")
    args = options.args[1:] if options.args[:1] == ["--"] else options.args
    with ThreadingHTTPServer(("127.0.0.1", 0), GraphQL) as server, tempfile.TemporaryDirectory() as tmp:
        config = Path(tmp) / "prmarmot"
        config.mkdir()
        (config / "config.toml").write_text(f'''repo = "{PROJECT}"
scope = "repo"
automatic_update_checks = false
[auth]
provider = "gitlab"
host = "127.0.0.1:{server.server_port}"
mode = "token"
store = "file"
''')
        env = {k: v for k, v in os.environ.items() if not k.startswith(("PRMARMOT_", "GITLAB_", "GH_", "GITHUB_"))}
        env.update(XDG_CONFIG_HOME=tmp, XDG_STATE_HOME=str(Path(tmp) / "state"), PRMARMOT_GITLAB_TOKEN="fixture-only")
        threading.Thread(target=server.serve_forever, daemon=True).start()
        child = subprocess.Popen([str(binary), *args], env=env)
        print(f"GitLab fixture: PID {child.pid}, isolated config/state in {tmp}", file=sys.stderr, flush=True)
        try:
            return child.wait()
        except KeyboardInterrupt:
            child.terminate()
            return child.wait()
        finally:
            server.shutdown()


if __name__ == "__main__":
    sys.exit(main())
