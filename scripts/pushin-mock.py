#!/usr/bin/env python3
"""Local-only developer fixture server, shaped like live Pushin (2026-11-21).

What it copies from the real service: `head.sha` is null on every PR, so CI is
only found by asking `commits/<branch, slash as %2F>/status`, which answers
with the resolved `sha`; a branch no workflow ran on answers `pending` with no
statuses; rate-limit headers on every success; `Link` URLs naming
`https://pushin.eu/api/v1/...`, `rel="next"` until the last page, `rel="prev"`
after the first. Values are invented."""
import argparse
import copy
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, unquote, urlencode, urlsplit

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = json.loads((ROOT / "core/tests/fixtures/pushin.json").read_text())


def board(count):
    """Six independent scenarios, then repeated rows for bounded-paging tests."""
    rows, reviews, comments, statuses = [], {}, {}, {}
    titles = ["Keep the last board while refreshing", "Retry failed uploads",
              "Fix the keyboard selection", "Document the export format",
              "Explore saved views", "Tighten the response parser"]
    for number in range(1, count + 1):
        scenario = (number - 1) % 6
        pull = copy.deepcopy(FIXTURE["pull"])
        pull.update(id=100 + number, node_id=f"pull:{number}", number=number,
                    title=titles[scenario], draft=scenario == 4)
        sha = f"{number:040x}"
        # Live Pushin never fills head.sha; the status by branch resolves it.
        pull["head"] = {"ref": f"change/{number}", "sha": None}
        for field in ("url", "issue_url", "html_url"):
            pull[field] = pull[field].rsplit("/", 1)[0] + f"/{number}"
        if scenario in (2, 3):
            pull["user"] = copy.deepcopy(FIXTURE["review"]["user"])
        review = copy.deepcopy(FIXTURE["review"])
        review["commit_id"] = sha
        if scenario == 2:
            review.update(user=copy.deepcopy(FIXTURE["user"]), state="COMMENTED")
        if scenario == 5:
            review["state"] = "CHANGES_REQUESTED"
        reviews[number] = [] if scenario in (3, 4) else [review]
        comments[number] = []
        if scenario in (1, 2):
            root = copy.deepcopy(FIXTURE["comment"])
            comments[number] = [root]
            if scenario == 2:
                root["user"] = copy.deepcopy(FIXTURE["user"])
                reply = copy.deepcopy(FIXTURE["comment"])
                reply.update(id=302, in_reply_to_id=301, created_at="2026-11-21T10:00:00Z")
                comments[number].append(reply)
        if scenario == 3:
            # No workflow ran on this branch (a base other than main, live).
            status = copy.deepcopy(FIXTURE["status_none"])
            status["sha"] = sha
        else:
            status = copy.deepcopy(FIXTURE["status"])
            status.update(sha=sha, state="failure" if scenario == 1 else "success")
            status["statuses"][0]["state"] = status["state"]
        statuses[pull["head"]["ref"]] = statuses[sha] = status
        rows.append(pull)
    return rows, reviews, comments, statuses


class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        if self.headers.get("Authorization") != "Bearer fixture-only":
            return self.answer(401, {"message": "Use the disposable fixture-only token"})
        if self.server.fail_status:
            return self.answer(self.server.fail_status, {"message": "Deliberate test failure"})
        url = urlsplit(self.path)
        query = parse_qs(url.query)
        path = url.path.removeprefix("/api/v1/")
        rows, reviews, comments, statuses = self.server.board
        if path == "user":
            return self.answer(200, FIXTURE["user"])
        if path == "user/repos":
            result = []
        elif path == "user/orgs":
            result = [FIXTURE["organization"]]
        elif path == "orgs/demo-labs/repos":
            result = [FIXTURE["repository"]]
        elif path == "notifications":
            result = []
            for row in rows:
                if row["number"] % 6 == 3:
                    notice = copy.deepcopy(FIXTURE["notification"])
                    notice["subject"].update(url=row["url"], title=row["title"])
                    result.append(notice)
        elif path == "repos/demo-labs/atlas/pulls":
            result = rows
            if "creator" in query:
                result = [r for r in result if r["user"]["login"] == query["creator"][0]]
            if "labels" in query:
                labels = set(query["labels"][0].split(","))
                result = [r for r in result if labels <= {v["name"] for v in r["labels"]}]
            result = sorted(result, key=lambda r: (r["updated_at"], r["number"]), reverse=True)
        elif path.startswith("repos/demo-labs/atlas/commits/") and path.endswith("/status"):
            # Live: a branch is found only with its slash encoded; an
            # unencoded slash splits the path and answers 404.
            parts = path.split("/")
            head = unquote(parts[-2]) if len(parts) == 6 else None
            if head == "change/2" and self.server.ci_fail_status:
                return self.answer(self.server.ci_fail_status, {"message": "Fixture CI access failure"})
            status = statuses.get(head)
            return self.answer(200, status) if status else self.answer(404, {})
        elif path.startswith("repos/demo-labs/atlas/pulls/"):
            parts = path.split("/")
            try:
                number = int(parts[4])
            except ValueError:
                return self.answer(404, {})
            if number not in reviews:
                return self.answer(404, {})
            if len(parts) == 5:
                return self.answer(200, next(r for r in rows if r["number"] == number))
            if parts[5] not in ("reviews", "comments"):
                return self.answer(404, {})
            result = (reviews if parts[5] == "reviews" else comments)[number]
        else:
            return self.answer(404, {"message": "No fixture for this endpoint"})
        try:
            page = max(1, int(query.get("page", ["1"])[0]))
            size = min(100, max(1, int(query.get("per_page", ["30"])[0])))
        except ValueError:
            return self.answer(422, {})
        start = (page - 1) * size
        links = []
        for other, rel in ((page + 1, "next"), (page - 1, "prev")):
            if (rel == "next" and start + size < len(result)) or (rel == "prev" and page > 1):
                query.update(page=[str(other)], per_page=[str(size)])
                links.append(f'<https://pushin.eu{url.path}?{urlencode(query, doseq=True)}>; rel="{rel}"')
        self.answer(200, result[start:start + size], ", ".join(links) or None)

    def answer(self, status, value, link=None):
        self.server.requests += 1
        body = json.dumps(value).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.send_header("X-RateLimit-Limit", "5000")
        self.send_header("X-RateLimit-Remaining", str(max(0, 5000 - self.server.requests)))
        self.send_header("X-RateLimit-Reset", str(int(time.time()) + 3600))
        self.send_header("X-RateLimit-Used", str(min(5000, self.server.requests)))
        self.send_header("X-RateLimit-Resource", "core")
        if status == 429:
            self.send_header("Retry-After", "120")
        if link:
            self.send_header("Link", link)
        self.end_headers()
        self.wfile.write(body)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--port", type=int, default=0, help="default: a free loopback port")
    parser.add_argument("--rows", type=int, default=6, choices=range(1, 121), metavar="1..120")
    parser.add_argument("--fail-status", type=int, choices=(401, 403, 404, 429))
    parser.add_argument("--ci-fail-status", type=int, choices=(403, 404),
                        help="refuse only the status request for PR #2")
    parser.add_argument("--run", choices=("app", "cli"))
    parser.add_argument("--view", choices=("authored", "review", "all_open"), default="authored")
    parser.add_argument("args", nargs=argparse.REMAINDER, help="after --: app or CLI arguments")
    options = parser.parse_args()
    server = ThreadingHTTPServer(("127.0.0.1", options.port), Handler)
    server.requests = 0
    server.fail_status = options.fail_status
    server.ci_fail_status = options.ci_fail_status
    server.board = board(options.rows)
    print(f"Live-shaped fixtures at 127.0.0.1:{server.server_port}; no outbound requests", file=sys.stderr, flush=True)
    if not options.run:
        try:
            server.serve_forever()
        except KeyboardInterrupt:
            pass
        finally:
            server.server_close()
        return 0
    threading.Thread(target=server.serve_forever, daemon=True).start()
    binary = ROOT / "target/debug" / ("prmarmot" if options.run == "app" else "prmarmot-cli")
    if not binary.is_file():
        parser.error(f"Build first: cargo build -p prmarmot -p prmarmot-cli (missing {binary})")
    args = options.args[1:] if options.args[:1] == ["--"] else options.args
    env = {k: v for k, v in os.environ.items() if not k.startswith(("PRMARMOT_", "GH_", "GITHUB_"))}
    view = "all" if options.view == "all_open" else options.view
    with tempfile.TemporaryDirectory(prefix="prmarmot-pushin-") as temp:
        config = Path(temp) / "prmarmot"
        config.mkdir()
        (config / "config.toml").write_text(f'''repo = "demo-labs/atlas"
scope = "repo"
view = "{view}"
theme = "light"
refresh_secs = 300
automatic_update_checks = false
details_position = "right"
[auth]
provider = "pushin"
host = "127.0.0.1:{server.server_port}"
mode = "token"
store = "file"
[window]
width = 1440
height = 800
''')
        env.update(XDG_CONFIG_HOME=temp, XDG_STATE_HOME=str(Path(temp) / "state"),
                   PRMARMOT_PUSHIN_TOKEN="fixture-only")
        child = subprocess.Popen([str(binary), *args], env=env)
        print(f"Test process PID {child.pid}; isolated config/state at {temp}", file=sys.stderr, flush=True)
        try:
            return child.wait()
        except KeyboardInterrupt:
            child.terminate()
            return child.wait()
        finally:
            server.shutdown()
            server.server_close()
            print(f"Mock served {server.requests} HTTP requests", file=sys.stderr, flush=True)


if __name__ == "__main__":
    sys.exit(main())
