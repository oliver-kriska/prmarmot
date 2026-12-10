//! The reader's syntax colouring per language (Oliver, 2026-12-10): one
//! added file per language, Classic light and dark. Reads `pull.json`
//! from the reader fixture (`PRMARMOT_SHOTS_READER`) and writes its own
//! `compare.diff` beside the PNGs.

use std::path::{Path, PathBuf};

use super::{out_dir, reader, reader_fixture, Act, Reader};

/// A language's picture: its name in the PNG, the file and its code.
const FILES: &[(&str, &str, &str)] = &[
    (
        "elixir",
        "lib/atlas/board.ex",
        r#"defmodule Atlas.Board do
  @moduledoc "Groups pull requests by whose turn it is."
  alias Atlas.{Pull, Review}

  @spec group([Pull.t()]) :: %{atom() => [Pull.t()]}
  def group(pulls) when is_list(pulls) do
    Enum.group_by(pulls, &turn/1)
  end

  # A draft is nobody's turn yet.
  defp turn(%Pull{draft: true}), do: :draft
  defp turn(%Pull{reviews: reviews}), do: if(Review.pending?(reviews), do: :await, else: :action)
end
"#,
    ),
    (
        "typescript",
        "web/src/board.ts",
        r#"export interface Pull {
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
"#,
    ),
    (
        "python",
        "tools/stale.py",
        r#"from dataclasses import dataclass
from datetime import datetime, timedelta

STALE = timedelta(days=14)


@dataclass
class Pull:
    number: int
    updated: datetime
    draft: bool = False


def stale(pulls: list[Pull], now: datetime) -> list[int]:
    """Numbers of open pulls nobody touched for two weeks."""
    return [p.number for p in pulls if not p.draft and now - p.updated > STALE]  # oldest first
"#,
    ),
    (
        "go",
        "cmd/atlas/main.go",
        r#"package main

import (
	"fmt"
	"os"
	"time"
)

// Stale is how long a pull may wait before it is called stale.
const Stale = 14 * 24 * time.Hour

func main() {
	since := time.Since(time.Date(2026, 12, 1, 9, 0, 0, 0, time.UTC))
	if since > Stale {
		fmt.Fprintf(os.Stderr, "stale for %v\n", since.Round(time.Hour))
		os.Exit(1)
	}
}
"#,
    ),
    (
        "yaml",
        ".github/workflows/ci.yml",
        r#"name: ci
on:
  push:
    branches: [main]
  pull_request:

jobs:
  test:
    runs-on: macos-15
    timeout-minutes: 30 # a cold build takes ~4 min
    steps:
      - uses: actions/checkout@v4
      - name: Test
        run: cargo test --locked
        env:
          RUST_BACKTRACE: "1"
"#,
    ),
    (
        "sql",
        "db/migrations/0042_stale.sql",
        r#"-- Pulls nobody touched for two weeks.
CREATE INDEX IF NOT EXISTS pulls_updated_at ON pulls (updated_at);

SELECT p.number, p.title, MAX(r.submitted_at) AS last_review
FROM pulls AS p
LEFT JOIN reviews AS r ON r.pull_id = p.id
WHERE p.draft = FALSE
  AND p.updated_at < NOW() - INTERVAL '14 days'
GROUP BY p.number, p.title
ORDER BY last_review NULLS FIRST
LIMIT 50;
"#,
    ),
    (
        "swift",
        "ios/Atlas/Board.swift",
        r#"import Foundation

/// Whose turn a pull request is.
enum Turn: String, CaseIterable {
    case action, await, draft
}

struct Pull: Identifiable {
    let id: Int
    var title: String
    var draft = false
}

func turn(of pull: Pull, pending: Int) -> Turn {
    guard !pull.draft else { return .draft }
    return pending > 0 ? .await : .action // nobody else is asked
}
"#,
    ),
];

/// Stand-ins (Oliver, 2026-12-10): files without a grammar of their own,
/// drawn with a related one, light only. HEEx/EEx/LEEx as HTML was shot
/// and left out: `<%= for pull <- @pulls do %>` drew as a tag.
const STAND_INS: &[(&str, &str, &str)] = &[
    (
        "vue",
        "web/src/components/Row.vue",
        r#"<template>
  <!-- One pull request -->
  <div class="row" :class="{ draft: pull.draft }" @click="open(pull.number)">
    <span class="title">{{ pull.title }}</span>
    <span v-if="pull.draft" class="badge">Draft</span>
  </div>
</template>

<script setup lang="ts">
import { defineProps } from "vue";
const props = defineProps<{ pull: { number: number; title: string; draft: boolean } }>();
function open(n: number) { window.open(`/pull/${n}`); }
</script>

<style scoped>
.row { display: flex; gap: 8px; }
</style>
"#,
    ),
    (
        "xml",
        "pom.xml",
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!-- Build for the atlas service -->
<project xmlns="http://maven.apache.org/POM/4.0.0">
  <modelVersion>4.0.0</modelVersion>
  <groupId>dev.atlas</groupId>
  <artifactId>board</artifactId>
  <version>1.4.0</version>
  <dependencies>
    <dependency>
      <groupId>org.junit.jupiter</groupId>
      <artifactId>junit-jupiter</artifactId>
      <scope>test</scope>
    </dependency>
  </dependencies>
</project>
"#,
    ),
    (
        "plist",
        "ios/Atlas/Info.plist",
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key>
  <string>Atlas</string>
  <key>CFBundleVersion</key>
  <string>42</string>
  <key>UIRequiresFullScreen</key>
  <true/>
</dict>
</plist>
"#,
    ),
    (
        "dockerfile",
        "Dockerfile",
        r#"# Build once, run small.
FROM rust:1.85-slim AS build
WORKDIR /src
COPY . .
RUN cargo build --release --locked && strip target/release/atlas

FROM debian:bookworm-slim
ENV RUST_LOG=info PORT=8080
COPY --from=build /src/target/release/atlas /usr/local/bin/atlas
EXPOSE 8080
HEALTHCHECK CMD curl -fsS "http://localhost:$PORT/health" || exit 1
CMD ["atlas", "--port", "8080"]
"#,
    ),
];

/// A fixture beside the PNGs: the base fixture's `pull.json` and one added
/// file.
fn fixture_with(base: &Path, name: &str, path: &str, code: &str) -> PathBuf {
    let dir = out_dir().join(format!("fixture-lang-{name}"));
    std::fs::create_dir_all(&dir).expect("fixture dir");
    // The pull request changed this one file, so the footer counts one.
    let mut pull: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(base.join("pull.json")).expect("pull.json"))
            .expect("pull.json parses");
    pull["changed_files"] = 1.into();
    std::fs::write(dir.join("pull.json"), pull.to_string()).expect("pull.json");
    let lines = code.lines().count();
    let mut diff = format!(
        "diff --git a/{path} b/{path}\nnew file mode 100644\nindex 0000000..1234567\n--- /dev/null\n+++ b/{path}\n@@ -0,0 +1,{lines} @@\n"
    );
    for line in code.lines() {
        diff.push('+');
        diff.push_str(line);
        diff.push('\n');
    }
    std::fs::write(dir.join("compare.diff"), diff).expect("compare.diff");
    dir
}

fn shoot_languages(files: &[(&str, &str, &str)], themes: &[&'static str]) {
    let Some(base) = reader_fixture() else {
        eprintln!("shots: PRMARMOT_SHOTS_READER unset; reader scenes skipped");
        return;
    };
    for &(name, path, code) in files {
        let fixture = fixture_with(&base, name, path, code);
        for &theme in themes {
            let scene = Reader {
                theme,
                colors: "app",
                split: false,
                comments: crate::reader::Comments::Expanded,
                act: Act::Nothing,
                width: 1100.,
                height: 640.,
                name: format!("lang-{name}-{theme}"),
            };
            assert!(reader(scene, &fixture).exists());
        }
    }
}

#[test]
fn reader_languages_light_and_dark() {
    shoot_languages(FILES, &["light", "dark"]);
}

#[test]
fn reader_stand_ins_light() {
    shoot_languages(STAND_INS, &["light"]);
}
