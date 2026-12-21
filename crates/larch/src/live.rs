//! The timeline of a live server. It comes from one of three sources:
//!
//! - The stack of pull requests on GitHub only, when the checkout is not at the top of the stack.
//! - The stack, then the local part: the commits that are not pushed, then snapshots of the working tree. Only when
//!   HEAD holds the head of the top pull request.
//! - A branch with no pull request: its commits from the merge base with the base branch, then the snapshots.
//!
//! The part from GitHub is built again only when the stack changes. A change in the working tree builds only the new
//! positions at the end.

use crate::clock;
use crate::git::Git;
use crate::github;
use crate::history::GitHistory;
use crate::index::fetch_missing;
use crate::worktree::WorkTree;
use larch_core::progress::Progress;
use larch_core::timeline::{self, Data, Pr, Sync, TailPos, Timeline};
use larch_core::{Cache, Error, Snapshot};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// More local commits than this means the wrong base branch: the timeline would take minutes to build.
pub const MAX_LOCAL_COMMITS: usize = 300;
/// The base branches to try after `origin/HEAD`, when there is no `--base`.
const BASE_CANDIDATES: [&str; 3] = ["origin/dev", "origin/main", "origin/master"];
/// Sets the flag when it drops, also when a panic unwinds.
struct SetOnDrop<'a>(&'a std::sync::atomic::AtomicBool);

impl Drop for SetOnDrop<'_> {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// At most this many commits of the likely chain are made ahead while GitHub answers.
const GUESSED: usize = 100;
/// After a failed build for a branch, the next try for the same branch waits this long.
const RETRY: Duration = Duration::from_secs(30);

pub struct Options {
    /// The pull request to show the stack of. None: the open pull request of the checked-out branch, if there is one.
    pub pr: Option<u32>,
    /// The branch that a branch with no pull request is compared with. None: the nearest of `origin/HEAD` and the
    /// candidates.
    pub base: Option<String>,
    /// Show the local part.
    pub local: bool,
    /// The quiet period after which the working tree is kept as a snapshot. Zero: never.
    pub quiet: Duration,
    /// The proposals in a folder that the user names: a proposal there also binds to the head branch of the top pull
    /// request. None: `.larch/proposals` of the working tree.
    pub proposals: Option<PathBuf>,
    /// A working tree of the clone cache (`clones`): GitHub only, with HEAD detached at the head of the source. No
    /// local part, no snapshots, no sync, and no check of the working tree. A change on GitHub only marks the data
    /// stale.
    pub remote: Option<RemoteSource>,
    /// For a clone of the cache: fetches, and checks out the new head, before each build but the first.
    pub reload: Option<Box<dyn FnMut() -> Result<(), Error> + Send>>,
    /// Where a build reports its steps, for a page that waits for the first build.
    pub progress: Arc<Progress>,
}

/// What a working tree of the clone cache shows. A pull request is `Options::pr` as well.
#[derive(Clone, Debug)]
pub enum RemoteSource {
    Pr(u32),
    /// A branch of the repository on GitHub. HEAD is detached, so the branch comes from here.
    Branch(String),
}

/// At most this many graphs of plan bases are kept: building one on a large tree takes seconds.
const MAX_PLAN_BASES: usize = 4;

/// What a check for changes on GitHub needs, as of the last build.
#[derive(Clone, Debug, Default)]
pub struct Remote {
    /// The repository on GitHub, when `gh` can reach it.
    pub slug: Option<String>,
    /// The pull request to find the stack from. None: there is no stack.
    pub start: Option<u32>,
    pub branch: Option<String>,
    pub prs: Vec<u32>,
    pub head_oids: Vec<String>,
    pub stops: BTreeSet<String>,
    /// A branch of the clone cache with no pull request: the working tree and the commit of the branch at the last
    /// build. A push to the branch changes it.
    pub branch_head: Option<(PathBuf, String)>,
}

pub struct Live<'a> {
    history: GitHistory<'a>,
    git: Git,
    /// The repository on GitHub. None when `origin` is not on GitHub or `gh` does not run.
    slug: Option<String>,
    /// The name in the key of the timeline: the repository on GitHub, or the folder.
    name: String,
    flows_dir: PathBuf,
    proposals_dir: PathBuf,
    /// The names, sizes and times of the proposal files that the data was made with.
    proposal_files: String,
    /// The graphs of the bases of plan views, the last used first.
    plan_bases: Vec<(String, Rc<Snapshot>)>,
    options: Options,
    work: WorkTree,
    /// The branches that the stack search does not walk through. Read at the first search, then kept.
    stops: Option<BTreeSet<String>>,
    /// The pull request that the stack of the last build was found from. A check on GitHub finds it from the same one:
    /// from another pull request of the stack, a sibling branch gives another stack.
    start: Option<u32>,
    stack: Option<Vec<Pr>>,
    timeline: Option<Timeline>,
    /// Position 0: the parent of the first commit.
    bottom: String,
    /// Where the net diff starts: the merge base. Later than `bottom` when the branch merged its base branch in.
    net_base: String,
    head: String,
    branch: Option<String>,
    /// The base branch of a timeline with no pull request.
    base_used: Option<String>,
    data: Option<Data>,
    /// The branch and the time of the last failed build.
    failed: Option<(Option<String>, Instant)>,
    /// The last local update failed: the next tick does it again, also when HEAD is the same.
    retry: bool,
}

impl<'a> Live<'a> {
    pub fn new(repo: &Path, cache: &'a dyn Cache, options: Options) -> Result<Live<'a>, Error> {
        let git = Git::new(repo);
        let slug = git.origin_url().ok().and_then(|url| github::slug(&url)).filter(|_| github::installed());
        let name = slug.clone().unwrap_or_else(|| {
            repo.file_name().map_or_else(|| repo.display().to_string(), |n| n.to_string_lossy().into_owned())
        });
        let work = WorkTree::new(Git::new(repo), git.git_dir()?.join("larch").join("worktree"), options.quiet);
        let mut history = GitHistory::new(Git::new(repo), cache);
        history.analyser.progress = options.progress.clone();
        Ok(Live {
            history,
            git,
            slug,
            name,
            flows_dir: crate::flows::dir_of(repo),
            proposals_dir: options.proposals.clone().unwrap_or_else(|| crate::proposals::dir_of(repo)),
            proposal_files: String::new(),
            plan_bases: Vec::new(),
            options,
            work,
            stops: None,
            start: None,
            stack: None,
            timeline: None,
            bottom: String::new(),
            net_base: String::new(),
            head: String::new(),
            branch: None,
            base_used: None,
            data: None,
            failed: None,
            retry: false,
        })
    }

    /// The timeline of the last build or update.
    pub fn data(&self) -> &Data {
        self.data.as_ref().expect("the first build is done")
    }

    /// What the check for changes on GitHub needs.
    pub fn remote(&self) -> Remote {
        let key = self.data.as_ref().map(|d| d.key.clone());
        Remote {
            slug: self.slug.clone(),
            start: self.start,
            branch: self.branch.clone(),
            prs: key.as_ref().map(|k| k.prs.clone()).unwrap_or_default(),
            head_oids: key.map(|k| k.head_oids).unwrap_or_default(),
            stops: self.stops.clone().unwrap_or_default(),
            branch_head: match (&self.options.remote, &self.stack) {
                (Some(RemoteSource::Branch(_)), None) => Some((self.git.repo().to_path_buf(), self.head.clone())),
                _ => None,
            },
        }
    }

    /// The branch of the timeline: the checked-out one, or the branch of a clone of the cache.
    fn branch_now(&self) -> Option<String> {
        match &self.options.remote {
            Some(RemoteSource::Branch(b)) => Some(b.clone()),
            Some(RemoteSource::Pr(_)) => None,
            None => self.git.branch(),
        }
    }

    /// Builds everything again: the stack, the positions of the pull requests, and the local part. The state changes
    /// only when the build works, so a failure (for example, GitHub cannot be reached) keeps the last timeline.
    pub fn rebuild(&mut self) -> Result<(), Error> {
        let branch = self.branch_now();
        let reloaded = match &mut self.options.reload {
            Some(reload) if self.data.is_some() => reload(),
            _ => Ok(()),
        };
        let result = reloaded.and_then(|()| self.build_remote(&branch));
        if result.is_err() {
            self.failed = Some((branch, Instant::now()));
            // The snapshots made ahead of the build that failed: hundreds of MB on a large tree, of no more use.
            self.history.forget_ahead();
        }
        result
    }

    fn build_remote(&mut self, branch: &Option<String>) -> Result<(), Error> {
        let started = Instant::now();
        let head = self.git.head()?;
        let mut warnings = Vec::new();
        let progress = self.options.progress.clone();
        progress.restart();
        // No snapshot made ahead of a build before (one that failed) stays.
        self.history.forget_ahead();
        progress.begin(match (self.options.pr, branch) {
            (Some(n), _) => format!("Finding the stack of pull request #{n} on GitHub"),
            (None, Some(b)) => format!("Looking for a pull request of {b} on GitHub"),
            (None, None) => "Looking at HEAD".to_string(),
        });
        // GitHub, once: the open pull requests (with their descriptions), to find the pull request of the branch and
        // its stack, and the stop branches at the first build. Its answer takes seconds on a large repository, so
        // meanwhile other threads make the snapshots of the likely positions: the merge base of HEAD and
        // `origin/HEAD`, and the first-parent chain from it to HEAD. Each is a whole tree, so this is most of the work.
        let ask = self.slug.clone().filter(|_| self.options.pr.is_some() || branch.is_some());
        // The guess, in the thread that makes it (its git calls do not hold the call to GitHub).
        let guess = |git: &Git| -> Vec<String> {
            let chain = || {
                let base = git.resolve(&git.origin_head()?).ok()??;
                let base = git.merge_base_or_none(&base, &head)?;
                let mut chain = git.first_parent_chain(&base, &head).ok()?;
                // The commits nearest HEAD: those are the positions, when the merge base is far back.
                let chain = chain.split_off(chain.len().saturating_sub(GUESSED));
                Some(std::iter::once(base).chain(chain).collect())
            };
            chain().unwrap_or_default()
        };
        let default = self.stops.is_none().then(|| self.git.default_branch());
        let history = &self.history;
        // When GitHub has answered, the guess starts no more snapshots: a wrong guess (a far merge base) must not hold
        // the build. What is done is kept; the rest is made when the positions are known.
        let answered = std::sync::atomic::AtomicBool::new(false);
        let repo = self.git.repo().to_path_buf();
        let (answers, ahead) = std::thread::scope(|scope| {
            let ahead = ask.is_some().then(|| scope.spawn(|| history.prefetch(&guess(&Git::new(&repo)), &answered)));
            // Set when this ends, also by a panic: the guess must not hold the build after the answer.
            let answered_guard = SetOnDrop(&answered);
            let answers = ask.as_ref().map(|slug| {
                let stops = default.map(|default| scope.spawn(move || github::stop_branches(slug, default)));
                let open = github::list_open(slug, true);
                (open, stops.map(|h| h.join().expect("the gh thread does not panic")))
            });
            drop(answered_guard);
            (answers, ahead.map(|h| h.join()))
        });
        // A snapshot made ahead that failed (or panicked) costs nothing: the build makes its own.
        if let Some(Ok(made)) = ahead {
            self.history.keep_ahead(made);
        }
        let (open, stops) = match answers {
            Some((open, stops)) => (Some(open?), stops),
            None => (None, None),
        };
        // The stop branches are kept when they came, also for a branch with no pull request now; their error counts
        // only for a stack.
        let stops_failed = match stops {
            Some(Ok(stops)) => {
                self.stops = Some(stops);
                None
            }
            Some(Err(e)) => Some(e),
            None => None,
        };
        let start = match (self.options.pr, branch, &open) {
            (Some(n), _, _) => Some(n),
            (None, Some(b), Some(open)) => {
                open.iter().find(|p| !p.is_cross_repository && &p.head_ref_name == b).map(|p| p.number)
            }
            _ => None,
        };
        let (stack, segments, bottom, net_base, base_used) = if let Some(start) = start {
            let slug = self.slug.clone().ok_or("origin is not a GitHub repository, or gh does not run")?;
            let open = open.ok_or("no list of open pull requests")?;
            if let Some(e) = stops_failed {
                return Err(e);
            }
            let stops = self.stops.clone().unwrap_or_default();
            let prs = github::stack(&open, start, &slug, &stops, &mut warnings)?;
            progress.begin("Fetching the commits of the stack");
            fetch_missing(&self.git, &prs)?;
            progress.begin("Reading the history");
            let segments = timeline::segments(&mut self.history, &prs[0].base_ref_oid, &prs, &mut warnings)?;
            // The positions that the guess did not hold (the pull requests above HEAD), on all cores: one at a time,
            // each a whole tree, they were most of the build.
            let positions = segments
                .iter()
                .flat_map(|s| [s.chain_base.clone(), s.base.clone()].into_iter().chain(s.commits.clone()));
            self.history.make_ahead(positions.collect::<Vec<_>>());
            let (bottom, net_base) = (segments[0].chain_base.clone(), segments[0].base.clone());
            (Some(prs), segments, bottom, net_base, None)
        } else {
            progress.begin(match &self.options.base {
                Some(b) => format!("Comparing with {b}"),
                None => "Finding the base branch".to_string(),
            });
            let used = match &self.options.base {
                Some(b) => b.clone(),
                None => self.nearest_base(&head)?,
            };
            let base = self.git.resolve(&used)?.ok_or(format!("The base branch {used} does not exist. Use --base."))?;
            // The steps start at the parent of the first commit of the branch, the net diff at the merge base, as
            // for a pull request. With merges from the base branch, the merge base is later than the start.
            let net_base = self.git.merge_base(&base, &head)?;
            let chain = self.git.first_parent_chain(&net_base, &head)?;
            check_local_count(chain.len(), branch, &used)?;
            let bottom = match chain.first() {
                Some(first) => self.git.parents(first)?.into_iter().next().unwrap_or_else(|| net_base.clone()),
                None => net_base.clone(),
            };
            // The base and the commits of the branch, on all cores: the local part takes them one by one.
            self.history.make_ahead(std::iter::once(bottom.clone()).chain(chain).collect::<Vec<_>>());
            (None, Vec::new(), bottom, net_base, Some(used))
        };
        let timeline = Timeline::remote(&mut self.history, &self.name, &segments, &bottom, &net_base, warnings)?;
        progress.begin("Building the timeline");
        self.failed = None;
        // A plan on the base of the branch uses its graph.
        self.remember_plan_base(&bottom, timeline.base_graph());
        self.timeline = Some(timeline);
        self.start = start;
        self.stack = stack;
        self.bottom = bottom;
        self.net_base = net_base;
        self.base_used = base_used;
        self.branch = branch.clone();
        self.head = head;
        self.retry = true;
        if self.options.remote.is_none() {
            self.work.reset(&self.head)?;
            self.work.poll()?;
        }
        self.update_local()?;
        self.retry = false;
        // After the local part, which takes the commits of a branch made ahead.
        let (taken, asked) = self.history.ahead_counts();
        self.history.forget_ahead();
        let data = self.data.as_mut().expect("the local part was set");
        data.stats.index_millis = started.elapsed().as_millis() as u64;
        let what = start.map_or_else(
            || format!("branch {}", self.branch.as_deref().unwrap_or("HEAD")),
            |n| format!("stack of #{n}"),
        );
        let data = self.data();
        let note = data.sync.as_ref().map_or("", |s| s.note.as_str());
        println!(
            "{what}: {} positions, {} types, {} ms, {taken} of {asked} snapshots made ahead. {note}",
            data.positions.len(),
            data.types.len(),
            data.stats.index_millis
        );
        Ok(())
    }

    /// The candidate base branch with the fewest commits from the merge base to `head`. `origin/HEAD` alone is not
    /// enough: in an old clone it can name an old release branch.
    fn nearest_base(&self, head: &str) -> Result<String, Error> {
        let mut candidates: Vec<String> = self.git.origin_head().into_iter().collect();
        for c in BASE_CANDIDATES {
            if !candidates.iter().any(|x| x == c) {
                candidates.push(c.to_string());
            }
        }
        let mut best: Option<(usize, String)> = None;
        for candidate in candidates {
            let Some(sha) = self.git.resolve(&candidate)? else { continue };
            let Some(merge_base) = self.git.merge_base_or_none(&sha, head) else { continue };
            let count = self.git.first_parent_count(&merge_base, head)?;
            if best.as_ref().is_none_or(|(n, _)| count < *n) {
                best = Some((count, candidate));
            }
        }
        best.map(|(_, c)| c).ok_or_else(|| {
            format!("No base branch found (origin/HEAD, {}). Use --base.", BASE_CANDIDATES.join(", ")).into()
        })
    }

    /// True when another branch is checked out and there is no `--pr`: the new branch can belong to another pull
    /// request, so the whole timeline must be built again. After a failed build for the same branch, it waits.
    pub fn needs_rebuild(&self) -> bool {
        if self.options.pr.is_some() || self.options.remote.is_some() || self.git_busy() {
            return false;
        }
        let now = self.git.branch();
        if now == self.branch {
            return false;
        }
        match &self.failed {
            Some((failed_branch, at)) => *failed_branch != now || at.elapsed() > RETRY,
            None => true,
        }
    }

    /// True while git changes the working tree: wait. Git holds `index.lock` during a checkout, a merge or a rebase
    /// step. A rebase that stops on a conflict leaves HEAD detached until it ends: it keeps `rebase-merge` or
    /// `rebase-apply`.
    fn git_busy(&self) -> bool {
        ["index.lock", "rebase-merge", "rebase-apply"]
            .iter()
            .any(|name| self.git.git_path(name).is_ok_and(|p| p.exists()))
    }

    /// Checks HEAD and the working tree. True when the timeline changed. A change of branch with no `--pr` is left to
    /// [`Live::needs_rebuild`].
    pub fn tick(&mut self) -> Result<bool, Error> {
        if self.options.remote.is_some() || self.git_busy() {
            return Ok(false);
        }
        let head = self.git.head()?;
        let branch = self.git.branch();
        if branch != self.branch && self.options.pr.is_none() {
            return Ok(false);
        }
        if head != self.head || branch != self.branch || self.retry {
            self.head = head;
            self.branch = branch;
            // Until the update works, each tick tries it again: the HEAD is already the new one.
            self.retry = true;
            self.work.reset(&self.head)?;
            self.work.poll()?;
            self.update_local()?;
            self.retry = false;
            return Ok(true);
        }
        if !self.options.local || !self.data().sync.as_ref().is_some_and(|s| s.tail) {
            return Ok(false);
        }
        if self.work.poll()? {
            self.retry = true;
            self.update_local()?;
            self.retry = false;
            return Ok(true);
        }
        Ok(false)
    }

    /// True when a proposal file changed since the last update (a new version, an agree, a note). The data is made
    /// again; the positions stay. A snapshot of the working tree counts Java files only, so this check is separate.
    pub fn proposals_changed(&mut self) -> Result<bool, Error> {
        if self.timeline.is_none()
            || crate::proposals::files_stamp(self.git.repo(), &self.proposals_dir) == self.proposal_files
        {
            return Ok(false);
        }
        self.retry = true;
        self.update_local()?;
        self.retry = false;
        Ok(true)
    }

    /// The plan view of the proposal `name`, on its own base. None when there is no such proposal, or it cannot be
    /// read.
    pub fn plan(&mut self, name: &str) -> Result<Option<Data>, Error> {
        let Some(p) = crate::proposals::load(&self.proposals_dir, name, &self.git) else { return Ok(None) };
        let base_name = p.version.base.clone().unwrap_or_default();
        let base = self
            .git
            .resolve(&base_name)?
            .ok_or_else(|| format!("the base {base_name} of the proposal {name} is not a commit"))?;
        let cached = self.plan_bases.iter().find(|(sha, _)| *sha == base).map(|(_, g)| g.clone());
        let (data, graph) = Timeline::plan(&mut self.history, &self.name, p, &base, cached, clock::now())?;
        self.remember_plan_base(&base, graph);
        Ok(Some(data))
    }

    fn remember_plan_base(&mut self, base: &str, graph: Rc<Snapshot>) {
        self.plan_bases.retain(|(sha, _)| sha != base);
        self.plan_bases.insert(0, (base.to_string(), graph));
        self.plan_bases.truncate(MAX_PLAN_BASES);
    }

    /// True when the timeline is of the checkout now: git does not change the working tree, and HEAD and the branch
    /// are the ones of the last update.
    pub fn current(&self) -> bool {
        !self.retry
            && !self.git_busy()
            && self.git.head().is_ok_and(|h| h == self.head)
            && self.git.branch() == self.branch
    }

    /// Keeps the working tree now as a snapshot (the button on the page, or a hook). True when a snapshot was added.
    /// The caller does a tick first, so that the snapshot belongs to the HEAD of now. When the timeline is not of the
    /// checkout now (another branch that is not built yet, or git is busy), there is no snapshot: its parent would be
    /// the wrong commit.
    pub fn keep_snapshot(&mut self) -> Result<bool, Error> {
        if self.options.remote.is_some()
            || !self.current()
            || !self.data().sync.as_ref().is_some_and(|s| s.tail)
            || !self.work.keep()?
        {
            return Ok(false);
        }
        self.retry = true;
        self.update_local()?;
        self.retry = false;
        Ok(true)
    }

    /// Sets the local part of the timeline from HEAD and the snapshots, and makes the data again.
    fn update_local(&mut self) -> Result<(), Error> {
        let sync = self.sync()?;
        let branch = self.branch.clone().unwrap_or_else(|| "HEAD".into());
        let mut tail = Vec::new();
        let mut warnings = Vec::new();
        let mut diff_base = String::new();
        if sync.tail {
            let pr_head = sync.pr_head.clone();
            let base = pr_head.clone().unwrap_or_else(|| self.bottom.clone());
            diff_base = pr_head.unwrap_or_else(|| self.net_base.clone());
            let against = match &self.stack {
                Some(stack) => format!("#{}", stack[stack.len() - 1].number),
                None => self.base_used.clone().unwrap_or_default(),
            };
            check_local_count(self.git.first_parent_count(&base, &self.head)?, &self.branch, &against)?;
            for (sha, subject, body) in self.git.first_parent_messages(&base, &self.head)? {
                tail.push(TailPos { sha, subject, body, kind: "local", time: None });
            }
            if let Some(first) = tail.first()
                && self.git.parents(&first.sha)?.first() != Some(&base)
            {
                warnings.push(format!(
                    "The local commits do not start at {} (a merge?). The first step can show more.",
                    &base[..base.len().min(10)]
                ));
            }
            let mut previous = tail.last().map_or(base, |t| t.sha.clone());
            for (n, s) in self.work.kept().iter().enumerate() {
                let clock = clock::parse_iso(&s.time).map(clock::local_clock).unwrap_or_default();
                let body = self.git.changed_java(&previous, &s.sha)?;
                tail.push(TailPos {
                    sha: s.sha.clone(),
                    subject: format!("Snapshot {} · {clock}", n + 1),
                    body,
                    kind: "snapshot",
                    time: Some(s.time.clone()),
                });
                previous = s.sha.clone();
            }
            if let Some(live) = self.work.live() {
                tail.push(TailPos {
                    sha: live.sha.clone(),
                    subject: "Working tree (not kept yet)".into(),
                    body: self.git.changed_java(&previous, &live.sha)?,
                    kind: "live",
                    time: Some(live.time.clone()),
                });
            }
        }
        let timeline = self.timeline.as_mut().expect("the timeline is built");
        // Read the flow and proposal files again: an edit shows at the next update.
        timeline.set_flows(crate::flows::files(self.git.repo(), &self.flows_dir, None));
        self.proposal_files = crate::proposals::files_stamp(self.git.repo(), &self.proposals_dir);
        timeline.set_proposals(crate::proposals::read(
            &self.proposals_dir,
            &self.git,
            self.options.proposals.is_some(),
        ));
        timeline.set_local(&mut self.history, &branch, &diff_base, &tail, warnings, Some(sync))?;
        let mut data = timeline.data(&mut self.history, clock::now())?;
        data.stats.files_parsed = self.history.analyser.parsed.load(std::sync::atomic::Ordering::Relaxed);
        data.stats.files_from_cache = self.history.analyser.from_cache.load(std::sync::atomic::Ordering::Relaxed);
        self.data = Some(data);
        Ok(())
    }

    /// The checkout compared with the top pull request of the stack.
    fn sync(&self) -> Result<Sync, Error> {
        if let Some(source) = &self.options.remote {
            let what = match source {
                RemoteSource::Pr(n) => format!("#{n}"),
                RemoteSource::Branch(b) => format!("Branch {b}"),
            };
            return Ok(Sync {
                branch: self.branch.clone(),
                head: self.head.clone(),
                detached: false,
                state: "remote".into(),
                pr: self.stack.as_ref().and_then(|s| s.last()).map(|p| p.number),
                pr_head: None,
                ahead: 0,
                behind: 0,
                on_pr: None,
                // A branch with no pull request: its commits are the part after the base, as for a branch of the
                // user's (with no working tree here). With a pull request, the stack holds them.
                tail: matches!(source, RemoteSource::Branch(_)) && self.stack.is_none(),
                note: format!(
                    "{what} as on GitHub, in a clone of the cache of Larch. It does not change by itself: when GitHub \
                     changes, load the new version."
                ),
            });
        }
        let detached = self.branch.is_none();
        let place = match &self.branch {
            None => "HEAD (detached) ".to_string(),
            Some(b) => format!("Branch {b} "),
        };
        let Some(stack) = &self.stack else {
            let base = self.base_used.as_deref().unwrap_or("");
            return Ok(Sync {
                branch: self.branch.clone(),
                head: self.head.clone(),
                detached,
                state: "no-pr".into(),
                pr: None,
                pr_head: None,
                ahead: 0,
                behind: 0,
                on_pr: None,
                tail: self.options.local,
                note: format!("{place}has no open PR. Compared with {base}."),
            });
        };
        let top = &stack[stack.len() - 1];
        let on_pr = self.branch.as_ref().and_then(|b| stack.iter().find(|p| &p.head_ref_name == b)).map(|p| p.number);
        let pr_head = top.head_ref_oid.clone();
        let (mut ahead, mut behind) = (0, 0);
        let state = if self.head == pr_head {
            "same"
        } else {
            (behind, ahead) = self.git.ahead_behind(&pr_head, &self.head)?;
            match (behind, ahead) {
                (0, _) => "ahead",
                (_, 0) => "behind",
                _ if on_pr.is_none() => "unrelated",
                _ => "diverged",
            }
        };
        let pr = format!("#{}", top.number);
        let note = match state {
            "same" => format!("{place}is the same as {pr} on GitHub."),
            "ahead" => format!("{place}has {ahead} commit(s) that are not pushed to {pr}."),
            "behind" => match on_pr {
                Some(n) if n != top.number => format!(
                    "{place}is the branch of #{n}, below the top of the stack. Local changes are shown only on the \
                     branch of {pr}."
                ),
                _ => format!("{place}is {behind} commit(s) behind {pr} on GitHub. Pull to see local changes here."),
            },
            "diverged" => format!(
                "{place}and {pr} on GitHub have diverged ({ahead} local, {behind} on GitHub). Local changes are not \
                 shown."
            ),
            _ => format!("{place}is not a branch of this stack. Local changes are not shown."),
        };
        Ok(Sync {
            branch: self.branch.clone(),
            head: self.head.clone(),
            detached,
            state: state.into(),
            pr: Some(top.number),
            pr_head: Some(pr_head),
            ahead,
            behind,
            on_pr,
            tail: self.options.local && (state == "same" || state == "ahead"),
            note,
        })
    }
}

fn check_local_count(count: usize, branch: &Option<String>, base: &str) -> Result<(), Error> {
    if count > MAX_LOCAL_COMMITS {
        let name = branch.as_deref().unwrap_or("HEAD");
        return Err(
            format!("{name} has {count} commits since {base} (at most {MAX_LOCAL_COMMITS}). Use --base.").into()
        );
    }
    Ok(())
}

/// True when the stack on GitHub is not the one of the last build, or when the branch now has a pull request.
pub fn remote_changed(remote: &Remote) -> Result<bool, Error> {
    if let (Some((repo, head)), Some(branch)) = (&remote.branch_head, &remote.branch)
        && Git::new(repo).remote_head(branch)?.as_deref() != Some(head.as_str())
    {
        return Ok(true);
    }
    let Some(slug) = &remote.slug else { return Ok(false) };
    let Some(start) = remote.start else {
        return match &remote.branch {
            Some(branch) => Ok(github::open_pr_for_branch(slug, branch)?.is_some()),
            None => Ok(false),
        };
    };
    let open = github::list_open(slug, false)?;
    let now = github::stack(&open, start, slug, &remote.stops, &mut Vec::new())?;
    Ok(now.iter().map(|p| p.number).collect::<Vec<_>>() != remote.prs
        || now.iter().map(|p| &p.head_ref_oid).ne(remote.head_oids.iter()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{git, java};
    use larch_core::NoCache;
    use std::path::PathBuf;

    /// A repository with `main` (one commit) and `feat/a` (one more), and a live state built on `feat/a`, compared with
    /// `main`.
    fn setup() -> (tempfile::TempDir, PathBuf, Live<'static>) {
        let root = tempfile::tempdir().expect("a temp folder");
        let repo = root.path().join("repo");
        std::fs::create_dir(&repo).expect("the repo folder");
        git(&repo, &["init", "-q", "-b", "main"]);
        java(&repo, "Store", "");
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", "Base"]);
        git(&repo, &["switch", "-q", "-c", "feat/a"]);
        java(&repo, "Cache", "Store store;");
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", "Add a cache"]);
        let options = Options {
            pr: None,
            base: Some("main".into()),
            local: true,
            quiet: Duration::ZERO,
            proposals: None,
            remote: None,
            reload: None,
            progress: Default::default(),
        };
        let mut live = Live::new(&repo, &NoCache, options).expect("the live state");
        live.rebuild().expect("the first build");
        (root, repo, live)
    }

    /// The steps of a build, for the page that waits for the first: a branch with no pull request (no GitHub here),
    /// compared with its base. A parse this small is no step of its own. Each build starts the list again.
    #[test]
    fn a_build_names_its_steps_and_starts_them_again_each_time() {
        let (_root, _repo, mut live) = setup();
        let steps = ["Looking for a pull request of feat/a on GitHub", "Comparing with main", "Building the timeline"];
        assert_eq!(live.options.progress.seen().steps, steps);
        live.rebuild().expect("a second build");
        assert_eq!(live.options.progress.seen().steps, steps);
    }

    fn commit(repo: &Path, name: &str) -> String {
        java(repo, name, "");
        git(repo, &["add", "."]);
        git(repo, &["commit", "-q", "-m", &format!("Add {name}")]);
        git(repo, &["rev-parse", "HEAD"])
    }

    fn pr(number: u32, head: &str, oid: &str) -> Pr {
        Pr {
            number,
            title: format!("PR {number}"),
            head_ref_name: head.into(),
            head_ref_oid: oid.into(),
            base_ref_name: "main".into(),
            base_ref_oid: String::new(),
            state: "OPEN".into(),
            is_cross_repository: false,
            body: None,
        }
    }

    #[test]
    fn the_sync_state_compares_the_checkout_with_the_top_pull_request() {
        let (_root, repo, mut live) = setup();
        let pushed = git(&repo, &["rev-parse", "HEAD"]);
        let base = git(&repo, &["rev-parse", "main"]);
        let ahead = commit(&repo, "Index");
        git(&repo, &["switch", "-q", "-c", "feat/s", "main"]);
        let other = commit(&repo, "Other");
        live.stack = Some(vec![pr(1, "feat/z", "0".repeat(40).as_str()), pr(2, "feat/a", &pushed)]);
        let mut sync = |head: &str, branch: Option<&str>| {
            live.head = head.into();
            live.branch = branch.map(String::from);
            let s = live.sync().expect("the sync state");
            (s.state, s.ahead, s.behind, s.tail, s.detached, s.on_pr)
        };
        let same = sync(&pushed, Some("feat/a"));
        assert_eq!(same, ("same".into(), 0, 0, true, false, Some(2)));
        assert_eq!(sync(&ahead, Some("feat/a")), ("ahead".into(), 1, 0, true, false, Some(2)));
        assert_eq!(sync(&base, Some("feat/a")), ("behind".into(), 0, 1, false, false, Some(2)));
        assert_eq!(sync(&other, Some("feat/a")), ("diverged".into(), 1, 1, false, false, Some(2)));
        assert_eq!(sync(&other, Some("feat/s")), ("unrelated".into(), 1, 1, false, false, None));
        assert_eq!(sync(&pushed, None), ("same".into(), 0, 0, true, true, None));
        let mut note = |head: &str, branch: Option<&str>| {
            live.head = head.into();
            live.branch = branch.map(String::from);
            live.sync().expect("the sync state").note
        };
        assert_eq!(note(&ahead, Some("feat/a")), "Branch feat/a has 1 commit(s) that are not pushed to #2.");
        assert_eq!(
            note(&base, Some("feat/a")),
            "Branch feat/a is 1 commit(s) behind #2 on GitHub. Pull to see local changes here."
        );
        assert_eq!(
            note(&base, Some("feat/z")),
            "Branch feat/z is the branch of #1, below the top of the stack. Local changes are shown only on the branch of #2."
        );
        assert_eq!(note(&pushed, None), "HEAD (detached) is the same as #2 on GitHub.");
    }

    #[test]
    fn nothing_moves_while_git_changes_the_working_tree() {
        let (_root, repo, mut live) = setup();
        git(&repo, &["switch", "-q", "main"]);
        let git_dir = repo.join(".git");
        for busy in ["index.lock", "rebase-merge", "rebase-apply"] {
            let path = git_dir.join(busy);
            if busy == "index.lock" {
                std::fs::write(&path, "").expect("the lock");
            } else {
                std::fs::create_dir(&path).expect("the rebase folder");
            }
            assert!(!live.needs_rebuild(), "{busy}");
            assert!(!live.current(), "{busy}");
            assert!(!live.tick().expect("a tick"), "{busy}");
            if busy == "index.lock" {
                std::fs::remove_file(&path).expect("the lock goes");
            } else {
                std::fs::remove_dir(&path).expect("the rebase folder goes");
            }
            assert!(live.needs_rebuild(), "after {busy}");
        }
    }

    #[test]
    fn a_failed_build_waits_before_it_tries_the_same_branch_again() {
        let (_root, repo, mut live) = setup();
        git(&repo, &["switch", "-q", "--orphan", "lone"]);
        commit(&repo, "Lone");
        assert!(live.needs_rebuild());
        assert!(live.rebuild().is_err(), "the branch has no merge base with main");
        assert!(!live.needs_rebuild(), "the same branch waits");
        let (branch, at) = live.failed.clone().expect("the failure");
        live.failed = Some((branch, at.checked_sub(RETRY + Duration::from_secs(1)).expect("an earlier time")));
        assert!(live.needs_rebuild(), "after the wait");
        live.failed = Some((Some("other".into()), Instant::now()));
        assert!(live.needs_rebuild(), "another branch does not wait");
    }

    #[test]
    fn a_failed_local_update_is_tried_again_at_the_next_tick() {
        let (_root, repo, mut live) = setup();
        let state = repo.join(".git/larch/worktree");
        std::fs::remove_dir_all(&state).expect("the state folder goes");
        std::fs::write(&state, "").expect("a file where the folder was");
        let head = commit(&repo, "Index");
        assert!(live.tick().is_err(), "the snapshot index cannot be made");
        assert!(!live.current());
        std::fs::remove_file(&state).expect("the file goes");
        assert!(live.tick().expect("a tick"), "the update runs again");
        assert_eq!(live.data().positions.last().map(|p| p.sha.as_str()), Some(head.as_str()));
        assert!(live.current());
    }

    #[test]
    fn a_snapshot_needs_the_timeline_of_the_checkout_now() {
        let (_root, repo, mut live) = setup();
        java(&repo, "Index", "");
        git(&repo, &["switch", "-q", "main"]);
        assert!(!live.keep_snapshot().expect("a snapshot"), "another branch: no snapshot");
        git(&repo, &["switch", "-q", "feat/a"]);
        assert!(live.keep_snapshot().expect("a snapshot"));
        let head = commit(&repo, "Writer");
        java(&repo, "Other", "");
        assert!(!live.keep_snapshot().expect("a snapshot"), "a new HEAD: no snapshot before a tick");
        assert!(live.tick().expect("a tick"));
        assert!(live.keep_snapshot().expect("a snapshot"));
        let kept = &live.work.kept()[0];
        assert_eq!(git(&repo, &["rev-parse", &format!("{}^", kept.sha)]), head, "its parent is the new HEAD");
    }

    /// `setup`, with `n` commits that are not pushed.
    fn setup_with_commits(n: usize) -> (tempfile::TempDir, PathBuf, Live<'static>) {
        let root = tempfile::tempdir().expect("a temp folder");
        let repo = root.path().join("repo");
        std::fs::create_dir(&repo).expect("the repo folder");
        git(&repo, &["init", "-q", "-b", "main"]);
        java(&repo, "Store", "");
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", "Base"]);
        git(&repo, &["switch", "-q", "-c", "feat/a"]);
        for i in 0..n {
            commit(&repo, &format!("C{i}"));
        }
        let options = Options {
            pr: None,
            base: Some("main".into()),
            local: true,
            quiet: Duration::ZERO,
            proposals: None,
            remote: None,
            reload: None,
            progress: Default::default(),
        };
        let mut live = Live::new(&repo, &NoCache, options).expect("the live state");
        live.rebuild().expect("the first build");
        (root, repo, live)
    }

    /// The git processes that one update of the working tree starts, after one update that warmed the caches.
    fn processes_of_an_edit(n: usize) -> usize {
        let (_root, repo, mut live) = setup_with_commits(n);
        java(&repo, "Edit", "int a;");
        assert!(live.tick().expect("tick"), "the first edit shows");
        java(&repo, "Edit", "int a; int b;");
        let before = crate::git::started();
        assert!(live.tick().expect("tick"), "the second edit shows");
        crate::git::started() - before
    }

    /// Git answers for a commit never change, so an update asks about the new commit only: the number of processes
    /// does not grow with the number of commits that are not pushed.
    #[test]
    fn an_update_of_the_working_tree_starts_no_git_process_for_each_local_commit() {
        let few = processes_of_an_edit(2);
        let many = processes_of_an_edit(12);
        assert_eq!(many, few, "2 local commits: {few} processes, 12 local commits: {many}");
        assert!(few <= 16, "an update starts {few} git processes");
    }

    /// The git processes of one update of the working tree, after `k` kept snapshots on a branch with 3 local commits.
    fn processes_of_an_edit_after_snapshots(k: usize) -> usize {
        let (_root, repo, mut live) = setup_with_commits(3);
        for i in 0..k {
            java(&repo, "Snap", &format!("int a{i};"));
            assert!(live.tick().expect("tick"), "an edit shows");
            assert!(live.keep_snapshot().expect("keep"), "snapshot {i} is kept");
        }
        java(&repo, "Edit", "int a;");
        assert!(live.tick().expect("tick"), "an edit shows");
        java(&repo, "Edit", "int a; int b;");
        let before = crate::git::started();
        assert!(live.tick().expect("tick"), "the next edit shows");
        crate::git::started() - before
    }

    /// Each kept snapshot names its changed Java files in every update: git answers that once for each snapshot.
    #[test]
    fn an_update_of_the_working_tree_starts_no_git_process_for_each_kept_snapshot() {
        let few = processes_of_an_edit_after_snapshots(1);
        let many = processes_of_an_edit_after_snapshots(5);
        assert_eq!(many, few, "1 kept snapshot: {few} processes, 5 kept snapshots: {many}");
    }
}
