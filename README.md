# Larch

<p align="center"><img src="docs/images/the-larch.jpg" alt="No. 1: The Larch" width="600"></p>

<p align="center"><i>How to recognise different types of trees from quite a long way away.</i></p>

Larch shows the changes of a branch or a stack of pull requests as an architecture map with a timeline.
It shows which classes a change adds, removes, moves or changes, and which dependencies it adds or
removes, one step of the stack at a time.

![Larch shows one step of a branch of spring-petclinic: VisitRepository is removed, and the classes that used it change](docs/images/step.png)

*One step of a branch made from three commits of
[spring-petclinic](https://github.com/spring-projects/spring-petclinic): the commit removes `VisitRepository` (red),
changes the two controllers that used it and `Pet` (orange), and removes the dependencies on it (dashed red). The step
changes few classes, so the map opens the packages into classes by itself.*

Larch runs locally. The first language is Java.

Status: early. These commands work:

- `larch facts --repo DIR --at REV` prints the types and the class-to-class edges of one commit.
- `larch changes --repo DIR --from REV --to REV` prints the change events between two commits: each type added,
  removed, moved, or changed in its signature or its code.
- `larch index --repo DIR --pr N --out FILE` writes the timeline of the stack of pull requests that holds pull
  request N on GitHub (through `gh`; `--fixture FILE` takes the stack from a file instead): its
  positions, change events, edge intervals, and the types that each step, pull request and the whole stack touch,
  with the types near them.
- `larch serve` serves the live timeline of the working tree and the UI on 127.0.0.1, and opens it in the browser: the
  stack of the open pull request of the checked-out branch (or the branch compared with its base), then the commits
  that are not pushed and snapshots of the working tree. It follows edits, commits and branch switches, and checks
  GitHub for new heads. A pull request from a fork is a stack of one; for one that you checked out (`gh pr checkout
  N`), give its number with `--pr N`, as its branch belongs to the fork. `larch snapshot` keeps the working tree now as
  a snapshot, for a hook at the end of an agent's turn.
- `larch serve LINK` serves a pull request or a branch on GitHub with no clone of yours:
  `https://github.com/OWNER/REPO/pull/N`, `https://github.com/OWNER/REPO/tree/BRANCH` or `OWNER/REPO@BRANCH`. Larch
  keeps its own clones in `~/.cache/larch/clones`. The page does not change by itself: when GitHub changes, it offers
  to load the new version. It needs git 2.44 or later.
- `larch open SOURCE` shows a path or a link in the browser: the page of its running server, or a new server in the
  background, which stops 30 minutes after its last page closed. `larch ls` lists the servers that run, and `larch stop
  SOURCE` stops one (SOURCE can also be the address of its page; `open` prints the exact command, and `stop` lists
  the servers that run when it finds none for its source). The `larch-open` skill of the plugin lets an agent open a
  pull request for you.
- `larch serve --timeline FILE` serves a stored timeline instead: the map of one pull request, one commit, or the
  whole stack.
- `larch proposal save|agree|restore|note|realized|check|guide --name NAME` keeps a planned architecture change as
  versions, and compares it with the code. The page shows each proposal as a plan, and compares it with the branch
  ([docs/proposals.md](docs/proposals.md)).
- `larch flow check --file FILE` checks a flow: a description of how something works, step by step, with the classes
  of each step. The flows in `.larch/flows/` show in the Flow tab of the page ([docs/flows.md](docs/flows.md)).

The plan is in [docs/plan.md](docs/plan.md).

## More views

The whole branch, at package level. The blue dotted arrows show the classes that moved to other packages, and the dots
at the top are the steps of the branch:

![The whole branch of spring-petclinic at package level, with the classes that moved to other packages](docs/images/whole.png)

The test view shows the tests that a change touches, above the production classes that they use. Here the unit
tests are hidden, so few classes are left, and the map opens the whole branch into classes: an integration test is
added, and `VetRepository` moves to another package:

![The test view of the whole branch, without unit tests: an added integration test, and the classes that the tests use](docs/images/tests.png)

## Plans: agree the architecture with your agent before the code

A change of architecture is hard to see in a plan of plain text. Larch shows the plan of a coding agent as a map:
the classes that the change adds, moves and removes, and the dependencies that it adds and removes. You and the agent
change the plan together until it is right, and only then does the agent write the code. A wrong dependency or a
class in the wrong package is easy to see on the map, and it costs much less to fix in the plan than in the code.

The agent writes the plan as a proposal with `larch proposal save`, and the page shows it at once. This plan for
spring-petclinic removes `PetRepository` and `VisitRepository` (red), so that pets and visits are saved with their
owner. The controllers use `OwnerRepository` instead (green):

![A plan as a map: two repositories removed, the controllers use OwnerRepository, and Visit moves into the owner package](docs/images/plan.png)

Each change to the plan is a new version. "Changes from v1" shows what a version changed. Here version 2 moves `Visit`
into the `owner` package, and lets `OwnerRepository` find the pet types:

![What version 2 of the plan changed from version 1: Visit moves into the owner package, and OwnerRepository uses PetType](docs/images/plan-changes.png)

When you agree a version (`larch proposal agree`), the agent builds it, and Larch compares the plan with the code
after each step: what is done as planned, what is planned and not done, and what the code did that the plan does not
name. The plan does not have to name each dependency, only the important ones: the compare shows a change that the plan
does not name as one that follows from an item, or as one that is not connected to the plan. Here the `Visit` move is
not done (the file moved, but its package did not), and the code has changes that are not connected to the plan:

<p align="center"><img src="docs/images/plan-compare.png" alt="The compare of the plan with the code: 5 as planned, 1 not done, and the changes that are not planned" width="320"></p>

The Claude Code plugin ([Install](#install)) gives the agent the working rules. See [docs/proposals.md](docs/proposals.md).

## Install

Download the archive for your platform from the [releases](https://github.com/RagnarW/larch/releases) (macOS and
Linux, on Apple silicon, ARM or x86-64), unpack it, and put `larch` on your PATH:

```sh
tar -xzf larch-vX.Y.Z-aarch64-apple-darwin.tar.gz
cp larch-vX.Y.Z-aarch64-apple-darwin/larch ~/.local/bin/
```

The archive also holds the license of Larch and the licenses of the code that the binary holds. On macOS, a binary from
a download may be blocked the first time; `xattr -d com.apple.quarantine ~/.local/bin/larch` allows it.

Or build it yourself. You need Rust (the build only) and Node.js 22 or later. Build once, and again after each pull:

```sh
(cd ui && npm ci && npm run build)   # the UI, which the binary embeds
cargo build --release                # target/release/larch
```

Put the binary on your PATH. It is one file with no other files to find, so a symlink or a copy works:

```sh
ln -s "$PWD/target/release/larch" ~/.local/bin/larch
```

Then use it in any clone of a Java repository. `--repo` is the current directory when you do not give it:

```sh
cd ~/code/my-repo
larch serve            # opens the map on a free port
larch proposal guide
```

`serve` compares the branch with its base. It looks for `origin/HEAD`, `origin/dev`, `origin/main` and `origin/master`;
in a clone with none of them, give `--base REV`.

There is one server for each working tree, as an IDE has one window for each project. `serve` records its port in
`.git/larch/server.json`. When a server already runs for the working tree, `serve` opens its page and exits.

To see edits fast on a large repository (git 2.37 or later), `serve` uses the file system monitor of git for its own checks of the working
tree: git starts its `fsmonitor--daemon` for the repository, and the daemon keeps running after `serve` ends. Your git
config does not change. `git fsmonitor--daemon stop` stops it.

The Claude Code plugin gives Claude the proposal skill in every repository. In Claude Code:

```
/plugin marketplace add RagnarW/larch
/plugin install larch@larch
```

The skill tells Claude to run `larch proposal guide`, which holds the working rules, the format and the commands.
After an update of Larch, run `/plugin marketplace update larch`. For a checkout of your own, give its folder to
`/plugin marketplace add` instead.

### Snapshots at the end of each Claude Code turn (optional)

The tool follows the working tree for any editor. To also keep a snapshot when Claude Code ends a turn, add a `Stop`
hook in the repository you work in (`.claude/settings.local.json`). `larch snapshot` finds the server of the working
tree, and does nothing when no server runs. The hook shell may have another PATH than yours. When it does not find
`larch`, the hook does nothing and shows no error: then write the absolute path of the binary in the command.

```json
{
  "hooks": {
    "Stop": [{ "hooks": [{ "type": "command",
      "command": "larch snapshot >/dev/null 2>&1 || true" }] }]
  }
}
```

## Build and test

The binary embeds the UI, so build the UI first (Node.js 22 or later):

```sh
(cd ui && npm ci && npm run build)
cargo build --release
```

`./check.sh` runs all checks in order and stops at the first failure: format, the UI type check and build, the UI unit
tests, clippy, the build, the notices of the Rust crates, `cargo test`, the contract tests, the live-mode tests and
the Playwright tests. It takes about 3 minutes. It needs git 2.44 or later (the tests of links), and Chromium for
Playwright once (`cd ui && npx playwright install chromium`). It must exit 0 before you send a change. GitHub runs it on each push and pull request, on Linux and on macOS: the file system
monitor of git runs only on macOS and Windows, so its test skips on Linux.

The contract tests (`tests/contract/`) run the binary on small git repositories that `tests/scenarios/build.mjs` builds
with fixed commit SHAs, and a fake `gh` first on the PATH. They need no network. `LARCH_BIN` selects another binary
(default `target/release/larch`). Run one file with `node --test tests/contract/api.test.mjs`. The live Playwright tests
(`ui/e2e-live/`) run the UI on live servers over the same scenarios: `cd ui && npx playwright test --project=live`.
The UI unit tests (`ui/test/`) check the view of a range on small timelines that each test builds: `cd ui && npm test`.

## License

Apache License 2.0. See [LICENSE](LICENSE) and [NOTICE](NOTICE).
