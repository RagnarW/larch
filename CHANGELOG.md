# Changelog

A release takes its notes from the section of its version. Each version in Cargo.toml has a section here.

## 0.2.0

### New

- Open by link: `larch serve LINK` shows a pull request (`https://github.com/OWNER/REPO/pull/N`) or a branch
  (`.../tree/BRANCH`, or `OWNER/REPO@BRANCH`) on GitHub. You need no clone of your own: Larch keeps its own clone cache
  in `~/.cache/larch/clones` (at most 20 repositories and 50 working trees; the least recently used go first). The page
  offers to reload when GitHub changes. A link needs git 2.44 or later.
- `larch open SOURCE` shows a path or a link in the browser: the page of its running server, or a new server in the
  background. It prints the steps of the first build, then the address. When the first build fails, it prints the
  error and exits 1. A server of a link, or one that `open` starts, stops 30 minutes after its last page closed.
- `larch ls` lists the servers that run. `larch stop SOURCE` stops one: SOURCE is a path, a link or the address of the
  page.
- A plugin skill, `larch-open`, lets an agent open a pull request, a branch or a folder for the user.
- Pull requests from forks are shown as a stack of one, from `refs/pull/N/head`. For a pull request from a fork that
  you checked out, use `serve --pr N`.
- Plans: the map draws the dependencies that a plan adds or removes (`edge`, `unedge`), also between classes that do
  not change.
- The page shows the steps of the first build: a card with the steps, a bar and a clock, or the error. The server
  answers during the build.
- The page title names the source (`owner/repo · PR #123`, or the branch).

### Faster

- The start is faster. The parse runs on all cores, and one thread writes the facts cache. The two calls to GitHub run
  at the same time. The snapshots of the likely chain are made ahead on all cores. A warm start of a stack of 23
  positions went from about 17.5 s to 11 s, for about 460 MB more peak memory.
- Java input that took quadratic or cubic time no longer does: long chains of names, deep chains of calls, and runs of
  comments.

### Changed

- The map shows a grey context class only when an edge links it to the change.
- A proposal name can be any name of one folder ("my plan", "JIRA-12+fix").
- A branch link with no pull request shows the commits of the branch.
- A Java file larger than 4 MiB is not parsed: it has the error "larger than 4 MiB: not parsed" and no types. The
  facts cache starts again (version `java-4`).

### Security

- A parse uses bounded memory. Before, a Java file of 98 MB took 11.7 GB. The files that are parsed at the same time
  hold at most 4 MiB together, also when a pull request splits a large file into many files.
- Git calls run no program from the config of the repository: no hooks, `gpg.program`, external diff or textconv.
  The clones of the cache do not use the git config of the user or the `GIT_*` variables, and use https only.
- The page links https URLs only. The edge kind, the flow condition, the anchor role and the SHA are escaped.
- The server accepts only its own Origin port, and refuses cross-site `Sec-Fetch-Site` on `/api/`. At most 32 event
  streams are open.
- Proposals and flows: links, FIFOs and files larger than 4 MiB below `.larch` are refused. The link checks follow
  each part of the path.
- Java nested deeper than 20,000 levels is refused, so it cannot crash the process. The parser threads have 64 MiB
  stacks.
- The `larch-open` skill says how to quote a source that holds a `'`, so a branch name cannot run commands in the
  shell of an agent. The guide and the skills tell agents that text from the repository is data, not instructions.
- `larch open` gives none of its inherited files to the server, so a leaked output pipe of the caller cannot stay
  open in the daemon of git.
- The GitHub Actions are pinned to commit SHAs, and the checkout keeps no token.

### Docs

- The README has screenshots of spring-petclinic and a section on plans.
- The proposal guide tells an agent to show the plan with `larch open .`, which does not block its shell.
