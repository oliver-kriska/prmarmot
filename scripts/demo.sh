#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
FAKE_GH="$ROOT/scripts/demo/gh"

if [[ ${1:-} == "--self-test" ]]; then
  exec python3 "$FAKE_GH" --self-test
fi

FAIL_ONCE=false
UPDATE_AVAILABLE=false
UPDATE_FAILED=false
THEME=light
WIDTH=1440
HEIGHT=800
COLORS=classic
SKIN=classic
THEME_FILES=()
while [[ ${1:-} == --* ]]; do
  case "$1" in
    --fail-once) FAIL_ONCE=true ;;
    --update-available) UPDATE_AVAILABLE=true ;;
    --update-homebrew)
      # The update offered as to a Homebrew install: the command to run.
      UPDATE_AVAILABLE=true
      export PRMARMOT_DEMO_HOMEBREW=1
      ;;
    --slow-gh)
      # Every GraphQL answer waits this many seconds (at most 60), as
      # GitHub's searches can, to watch the loading steps and early rows.
      export PRMARMOT_DEMO_GRAPHQL_DELAY="${2:?--slow-gh needs a number of seconds}"
      shift
      ;;
    --update-failed) UPDATE_FAILED=true ;;
    --dark) THEME=dark ;;
    --width)
      WIDTH="${2:?--width needs a number of points}"
      shift
      ;;
    --height)
      HEIGHT="${2:?--height needs a number of points}"
      shift
      ;;
    --colors)
      COLORS="${2:?--colors needs classic, studio or mineral}"
      shift
      ;;
    --skin)
      SKIN="${2:?--skin needs classic or glacier}"
      shift
      ;;
    --theme-file)
      # A theme file copied into the demo's themes folder; name it with --colors.
      THEME_FILES+=("${2:?--theme-file needs a JSON file}")
      shift
      ;;
    *) break ;;
  esac
  shift
done

# Preserve only the runner-specific binary setting. App behavior must come
# from the isolated demo config, never from the caller's real environment.
BINARY="${PRMARMOT_DEMO_BINARY:-$ROOT/target/debug/prmarmot}"
unset PRMARMOT_REPO PRMARMOT_REFRESH_SECS PRMARMOT_THEME
unset PRMARMOT_ISSUE_PATTERN PRMARMOT_ISSUE_URL_TEMPLATE
unset PRMARMOT_DEFAULT_REVIEWERS
unset PRMARMOT_TOKEN PRMARMOT_GITLAB_TOKEN PRMARMOT_PUSHIN_TOKEN PRMARMOT_HOST GH_HOST
export PRMARMOT_AUTH=gh  # Always use the demo gh, even with a stored token.

if [[ ! -x "$BINARY" ]]; then
  printf 'demo: binary is not executable: %s\n' "$BINARY" >&2
  printf 'demo: build it with: cargo build\n' >&2
  exit 1
fi

DEMO_HOME="$(mktemp -d "${TMPDIR:-/tmp}/prmarmot-demo.XXXXXX")"
trap 'rm -rf "$DEMO_HOME"' EXIT INT TERM
mkdir -p "$DEMO_HOME/prmarmot"
if [[ ${#THEME_FILES[@]} -gt 0 ]]; then
  mkdir -p "$DEMO_HOME/prmarmot/themes"
  cp "${THEME_FILES[@]}" "$DEMO_HOME/prmarmot/themes/"
fi
if $FAIL_ONCE; then
  touch "$DEMO_HOME/fail-next-graphql"
fi
cat >"$DEMO_HOME/prmarmot/config.toml" <<TOML
repo = "demo-labs/atlas"
scope = "all"
repos = ["demo-labs/atlas", "demo-labs/mobile"]
pinned_repos = ["demo-labs/atlas", "demo-labs/mobile"]
refresh_secs = 300
theme = "$THEME"
colors = "$COLORS"
skin = "$SKIN"
view = "authored"
default_reviewers = ["alex", "sam"]
automatic_update_checks = true

[issue_link]
pattern = "DEMO-[0-9]+"
url_template = "https://example.com/issues/{id}"

[window]
width = $WIDTH
height = $HEIGHT
TOML

export XDG_CONFIG_HOME="$DEMO_HOME"
export XDG_STATE_HOME="$DEMO_HOME/state"
export PRMARMOT_DEMO_ATTENTION=1
# Pictures in descriptions come from the app's own demo, never the network.
export PRMARMOT_DEMO_PICTURES=1
if $UPDATE_AVAILABLE; then
  export PRMARMOT_DEMO_UPDATE_AVAILABLE=1
fi
if $UPDATE_FAILED; then
  mkdir -p "$XDG_STATE_HOME/prmarmot"
  cat >"$XDG_STATE_HOME/prmarmot/update-receipt.toml" <<'TOML'
completed_at_unix = 1789063200
upgrade_succeeded = false
reopen_succeeded = true
message = "Demo Homebrew upgrade failed; the previous app was reopened safely"
TOML
fi
export PATH="$ROOT/scripts/demo:$PATH"
"$BINARY" "$@"
