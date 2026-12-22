# Larch

**See the architecture of a change, before, while and after it is written.**

Larch shows a Java change as a map of classes and dependencies, with a timeline. You can step through the change one
commit at a time and see which classes it adds, removes, moves or changes, and which dependencies it adds or removes.
Larch runs on your machine. It does not compile your code or run your build: it reads the Java files of a Maven or
Gradle repository, so a first map takes seconds.

![Larch shows one step of a branch of spring-petclinic: VisitRepository is removed, and the classes that used it change](docs/images/step.png)

*One step of a branch of [spring-petclinic](https://github.com/spring-projects/spring-petclinic): the commit removes
`VisitRepository` (red), changes the two controllers that used it and `Pet` (orange), and removes the dependencies
on it (dashed red), and `Visit` changes only in its code (light orange).*

Use Larch for three things:

1. **[Plan with your agent.](#plan-with-your-agent)** Agree a change of architecture with your coding agent as a map,
   before it writes code. Then Larch compares the plan with the code while the agent builds it.
2. **[A live overview while it works.](#a-live-overview-while-it-works)** `larch open .` shows a live map of your
   working tree. The map changes while you or the agent edit the code.
3. **[Review a pull request step by step.](#review-a-pull-request-step-by-step)** Open a pull request, or a stack of
   pull requests, by its link. Step through how its architecture changed, commit by commit.

## Quick start

1. [Install](#install) the `larch` binary.
2. Pick any open pull request of a Java repository on GitHub, copy its link from the browser, and give it to
   `larch open`. Larch needs no clone of yours, but it needs `gh` and git 2.44 (see [Requirements](#requirements)):

   ```sh
   larch open https://github.com/OWNER/REPO/pull/N   # the link of the pull request you picked
   ```

   Larch prints the address of the page and opens it in your browser. The page opens at the last commit. Press ← and
   → to step, Home to go to the first commit, and C to see one commit alone.
3. Open your own working tree, on a branch with changes:

   ```sh
   cd ~/code/my-java-repo
   larch open .
   ```

   On the default branch with no changes, the map is empty: there is no change to show yet.

To use Larch from Claude Code, also install the [plugin](#the-claude-code-plugin).

## Requirements

- macOS or Linux.
- git. A link (a pull request or a branch on GitHub) needs git 2.44 or later. Fast checks of the working tree on a
  large repository need git 2.37 or later (see [How servers work](#how-servers-work)).
- [`gh`](https://cli.github.com/), logged in (`gh auth login`), for links and to find the pull requests of a branch.
  With no `gh`, Larch compares a local branch with its base branch.
- A browser.
- A Java repository with the Maven or Gradle layout. See [Limits](#limits).

## Plan with your agent

A change of architecture is hard to see in a plan of plain text. Larch shows the plan of a coding agent as a map:
the classes that the change adds, moves and removes, and the dependencies that it adds and removes. You and the agent
change the plan until it is right. Only then does the agent write the code. A wrong dependency or a class in the
wrong package is easy to see on the map, and it costs less to fix in the plan than in the code.

The agent writes the plan as a proposal with `larch proposal save`, and the page shows it immediately. This plan for
spring-petclinic removes `PetRepository` and `VisitRepository` (red), so that pets and visits are saved with their
owner. The controllers use `OwnerRepository` instead (green):

![A plan as a map: two repositories removed, the controllers use OwnerRepository, and Visit moves into the owner package](docs/images/plan.png)

Each change to the plan is a new version. "Changes from v1" shows what a version changed. Here version 2 moves `Visit`
into the `owner` package, and lets `OwnerRepository` find the pet types:

![What version 2 of the plan changed from version 1: Visit moves into the owner package, and OwnerRepository uses PetType](docs/images/plan-changes.png)

When you agree a version (`larch proposal agree`), the agent builds it. Larch compares the plan with the code after
each step: what is done as planned, what is planned and not done, and what the code did that the plan does not name.
The plan does not have to name each dependency, only the important ones. The compare shows a change that the plan
does not name as one that follows from an item, or as one that is not connected to the plan. Here the `Visit` move is
not done (the file moved, but its package did not), and the code has changes that are not connected to the plan:

<p align="center"><img src="docs/images/plan-compare.png" alt="The compare of the plan with the code: 5 as planned, 1 not done, and the changes that are not planned" width="320"></p>

To start, install the [plugin](#the-claude-code-plugin) and ask Claude to plan the change as a Larch proposal. The
format and the commands are in [docs/proposals.md](docs/proposals.md).

## A live overview while it works

`larch open .` starts a server for your working tree and shows its page. The timeline shows:

- the stack of the open pull request of the checked-out branch, or the branch compared with its base branch,
- then the commits that are not pushed,
- then snapshots of the working tree.

The server follows your edits, commits and branch switches, and checks GitHub for new commits of the pull requests.
When the working tree has had no change for 60 seconds, the server keeps it as a snapshot. So while an agent works,
you see its changes on the map, step by step, and you can go back to an earlier step.

To also keep a snapshot each time Claude Code ends a turn, add [the Stop hook](#snapshots-at-the-end-of-each-claude-code-turn).

## Review a pull request step by step

`larch open LINK` shows a pull request or a branch on GitHub. It needs no clone of yours. A link is one of:

- `https://github.com/OWNER/REPO/pull/N`
- `https://github.com/OWNER/REPO/tree/BRANCH`
- `OWNER/REPO@BRANCH`

When the pull request is part of a stack, Larch shows the whole stack. The timeline has one step for each commit. You
can see one commit, a pull request up to a commit, or the whole stack. The page does not change by itself: when the
pull request changes on GitHub, the page offers to load the new version. To compare two branches, open both: each
gets its own page.

The whole branch, at package level. The blue dotted arrows show the classes that moved to other packages, and the dots
at the top are the steps of the branch:

![The whole branch of spring-petclinic at package level, with the classes that moved to other packages](docs/images/whole.png)

When a step changes few classes, the map opens the packages into classes by itself. The test view shows the tests
that a change touches, above the production classes that they use. Here the unit tests are hidden, so few classes are
left, and the map opens the whole branch into classes: an integration test is added, and `VetRepository` moves to
another package:

![The test view of the whole branch, without unit tests: an added integration test, and the classes that the tests use](docs/images/tests.png)

A repository can also keep flows: descriptions of how something works, step by step, with the classes of each step.
The flows in `.larch/flows/` show in the Flow tab of the page ([docs/flows.md](docs/flows.md)).

## Commands

`--repo` is the working tree that holds the current folder when you do not give it. `larch COMMAND --help` gives all
options.

For you:

| Command | What it does |
| --- | --- |
| `larch open [SOURCE]` | Shows a source in the browser: the page of its running server, or a new server in the background. Prints the address. |
| `larch serve [SOURCE]` | Runs a server in the foreground and opens its page. `--pr N`, `--base REV`, `--port`, `--no-local` and more. |
| `larch ls` | Lists the servers that run: the address and the source of each. |
| `larch stop [SOURCE]` | Stops the server of a source. SOURCE can also be the address of its page. `open` prints this command for you. With no server for the source, `stop` lists the servers that run. |
| `larch snapshot` | Asks the server of the working tree to keep a snapshot now. For a hook. |

For your agent:

| Command | What it does |
| --- | --- |
| `larch proposal save\|agree\|restore\|note\|realized\|check\|guide --name NAME` | (`guide` needs no name.) Keeps a proposal as versions, and compares it with the code. `guide` prints the working rules for an agent. See [docs/proposals.md](docs/proposals.md). |
| `larch flow check --file FILE` | Checks a flow file. See [docs/flows.md](docs/flows.md). |

Plumbing, as JSON:

| Command | What it does |
| --- | --- |
| `larch facts --at REV` | Prints the types and the class-to-class edges of one commit. |
| `larch changes --from REV --to REV` | Prints the change events between two commits: each type added, removed, moved, or changed in its signature or its code. |
| `larch index --pr N --out FILE` | Writes the timeline of the stack that holds pull request N (through `gh`; `--fixture FILE` takes the stack from a file instead). |
| `larch serve --timeline FILE` | Serves a timeline file that `index` wrote: no git, no live updates. |

## Words

- **Map**: the classes and packages of a change, and the dependencies between them, as boxes and arrows.
- **Timeline**: the steps of a source, in order. The dots at the top of the page are its steps.
- **Step**: one point on the timeline: a commit, or a snapshot of the working tree.
- **Stack**: pull requests that build on each other: the base branch of one is the head branch of the next.
- **Snapshot**: the working tree at one time, kept as a step of the timeline.
- **Proposal**: a planned change of architecture, in versions, that Larch shows as a map and compares with the code.
- **Flow**: a description of how something works, step by step, with the classes of each step.
- **Source**: what a server shows: a path to a working tree, or a link.

## Install

Download the archive for your platform from the [releases](https://github.com/RagnarW/larch/releases) (macOS and
Linux, on Apple silicon, ARM or x86-64), unpack it, and put `larch` on your PATH:

```sh
tar -xzf larch-vX.Y.Z-aarch64-apple-darwin.tar.gz
cp larch-vX.Y.Z-aarch64-apple-darwin/larch ~/.local/bin/
```

The archive also holds the license of Larch and the licenses of the code that the binary holds. On macOS, a binary from
a download may be blocked the first time; `xattr -d com.apple.quarantine ~/.local/bin/larch` allows it.

Or build it yourself: see [Build and test](#build-and-test). You need Rust (the build only) and Node.js 22 or later.
Build again after each pull. The binary is one file with no other files to find, so a symlink or a copy on your PATH
works:

```sh
ln -s "$PWD/target/release/larch" ~/.local/bin/larch
```

### The Claude Code plugin

The plugin gives Claude two skills in every repository:

- `larch-proposal`: plan a change of architecture as a proposal before the code, and keep the plan and the code in
  step while Claude builds it. The skill tells Claude to run `larch proposal guide`, which holds the working rules,
  the format and the commands.
- `larch-open`: show a pull request, a branch or a working tree in Larch when you ask Claude to.

In Claude Code:

```
/plugin marketplace add RagnarW/larch
/plugin install larch@larch
```

After an update of Larch, run `/plugin marketplace update larch`. For a checkout of your own, give its folder to
`/plugin marketplace add` instead.

### Snapshots at the end of each Claude Code turn

This is optional. The server follows the working tree for any editor. To also keep a snapshot when Claude Code ends a
turn, add a `Stop` hook in the repository you work in (`.claude/settings.local.json`). `larch snapshot` finds the
server of the working tree, and does nothing when no server runs. The hook shell may have another PATH than yours.
When it does not find `larch`, the hook does nothing and shows no error: then write the absolute path of the binary
in the command.

```json
{
  "hooks": {
    "Stop": [{ "hooks": [{ "type": "command",
      "command": "larch snapshot >/dev/null 2>&1 || true" }] }]
  }
}
```

## How servers work

- **One server for each working tree**, as an IDE has one window for each project. The server records its port in
  `.git/larch/server.json`. When a server already runs for the working tree, `serve` and `open` show its page.
- **Idle stop.** A server that `open` starts, and a server of a link, stops 30 minutes after its last page closed.
  `larch serve` of a working tree runs until you stop it.
- **The list of servers.** `larch ls` reads it from `~/.local/state/larch/servers/` (`LARCH_STATE`, or
  `$XDG_STATE_HOME/larch`, when set).
- **The base branch.** With no pull request, the server compares the branch with the nearest of `origin/HEAD`,
  `origin/dev`, `origin/main` and `origin/master`. In a clone with none of them, give `--base REV`.
- **A pull request from a fork** is a stack of one. For one that you checked out (`gh pr checkout N`), give its
  number with `--pr N`, as its branch belongs to the fork.
- **Clones for links.** Larch keeps its own clones in `~/.cache/larch/clones` (`LARCH_CACHE` changes the folder), at
  most 20 repositories and 50 working trees, the last used. They are partial clones: Larch reads only the files it
  needs.
- **Fast checks on a large repository.** The server uses the file system monitor of git for its own checks of the
  working tree. git starts its `fsmonitor--daemon` for the repository, and the daemon keeps running after the server
  stops. Your git config does not change. `git fsmonitor--daemon stop` stops it.

## Limits

Larch is early. These are the limits that you can meet today:

- **Java only.** Larch reads only `*.java` files in `src/main/java`, `src/test/java` and `src/integration/java`,
  at the root or in a module folder at any depth (`MODULE/src/main/java`, `a/b/src/main/java`). Files in other
  layouts are not on the map: a repository with no such folder gives an empty map.
- **Syntax only.** Larch does not compile the code. It finds a dependency only when the code writes the type name.
  It misses dependencies through `var`, through a nested type inherited from a supertype, and on libraries, the JDK
  and generated code. The rules are in [docs/plan.md](docs/plan.md#java-rules).
- **Top-level types only.** A nested type counts as its outer type.
- **Large files.** A file larger than 4 MiB, or with a syntax error, gives no types.
- **Links are GitHub only**, and a pull request must be open.

## Build and test

The binary embeds the UI, so build the UI first (Node.js 22 or later):

```sh
(cd ui && npm ci && npm run build)   # the UI, which the binary embeds
cargo build --release                # target/release/larch
```

`./check.sh` runs all checks in order and stops at the first failure: format, the UI type check and build, the UI unit
tests, clippy, the build, the notices of the Rust crates, `cargo test`, the contract tests, the live-mode tests and
the Playwright tests. It takes about 3 minutes. It needs git 2.44 or later (the tests of links), and Chromium for
Playwright once (`cd ui && npx playwright install chromium`). It must exit 0 before you send a change. GitHub runs it
on each push and pull request, on Linux and on macOS: the file system monitor of git runs only on macOS and Windows,
so its test skips on Linux.

The contract tests (`tests/contract/`) run the binary on small git repositories that `tests/scenarios/build.mjs` builds
with fixed commit SHAs, and a fake `gh` first on the PATH. They need no network. `LARCH_BIN` selects another binary
(default `target/release/larch`). Run one file with `node --test tests/contract/api.test.mjs`. The live Playwright tests
(`ui/e2e-live/`) run the UI on live servers over the same scenarios: `cd ui && npx playwright test --project=live`.
The UI unit tests (`ui/test/`) check the view of a range on small timelines that each test builds: `cd ui && npm test`.

The plan and the design notes are in [docs/plan.md](docs/plan.md).

## The name

<p align="center"><img src="docs/images/the-larch.jpg" alt="No. 1: The Larch" width="400"></p>

<p align="center"><i>How to recognise different types of trees from quite a long way away.</i></p>

## License

Apache License 2.0. See [LICENSE](LICENSE) and [NOTICE](NOTICE).
