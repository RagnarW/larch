#!/usr/bin/env bash
# Runs all checks in order and stops at the first failure. Prints the time of each step and the total.
# Needs: Rust (stable), Node 22, git 2.44 or later (links and their tests; local mode needs 2.37), and Chromium for
# Playwright (cd ui && npx playwright install chromium). Cargo runs with --locked, as the release build does: a change
# of a version in Cargo.toml without the change of Cargo.lock fails here, not after the tag.
set -euo pipefail
cd "$(dirname "$0")"

start=$SECONDS
step() {
  local name=$1 t0=$SECONDS
  shift
  echo "== $name"
  if ! "$@"; then
    echo "check: FAILED at step '$name'" >&2
    exit 1
  fi
  echo "== $name: $((SECONDS - t0)) s"
}

# The UI first: the binary embeds ui/dist.
ui_build() (
  cd ui
  if [[ ! -d node_modules ]]; then npm ci --prefer-offline --no-audit --no-fund || exit 1; fi
  npm run build
)
# All contract tests but the live-mode test, which runs alone after them so that its times do not include the load of
# other tests.
contract_tests() {
  local files=()
  for f in tests/contract/*.test.mjs; do [[ $f == */live.test.mjs ]] || files+=("$f"); done
  node --test --test-reporter=dot "${files[@]}"
}
# The update times go to target/live-times.jsonl (one JSON line for each update) and to one summary line.
live_tests() {
  rm -f target/live-times.jsonl
  LARCH_TIMES=target/live-times.jsonl node --test --test-reporter=dot tests/contract/live.test.mjs || return 1
  node -e 'const t = require("fs").readFileSync("target/live-times.jsonl", "utf8").trim().split("\n").map(JSON.parse);
    console.log("live update times: " + t.map(x => `${x.step} ${x.ms} ms`).join(", "))'
}

step "format" cargo fmt --check
step "UI type check and build" ui_build
step "UI unit tests" bash -c "cd ui && node --test --test-reporter=dot test/*.test.ts"
step "clippy" cargo clippy --locked --workspace --all-targets -- -D warnings
step "build the binary" cargo build --release --locked
step "the notices of the Rust crates, as a release writes them" \
  node scripts/rust-notices.mjs "$(rustc -vV | sed -n 's/^host: //p')" target/THIRD-PARTY-RUST.txt
step "cargo tests" cargo test --locked --workspace
step "contract tests on scenario repos" contract_tests
step "live-mode tests, alone for the update times" live_tests
step "Playwright smoke and live tests" bash -c "cd ui && npx playwright test"
echo "check: all passed in $((SECONDS - start)) s"
