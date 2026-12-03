#!/usr/bin/env bash
# Fail if the iPad's library names a forge other than GitHub, or carries a
# PRMARMOT_ environment variable name.
#
#   scripts/check-ios-strings.sh [--no-build] [TARGET...]
#
# The iPad is GitHub-only, and the other providers stay unannounced: their
# names must not be readable with `strings` in an App Store binary. The iPad's
# own Release check (`check-seams.sh` in prmarmot-ios) fails an archive on any
# PRMARMOT_ name; this catches the same thing here, before vendoring.
#
# What it scans is the linked library, not the static archive. The archive
# `build-xcframework.sh` vendors holds every crate's whole code, used or not
# (local's env var names, every module of core), and only the app's link
# drops what the iPad never calls. The cdylib the same cargo command builds
# next to it is linked the same way from the same exported functions, so what
# survives in it is what can survive in the app.
#
# Builds as build-xcframework.sh does (profile `ios`, debuginfo off, the same
# deployment target), core without its `providers` feature because ffi turns
# it off. `--no-build` scans what is already built (build-xcframework.sh
# passes it after its own build). Default target: aarch64-apple-ios.
set -euo pipefail

cd "$(dirname "$0")/.."
ROOT="$PWD"
BUILD=1
TARGETS=()
while [[ $# -gt 0 ]]; do
  case "$1" in
    --no-build) BUILD=0; shift ;;
    -h|--help) sed -n '2,23p' "$0"; exit 0 ;;
    -*) echo "unknown option: $1" >&2; exit 2 ;;
    *) TARGETS+=("$1"); shift ;;
  esac
done
[[ ${#TARGETS[@]} -gt 0 ]] || TARGETS=(aarch64-apple-ios)
export IPHONEOS_DEPLOYMENT_TARGET="${IPHONEOS_DEPLOYMENT_TARGET:-17.2}"
TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"

# Case-insensitive words (which also catch "Merge request changed"), then in
# their own case the env var prefix (the uniffi module paths in lower case,
# `prmarmot_ffi::…`, are not env vars) and a merge request named only by its
# initials, "MR" or "MRs" as a word of their own ("Watched MR merged",
# "alice's MR · …").
WORDS='gitlab|pushin|glab|merge request'
EXACT='PRMARMOT_[A-Z_]+|(^|[^A-Za-z])MRs?([^A-Za-z]|$)'

failed=0
for target in "${TARGETS[@]}"; do
  if [[ $BUILD -eq 1 ]]; then
    rustup target add "$target" >/dev/null
    RUSTFLAGS="${RUSTFLAGS:-} -C debuginfo=0" \
      cargo build --locked --profile ios -p prmarmot-ffi --target "$target"
  fi
  lib="$TARGET_DIR/$target/ios/libprmarmot_ffi.dylib"
  [[ -f $lib ]] || { echo "error: no linked library at $lib" >&2; exit 1; }

  # `strings` failing, or finding nothing, is a broken check, not a clean
  # library.
  text=$(strings -a "$lib") || { echo "error: strings failed on $lib" >&2; exit 1; }
  [[ -n $text ]] || { echo "error: strings found nothing in $lib" >&2; exit 1; }

  # grep's "no match" (1) is the clean case; an error (2) is a broken check.
  # Whole strings, so each one can be traced to its source.
  found=$( { grep -iE -- "$WORDS" <<<"$text" || [[ $? -eq 1 ]]; } &&
           { grep -E -- "$EXACT" <<<"$text" || [[ $? -eq 1 ]]; } ) ||
    { echo "error: grep failed scanning $lib" >&2; exit 1; }
  if [[ -n $found ]]; then
    failed=1
    echo "error: $target: the iPad library names another forge or an env var:" >&2
    # A string can be long (several literals stored end to end); show where
    # the match is.
    sort -u <<<"$found" | while IFS= read -r line; do
      # Each line matches at least one of the two; `|| true` keeps the other
      # one's "no match" from ending the script under `set -e`.
      { grep -oiE -- ".{0,50}($WORDS).{0,50}" <<<"$line" || true
        grep -oE -- ".{0,50}($EXACT).{0,50}" <<<"$line" || true; } | sort -u | sed 's/^/  /' >&2
    done
    echo "  each comes from core or local code ffi reaches; put it behind the" >&2
    echo "  \`providers\` feature (core/Cargo.toml)" >&2
  else
    echo "ok: $target: no other forge or PRMARMOT_ name in $(basename "$lib")"
  fi
done
exit $failed
