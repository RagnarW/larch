//! The timeline of a stack of pull requests: positions, change events, edge intervals, and selections with their
//! touched, related and context types. The format is in `docs/plan.md` ("The timeline format").

use crate::changes::{Change, ChangeKind, diff};
use crate::flow::{self, FlowFiles, Window};
use crate::proposal::{self, Loaded};
use crate::rank::Ranker;
use crate::{Error, Snapshot, Type};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::rc::Rc;

pub const FORMAT_VERSION: u32 = 1;
/// The number of context types of a selection.
pub const CONTEXT_SIZE: usize = 15;

// ---------------------------------------------------------------- input

/// A pull request of a stack, bottom first.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Pr {
    pub number: u32,
    pub title: String,
    pub head_ref_name: String,
    pub head_ref_oid: String,
    pub base_ref_name: String,
    pub base_ref_oid: String,
    pub state: String,
    pub is_cross_repository: bool,
    /// The description, as written on GitHub.
    pub body: Option<String>,
}

/// What the timeline needs from the repository. A snapshot is the result of the analyser at one commit.
pub trait History {
    fn snapshot(&mut self, commit: &str) -> Result<Rc<Snapshot>, Error>;
    /// The files that git sees as renamed: old path → new path.
    fn renames(&mut self, from: &str, to: &str) -> Result<BTreeMap<String, String>, Error>;
    fn parents(&mut self, commit: &str) -> Result<Vec<String>, Error>;
    fn merge_base(&mut self, a: &str, b: &str) -> Result<String, Error>;
    fn is_ancestor(&mut self, ancestor: &str, descendant: &str) -> Result<bool, Error>;
    /// The commits on the first-parent chain from `from` (not included) to `to` (included), oldest first.
    fn first_parent_chain(&mut self, from: &str, to: &str) -> Result<Vec<String>, Error>;
    /// The subject and the body of the commit message.
    fn message(&mut self, commit: &str) -> Result<(String, String), Error>;
    /// The blob of each file of a commit, by path.
    fn blobs(&mut self, commit: &str) -> Result<HashMap<String, String>, Error>;
    /// The commits that changed `files`, for the git log arguments `range`, newest first.
    fn log(&mut self, files: &BTreeSet<String>, range: &[String]) -> Result<Vec<flow::Logged>, Error>;
    fn has_commit(&mut self, commit: &str) -> bool;
    /// The commit time of a commit, as an ISO time with its offset.
    fn commit_time(&mut self, commit: &str) -> Result<String, Error>;
}

/// One pull request on the timeline. `base` is the merge base with the head of the pull request below: the start of
/// the net diff. `chain_base` is the first parent of the first commit: where the commit steps start.
#[derive(Clone, Debug)]
pub struct Segment {
    pub pr: Pr,
    pub base: String,
    pub chain_base: String,
    pub commits: Vec<String>,
    pub linear_with_below: bool,
    pub merge_commits: Vec<String>,
}

/// One segment for each pull request, from the head commits.
pub fn segments(
    history: &mut dyn History,
    bottom_base: &str,
    prs: &[Pr],
    warnings: &mut Vec<String>,
) -> Result<Vec<Segment>, Error> {
    let mut segments = Vec::new();
    let mut below = bottom_base.to_string();
    let mut previous_head: Option<String> = None;
    for pr in prs {
        let head = pr.head_ref_oid.clone();
        let base = history.merge_base(&below, &head)?;
        let linear = match &previous_head {
            None => true,
            Some(p) => history.is_ancestor(p, &head)?,
        };
        if !linear {
            warnings.push(format!(
                "#{} does not contain the current head of the PR below it (not restacked). It is shown against its \
                 own base {}.",
                pr.number,
                short(&base)
            ));
        }
        let commits = history.first_parent_chain(&base, &head)?;
        let mut merges = Vec::new();
        for c in &commits {
            if history.parents(c)?.len() > 1 {
                merges.push(c.clone());
            }
        }
        if !merges.is_empty() {
            let shown: Vec<&str> = merges.iter().map(|m| short(m)).collect();
            warnings.push(format!(
                "#{} has {} merge commit(s): [{}]. Their steps show only what the merge changed itself, not what came \
                 in from the other branch.",
                pr.number,
                merges.len(),
                shown.join(", ")
            ));
        }
        let chain_base = match commits.first() {
            None => base.clone(),
            Some(first) => history.parents(first)?.into_iter().next().unwrap_or_else(|| base.clone()),
        };
        segments.push(Segment {
            pr: pr.clone(),
            base,
            chain_base,
            commits,
            linear_with_below: linear,
            merge_commits: merges,
        });
        below = head.clone();
        previous_head = Some(head);
    }
    Ok(segments)
}

fn short(sha: &str) -> &str {
    &sha[..sha.len().min(10)]
}

// ---------------------------------------------------------------- output

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Data {
    pub format_version: u32,
    pub key: Key,
    pub generated_at: String,
    pub warnings: Vec<String>,
    pub prs: Vec<PrInfo>,
    pub positions: Vec<Pos>,
    pub modules: Vec<String>,
    pub types: Vec<TypeInfo>,
    pub changes: Vec<ChangeEvent>,
    pub edges: Vec<EdgeInfo>,
    pub selections: BTreeMap<String, Selection>,
    pub stats: Stats,
    /// The checkout compared with the stack. Only in live mode.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sync: Option<Sync>,
    /// One entry for each flow file.
    pub flows: Vec<flow::Entry>,
    /// The bound proposal and its compare with the code, or the proposal of a plan view.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proposal: Option<proposal::Section>,
    /// All proposals, for the list on the page. None when there are none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proposals: Option<Vec<proposal::Summary>>,
}

/// The proposals for [`Timeline::data`], as the caller read them. `checked_out`: the branch that a proposal binds to
/// when the timeline has no sync state. `top_pr`: a proposal also binds to the head branch of the top pull request.
pub struct Proposals {
    pub all: Vec<Loaded>,
    /// One for each proposal that cannot be read.
    pub warnings: Vec<String>,
    pub checked_out: Option<String>,
    pub top_pr: bool,
}

/// The checkout compared with the top pull request of the stack. `state`: `same`, `ahead`, `behind`, `diverged`,
/// `unrelated` (HEAD does not share the commits of the pull request), or `no-pr` (a local branch only). `on_pr`: the
/// pull request whose head branch is checked out. `tail`: the local segment is on the timeline.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Sync {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    pub head: String,
    pub detached: bool,
    pub state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pr: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pr_head: Option<String>,
    pub ahead: usize,
    pub behind: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on_pr: Option<u32>,
    pub tail: bool,
    pub note: String,
}

/// A position of the local part: a commit that is not pushed (kind `local`), a kept snapshot (`snapshot`), or the
/// working tree now (`live`).
#[derive(Clone, Debug, PartialEq)]
pub struct TailPos {
    pub sha: String,
    pub subject: String,
    pub body: String,
    pub kind: &'static str,
    pub time: Option<String>,
}

/// Identifies one version of one stack.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Key {
    pub repo: String,
    pub base_oid: String,
    pub prs: Vec<u32>,
    pub head_oids: Vec<String>,
}

/// One segment of the timeline. Kind `pr`: a pull request. Kind `local` (number [`LOCAL`]): commits that are not
/// pushed. Kind `worktree` (number [`WORKTREE`]): snapshots of the working tree after HEAD.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PrInfo {
    pub number: i64,
    pub kind: String,
    pub title: String,
    pub url: String,
    pub head_ref_name: String,
    pub head_oid: String,
    pub segment_base: String,
    pub linear: bool,
    pub first_pos: usize,
    pub last_pos: usize,
    pub merge_commits: usize,
    pub description: String,
    /// A pull request from a fork: its head branch is a branch of the fork, not of this repository.
    #[serde(skip)]
    pub fork: bool,
}

/// The number of the segment of local commits that are not pushed. Pull request numbers start at 1.
pub const LOCAL: i64 = 0;
/// The number of the working-tree segment: snapshots after HEAD.
pub const WORKTREE: i64 = -1;

/// One position: the source tree at one commit. `pr` is the segment of the step into it. `kind`: `base` (position 0),
/// `commit` (a commit of a pull request), `local` (a commit that is not pushed), `snapshot` (a kept snapshot of the
/// working tree), `live` (the working tree now). `time`: when a snapshot was taken.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Pos {
    pub pos: usize,
    pub sha: String,
    pub subject: String,
    pub body: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pr: Option<i64>,
    pub pr_boundary: bool,
    pub break_before: bool,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct TypeInfo {
    pub id: usize,
    pub fqn: String,
    pub name: String,
    pub kind: String,
    pub module: usize,
    pub test: bool,
}

/// A change in the step from position `pos - 1` to `pos`.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeEvent {
    pub pos: usize,
    #[serde(rename = "type")]
    pub ty: usize,
    pub kind: ChangeKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub moved_from: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub members: Option<Vec<String>>,
}

/// `[from, to)`: the edge exists from position `from` up to `to`, not included. No `to`: it exists at the end.
#[derive(Clone, Debug, Serialize)]
pub struct Interval {
    pub from: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<usize>,
    pub kind: u8,
}

#[derive(Clone, Debug, Serialize)]
pub struct EdgeInfo {
    pub source: usize,
    pub target: usize,
    pub intervals: Vec<Interval>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Ranked {
    #[serde(rename = "type")]
    pub ty: usize,
    pub score: f64,
}

/// An unchanged type at the other end of edges that touched types added or removed.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Related {
    #[serde(rename = "type")]
    pub ty: usize,
    pub score: f64,
    pub state: &'static str,
    pub started_by: Vec<usize>,
    pub stopped_by: Vec<usize>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Selection {
    pub id: String,
    pub label: String,
    pub from: usize,
    pub to: usize,
    pub touched: Vec<usize>,
    pub related: Vec<Related>,
    pub context: Vec<Ranked>,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Stats {
    pub types_in_index: usize,
    pub edges_in_index: usize,
    pub files_parsed: usize,
    pub files_from_cache: usize,
    pub index_millis: u64,
}

// ---------------------------------------------------------------- building

/// Builds the timeline of a stack, with no local part. `generated_at` is the time of the build; the stats about files
/// and time are the caller's.
pub fn build(
    history: &mut dyn History,
    repo: &str,
    prs: &[Pr],
    mut warnings: Vec<String>,
    generated_at: String,
) -> Result<Data, Error> {
    let first = prs.first().ok_or("the stack has no pull requests")?;
    let segments = segments(history, &first.base_ref_oid, prs, &mut warnings)?;
    let (bottom, net_base) = (segments[0].chain_base.clone(), segments[0].base.clone());
    Timeline::remote(history, repo, &segments, &bottom, &net_base, warnings)?.data(history, generated_at)
}

/// A timeline that can grow at the end. The remote part (the pull requests) is built once; the local part (commits
/// that are not pushed, then snapshots of the working tree) can change, and only its new positions are built.
pub struct Timeline {
    b: Builder,
    repo: String,
    remote_prs: Vec<PrInfo>,
    /// The numbers of the pull requests, for the key.
    remote_numbers: Vec<u32>,
    pr_selections: Vec<Selection>,
    remote_warnings: Vec<String>,
    /// Where the net diff of the whole timeline starts.
    first_base: String,
    /// The head of the branch the bottom pull request merges into: the whole timeline starts at its merge base with
    /// the top.
    base_tip: String,
    /// The last position of the remote part.
    remote_end: usize,
    local_info: Option<PrInfo>,
    worktree_info: Option<PrInfo>,
    local_base: String,
    /// The last local commit, or the last remote position when there is none: where the working tree starts.
    commit_end: usize,
    /// The selection of the local commits, with the range it was built for. The commits do not change while the
    /// working tree does.
    cached_local: Option<(String, Selection)>,
    local_warnings: Vec<String>,
    sync: Option<Sync>,
    /// The flow files, read again by the caller before each [`Timeline::data`]. None: no flows section entries.
    flows: Option<FlowFiles>,
    /// The proposals, read again by the caller before each [`Timeline::data`].
    proposals: Option<Proposals>,
    /// The proposal of a plan view: [`Timeline::data`] appends one position for each of its versions.
    pinned: Option<Loaded>,
}

impl Timeline {
    /// The flow files for the next [`Timeline::data`].
    pub fn set_flows(&mut self, flows: FlowFiles) {
        self.flows = Some(flows);
    }

    /// The graph of position 0, for a plan view on the same base.
    pub fn base_graph(&self) -> Rc<Snapshot> {
        self.b.kept[&0].clone()
    }

    /// The proposals for the next [`Timeline::data`].
    pub fn set_proposals(&mut self, proposals: Proposals) {
        self.proposals = Some(proposals);
    }

    /// A plan view: position 0 at `base` (the base of the version that counts), then one position for each version of
    /// the proposal, each drawn on that base. It has a `proposal` section with no compare, and no flows and no list.
    /// `base_graph`: the graph of `base` when the caller has it (building it on a large tree takes seconds). Gives the
    /// timeline and the graph of `base`.
    pub fn plan(
        history: &mut dyn History,
        repo: &str,
        p: Loaded,
        base: &str,
        base_graph: Option<Rc<Snapshot>>,
        generated_at: String,
    ) -> Result<(Data, Rc<Snapshot>), Error> {
        let mut b = Builder::default();
        let pos = b.position(history, 0, base, None, false, "base")?;
        let graph = match base_graph {
            Some(g) => g,
            None => history.snapshot(base)?,
        };
        b.kept.insert(0, graph.clone());
        b.push(pos, graph.clone(), None);
        let mut t = Timeline {
            b,
            repo: repo.to_string(),
            remote_prs: Vec::new(),
            remote_numbers: Vec::new(),
            pr_selections: Vec::new(),
            remote_warnings: Vec::new(),
            first_base: base.to_string(),
            base_tip: base.to_string(),
            remote_end: 0,
            local_info: None,
            worktree_info: None,
            local_base: String::new(),
            commit_end: 0,
            cached_local: None,
            local_warnings: Vec::new(),
            sync: None,
            flows: None,
            proposals: None,
            pinned: Some(p),
        };
        Ok((t.data(history, generated_at)?, graph))
    }

    /// The positions of the pull requests in `segments`, from `bottom` (the parent of the first commit). With no
    /// segments (a branch with no pull request), the timeline has only position 0 at `bottom`, and the local part
    /// follows. `net_base`: where the net diff starts (the merge base); it differs from `bottom` when the branch merged
    /// its base branch in.
    pub fn remote(
        history: &mut dyn History,
        repo: &str,
        segments: &[Segment],
        bottom: &str,
        net_base: &str,
        mut warnings: Vec<String>,
    ) -> Result<Timeline, Error> {
        let mut b = Builder::default();

        // 1. Positions.
        let mut planned = vec![b.position(history, 0, bottom, None, false, "base")?];
        let mut segment_base_pos: HashMap<u32, usize> = HashMap::new();
        let mut infos: Vec<PrInfo> = Vec::new();
        for s in segments {
            let pr = &s.pr;
            let mut base_pos = planned.len() - 1;
            if s.chain_base != planned[base_pos].sha {
                // Not restacked on the pull request below: the steps of this one start from another commit.
                base_pos = planned.len();
                planned.push(b.position(history, base_pos, &s.chain_base, Some(pr.number.into()), true, "commit")?);
            }
            segment_base_pos.insert(pr.number, base_pos);
            for commit in &s.commits {
                let pos = planned.len();
                planned.push(b.position(history, pos, commit, Some(pr.number.into()), false, "commit")?);
            }
            let last = planned.len() - 1;
            if s.commits.is_empty() {
                warnings.push(format!("#{} has no commits of its own.", pr.number));
            } else {
                planned[last].pr_boundary = true;
            }
            infos.push(PrInfo {
                number: pr.number.into(),
                kind: "pr".into(),
                title: pr.title.clone(),
                url: format!("https://github.com/{repo}/pull/{}", pr.number),
                head_ref_name: pr.head_ref_name.clone(),
                head_oid: pr.head_ref_oid.clone(),
                segment_base: s.base.clone(),
                linear: s.linear_with_below,
                first_pos: base_pos + 1,
                last_pos: last,
                merge_commits: s.merge_commits.len(),
                description: pr.body.clone().unwrap_or_default(),
                fork: pr.is_cross_repository,
            });
        }
        let mut keep: HashSet<usize> = segment_base_pos.values().copied().collect();
        keep.extend(infos.iter().map(|p| p.last_pos));
        keep.insert(0);

        // 2. One pass over all positions: change events, commit selections, and the edge maps that changed.
        for p in planned {
            let pos = p.pos;
            b.append(history, p)?;
            if keep.contains(&pos) {
                let last = b.last.clone().expect("a position was added");
                b.kept.insert(pos, last);
            }
        }

        // 3. One selection for each pull request. The net diff starts at the merge base, as on GitHub.
        let mut pr_selections = Vec::new();
        for (info, s) in infos.iter().zip(segments) {
            let from = segment_base_pos[&s.pr.number];
            let start =
                if s.base == b.positions[from].sha { b.kept[&from].clone() } else { history.snapshot(&s.base)? };
            let end = b.kept[&info.last_pos].clone();
            let changes = diff(&start, &end, &history.renames(&s.base, &info.head_oid)?);
            let id = format!("pr:{}", info.number);
            let label = format!("#{} {}", info.number, info.title);
            pr_selections.push(b.selection(&id, &label, (from, info.last_pos), &start, &end, &changes));
        }
        let remote_end = b.positions.len() - 1;
        Ok(Timeline {
            b,
            repo: repo.to_string(),
            remote_numbers: segments.iter().map(|s| s.pr.number).collect(),
            remote_prs: infos,
            pr_selections,
            remote_warnings: warnings,
            first_base: segments.first().map_or(net_base, |s| s.base.as_str()).to_string(),
            base_tip: segments.first().map_or(net_base, |s| s.pr.base_ref_oid.as_str()).to_string(),
            remote_end,
            local_info: None,
            worktree_info: None,
            local_base: String::new(),
            commit_end: remote_end,
            cached_local: None,
            local_warnings: Vec::new(),
            sync: None,
            flows: None,
            proposals: None,
            pinned: None,
        })
    }

    /// Sets the local part after the pull requests: `tail` holds the commits that are not pushed, then the snapshots
    /// of the working tree. Positions that are there already with the same SHA stay; only the rest is built. `base`:
    /// where the net diff of the local commits starts (the head of the top pull request, or the merge base).
    pub fn set_local(
        &mut self,
        history: &mut dyn History,
        branch: &str,
        base: &str,
        tail: &[TailPos],
        warnings: Vec<String>,
        sync: Option<Sync>,
    ) -> Result<(), Error> {
        self.sync = sync;
        let mut keep_up_to = self.remote_end;
        for (i, want) in tail.iter().enumerate() {
            let pos = self.remote_end + 1 + i;
            let Some(have) = self.b.positions.get(pos) else { break };
            if have.sha != want.sha {
                break;
            }
            if have.kind != want.kind || have.time != want.time || have.subject != want.subject {
                // The same tree, for example the live snapshot that was just kept: only the label changes.
                self.b.relabel(pos, want);
            }
            keep_up_to = pos;
        }
        self.b.truncate(history, keep_up_to + 1)?;
        for want in &tail[keep_up_to - self.remote_end..] {
            let pos = self.b.positions.len();
            self.b.append(history, tail_position(pos, want))?;
            let last = self.b.last.clone().expect("a position was added");
            self.b.tail_graphs.insert(pos, last);
        }
        let commits = tail.iter().filter(|w| w.kind == "local").count();
        self.commit_end = self.remote_end + commits;
        let size = self.b.positions.len();
        let commit_end = self.commit_end;
        // Keep the graphs of the last two positions (a new live snapshot replaces the last one) and of the last
        // commit (the start of the working tree).
        self.b.tail_graphs.retain(|&p, _| p + 2 >= size || p == commit_end);
        self.local_base = base.to_string();
        let top = size - 1;
        let mut merges = 0;
        for w in tail.iter().filter(|w| w.kind == "local") {
            if history.parents(&w.sha)?.len() > 1 {
                merges += 1;
            }
        }
        let title =
            if self.remote_prs.is_empty() { format!("Commits on {branch}") } else { "Commits not pushed".into() };
        self.local_info = (commits > 0).then(|| PrInfo {
            number: LOCAL,
            kind: "local".into(),
            title,
            url: String::new(),
            head_ref_name: branch.to_string(),
            head_oid: self.b.positions[commit_end].sha.clone(),
            segment_base: base.to_string(),
            linear: true,
            first_pos: self.remote_end + 1,
            last_pos: commit_end,
            merge_commits: merges,
            description: String::new(),
            fork: false,
        });
        self.worktree_info = (top != commit_end).then(|| PrInfo {
            number: WORKTREE,
            kind: "worktree".into(),
            title: "Working tree (not committed)".into(),
            url: String::new(),
            head_ref_name: branch.to_string(),
            head_oid: self.b.positions[top].sha.clone(),
            segment_base: self.b.positions[commit_end].sha.clone(),
            linear: true,
            first_pos: commit_end + 1,
            last_pos: top,
            merge_commits: 0,
            description: String::new(),
            fork: false,
        });
        self.local_warnings = warnings;
        Ok(())
    }

    /// The timeline format for the positions now. Builds the selections of the local part and of the whole again.
    pub fn data(&mut self, history: &mut dyn History, generated_at: String) -> Result<Data, Error> {
        let top = self.b.positions.len() - 1;
        let mut prs = self.remote_prs.clone();
        let mut selections: BTreeMap<String, Selection> =
            self.pr_selections.iter().map(|s| (s.id.clone(), s.clone())).collect();
        if let Some(local) = self.local_info.clone() {
            let end_sha = self.b.positions[self.commit_end].sha.clone();
            let range = format!("{}>{end_sha}", self.local_base);
            if self.cached_local.as_ref().is_none_or(|(r, _)| *r != range) {
                let from = self.remote_end;
                let start = if self.local_base == self.b.positions[from].sha {
                    self.b.graph_at(history, from)?
                } else {
                    history.snapshot(&self.local_base)?
                };
                let end = self.b.graph_at(history, self.commit_end)?;
                let changes = diff(&start, &end, &history.renames(&self.local_base, &end_sha)?);
                let id = format!("pr:{LOCAL}");
                let selection = self.b.selection(&id, &local.title, (from, self.commit_end), &start, &end, &changes);
                self.cached_local = Some((range, selection));
            }
            let (_, selection) = self.cached_local.as_ref().expect("the local selection was built");
            selections.insert(selection.id.clone(), selection.clone());
            prs.push(local);
        }
        if let Some(worktree) = self.worktree_info.clone() {
            let start = self.b.graph_at(history, self.commit_end)?;
            let end = self.b.last.clone().expect("the timeline has a position");
            let renames = history.renames(&self.b.positions[self.commit_end].sha, &self.b.positions[top].sha)?;
            let changes = diff(&start, &end, &renames);
            let id = format!("pr:{WORKTREE}");
            let selection = self.b.selection(&id, "Working tree", (self.commit_end, top), &start, &end, &changes);
            selections.insert(id, selection);
            prs.push(worktree);
        }

        // The whole timeline, from the merge base of the base branch with the top. Also with no changes (top 0, a
        // clean branch at its base): the page then shows an empty map, not an error.
        let last = self.b.last.clone().expect("the timeline has a position");
        let whole_base = if top > 0 {
            history.merge_base(&self.base_tip, &self.b.positions[top].sha)?
        } else {
            self.b.positions[0].sha.clone()
        };
        // The range starts at the last position at the merge base. A pull request that is not restacked, but put on a
        // newer commit of the base branch, starts at that commit: the steps before it are not in the net diff, and
        // the jump to that commit holds the changes of the base branch, which the page must not show.
        let whole_from = self.b.positions[..=top].iter().rposition(|p| p.sha == whole_base);
        let whole_start = match whole_from {
            Some(pos) => self.b.graph_at(history, pos)?,
            None => history.snapshot(&whole_base)?,
        };
        let renames = if top > 0 { history.renames(&whole_base, &self.b.positions[top].sha)? } else { BTreeMap::new() };
        let whole_changes = diff(&whole_start, &last, &renames);
        let label = if self.remote_prs.is_empty() { "Whole branch" } else { "Whole stack" };
        let range = (whole_from.unwrap_or(0), top);
        let whole = self.b.selection("whole", label, range, &whole_start, &last, &whole_changes);
        selections.insert(whole.id.clone(), whole);
        let mut warnings = self.remote_warnings.clone();
        warnings.extend(self.local_warnings.iter().cloned());

        // The proposal: a plan view gets the positions of its versions; else the bound proposal gives the compare.
        let (mut section, mut list) = (None, None);
        if let Some(p) = self.pinned.clone() {
            section = Some(p.section(BTreeMap::new(), false));
            self.append_plan(&p, &mut selections);
        } else if let Some(input) = self.proposals.take() {
            warnings.extend(input.warnings.iter().cloned());
            let mut branches = BTreeSet::new();
            if let Some(b) = self.sync.as_ref().map_or(input.checked_out.clone(), |s| s.branch.clone()) {
                branches.insert(b);
            }
            // The head branch of a pull request from a fork has a name of the fork: a proposal of this repository
            // with the same branch name is not for it.
            if input.top_pr
                && let Some(top) = self.remote_prs.last().filter(|top| !top.fork)
            {
                branches.insert(top.head_ref_name.clone());
            }
            let bound = proposal::bind(&input.all, &branches);
            list = proposal::list(&input.all, bound);
            if let Some(i) = bound {
                let compare = self.compare(history, &input.all[i], &whole_base, &whole_start, &whole_changes)?;
                section = Some(input.all[i].section(compare, true));
            }
            self.proposals = Some(input);
        }
        for s in &self.b.commit_selections {
            selections.insert(s.id.clone(), s.clone());
        }

        let changes: Vec<ChangeEvent> = self.b.changes_at.iter().flatten().cloned().collect();
        let touched: HashSet<String> = self.b.touched_at.iter().flatten().cloned().collect();
        let base = self.b.kept[&0].clone();
        let edges = self.b.edge_intervals(&base, &touched);
        let stats = Stats {
            types_in_index: last.types.len(),
            edges_in_index: last.edges.values().map(BTreeMap::len).sum(),
            ..Stats::default()
        };
        let key = Key {
            repo: self.repo.clone(),
            base_oid: self.b.positions[0].sha.clone(),
            prs: self.remote_numbers.clone(),
            head_oids: self.remote_prs.iter().map(|p| p.head_oid.clone()).collect(),
        };
        let flows = match &self.flows {
            // No flow files: no window either, so no call to git.
            Some(f) if !f.files.is_empty() => {
                let window = match &f.window {
                    Some(w) => w.clone(),
                    None => Window {
                        since: flow::months_before(&history.commit_time(&self.first_base)?, flow::WINDOW_MONTHS)?,
                        until: self.first_base.clone(),
                    },
                };
                let types = &self.b.types;
                let touched: BTreeMap<String, HashSet<String>> = selections
                    .iter()
                    .map(|(id, s)| (id.clone(), s.touched.iter().map(|&t| types[t].fqn.clone()).collect()))
                    .collect();
                let kept = self.b.kept.clone();
                let b = &mut self.b;
                flow::section(history, &f.files, &window, &kept, &touched, &mut |t| b.type_id(t), &mut warnings)?
            }
            _ => Vec::new(),
        };
        let data = Data {
            format_version: FORMAT_VERSION,
            key,
            generated_at,
            warnings,
            prs,
            positions: self.b.positions.clone(),
            modules: self.b.modules.clone(),
            types: self.b.types.clone(),
            changes,
            edges,
            selections,
            stats,
            sync: self.sync.clone(),
            flows,
            proposal: section,
            proposals: list,
        };
        // The positions of a plan view are built again at each call.
        self.b.truncate(history, top + 1)?;
        Ok(data)
    }

    /// The compare of proposal `p` with the code: `whole` compares all items with the whole range. With a split,
    /// slice n matches the n-th pull request, and `pr:N` compares the items of slices 1..n with the range from the
    /// merge base of that pull request (most often the whole start) to its head.
    fn compare(
        &mut self,
        history: &mut dyn History,
        p: &Loaded,
        whole_base: &str,
        whole_start: &Rc<Snapshot>,
        whole_changes: &[Change],
    ) -> Result<BTreeMap<String, proposal::Compare>, Error> {
        let last = self.b.last.clone().expect("the timeline has a position");
        let mut out = BTreeMap::new();
        let whole = proposal::compare(p.items(), whole_start, &last, whole_changes);
        out.insert("whole".to_string(), self.compare_ids(&whole, whole_start, &last));
        let slices = p.version.split.as_ref().map_or(0, |s| s.len().min(self.remote_prs.len()));
        for n in 1..=slices {
            let (number, last_pos) = (self.remote_prs[n - 1].number, self.remote_prs[n - 1].last_pos);
            let end = self.b.kept[&last_pos].clone();
            let head = self.b.positions[last_pos].sha.clone();
            // A pull request below one that is not restacked can be on another commit of the base branch: it starts
            // at its own merge base, so that the changes on the base branch do not show as its changes.
            let base = history.merge_base(&self.base_tip, &head)?;
            let start = if base == whole_base {
                whole_start.clone()
            } else {
                match self.b.positions[..=last_pos].iter().rposition(|p| p.sha == base) {
                    Some(pos) => self.b.graph_at(history, pos)?,
                    None => history.snapshot(&base)?,
                }
            };
            let changes = diff(&start, &end, &history.renames(&base, &head)?);
            let groups = proposal::compare(&p.items_of_slices(n), &start, &end, &changes);
            out.insert(format!("pr:{number}"), self.compare_ids(&groups, &start, &end));
        }
        Ok(out)
    }

    /// The groups with type ids.
    fn compare_ids(&mut self, g: &proposal::Groups, start: &Snapshot, end: &Snapshot) -> proposal::Compare {
        let b = &mut self.b;
        let mut id = |fqn: &str| b.type_id(either(end, start, fqn));
        let links = |types: &[String], id: &mut dyn FnMut(&str) -> usize| -> Vec<Option<proposal::Link>> {
            types
                .iter()
                .map(|t| {
                    g.type_links.get(t).map(|l| proposal::Link {
                        item: l.item.clone(),
                        ty: id(&l.ty),
                        out: l.out,
                        past: l.past,
                    })
                })
                .collect()
        };
        let types = g.types.iter().map(|t| id(t)).collect();
        let type_links = links(&g.types, &mut id);
        let changed = g.changed.iter().map(|t| id(t)).collect();
        let changed_links = links(&g.changed, &mut id);
        let edges = g
            .edges
            .iter()
            .map(|e| proposal::EdgeRef {
                source: id(&e.from),
                target: id(&e.to),
                kind: e.kind.clone(),
                op: e.op.clone(),
                item: g.edge_items.get(e).cloned(),
            })
            .collect();
        proposal::Compare {
            as_planned: g.as_planned.clone(),
            not_done: g.not_done.clone(),
            not_planned: proposal::NotPlanned { types, links: type_links, edges, changed, changed_links },
        }
    }

    /// Appends one position for each version of the plan, in order: the last graph with the items of that version
    /// applied. All versions use the one base, so a step shows only what the plan changed from the version before. The
    /// selection `v:N` goes from the base to version N: its whole plan.
    fn append_plan(&mut self, p: &Loaded, selections: &mut BTreeMap<String, Selection>) {
        let base = self.b.last.clone().expect("the timeline has a position");
        let base_pos = self.b.positions.len() - 1;
        let summary = p.version.summary.clone().unwrap_or_default();
        let mut before: BTreeMap<String, String> = BTreeMap::new();
        for v in &p.versions {
            let mut renames = BTreeMap::new();
            let g = Rc::new(proposal::apply(&base, &v.items, &mut renames, &mut Vec::new()));
            // The moves from the version before to this one, by path: a new move, another target, or a move undone.
            let mut step = BTreeMap::new();
            for path in before.keys().chain(renames.keys()) {
                let from = before.get(path).unwrap_or(path);
                let to = renames.get(path).unwrap_or(path);
                if from != to {
                    step.insert(from.clone(), to.clone());
                }
            }
            let label = format!("Plan v{}", v.number);
            let pos = self.b.positions.len();
            let previous = self.b.last.clone().expect("the timeline has a position");
            let position = Pos {
                pos,
                sha: format!("proposal/{}/v{}", p.name, proposal::pad(v.number)),
                subject: label.clone(),
                body: if v.number == p.counted { summary.clone() } else { String::new() },
                pr: None,
                pr_boundary: false,
                break_before: false,
                kind: "proposal".into(),
                time: None,
            };
            let changes = diff(&previous, &g, &step);
            self.b.push(position, g.clone(), Some(changes));
            let whole = diff(&base, &g, &renames);
            let id = format!("v:{}", v.number);
            let selection = self.b.selection(&id, &label, (base_pos, pos), &base, &g, &whole);
            selections.insert(id, selection);
            before = renames;
        }
    }
}

/// The position of a local commit or a snapshot.
fn tail_position(pos: usize, w: &TailPos) -> Pos {
    Pos {
        pos,
        sha: w.sha.clone(),
        subject: w.subject.clone(),
        body: w.body.clone(),
        pr: Some(if w.kind == "local" { LOCAL } else { WORKTREE }),
        pr_boundary: false,
        break_before: false,
        kind: w.kind.to_string(),
        time: w.time.clone(),
    }
}

/// The state of a build: the positions so far, the graphs that later steps need, and the type ids.
#[derive(Default)]
struct Builder {
    positions: Vec<Pos>,
    changes_at: Vec<Vec<ChangeEvent>>,
    touched_at: Vec<HashSet<String>>,
    /// For each position: the source types whose edges changed in the step into it, with their edges after.
    out_delta: Vec<HashMap<String, BTreeMap<String, u8>>>,
    commit_selections: Vec<Selection>,
    /// The graphs at segment bases and pull request heads, by position.
    kept: BTreeMap<usize, Rc<Snapshot>>,
    /// The graphs of some positions of the local part, so that a new live snapshot does not build its parent again.
    tail_graphs: HashMap<usize, Rc<Snapshot>>,
    last: Option<Rc<Snapshot>>,
    modules: Vec<String>,
    module_ids: HashMap<String, usize>,
    types: Vec<TypeInfo>,
    type_ids: HashMap<String, usize>,
}

impl Builder {
    fn position(
        &self,
        history: &mut dyn History,
        pos: usize,
        sha: &str,
        pr: Option<i64>,
        break_before: bool,
        kind: &str,
    ) -> Result<Pos, Error> {
        let (subject, body) = history.message(sha)?;
        Ok(Pos {
            pos,
            sha: sha.to_string(),
            subject,
            body,
            pr,
            pr_boundary: false,
            break_before,
            kind: kind.to_string(),
            time: None,
        })
    }

    /// Removes all positions from `size` on. One commit selection belongs to each position after the first.
    fn truncate(&mut self, history: &mut dyn History, size: usize) -> Result<(), Error> {
        if size >= self.positions.len() {
            return Ok(());
        }
        self.positions.truncate(size);
        self.changes_at.truncate(size);
        self.touched_at.truncate(size);
        self.out_delta.truncate(size);
        self.commit_selections.truncate(size.saturating_sub(1));
        self.kept.retain(|&p, _| p < size);
        self.tail_graphs.retain(|&p, _| p < size);
        self.last = Some(self.graph_at(history, size - 1)?);
        Ok(())
    }

    /// The graph at a position: a kept one, or built again.
    fn graph_at(&mut self, history: &mut dyn History, pos: usize) -> Result<Rc<Snapshot>, Error> {
        if let Some(g) = self.kept.get(&pos).or_else(|| self.tail_graphs.get(&pos)) {
            return Ok(g.clone());
        }
        history.snapshot(&self.positions[pos].sha)
    }

    /// Gives a position of the local part a new kind, time and subject, for the same tree.
    fn relabel(&mut self, pos: usize, w: &TailPos) {
        self.positions[pos] = tail_position(pos, w);
        if let Some(selection) = self.commit_selections.get_mut(pos - 1) {
            selection.label = w.subject.clone();
        }
    }

    /// Adds one position: its graph, and the changes from the position before.
    fn append(&mut self, history: &mut dyn History, p: Pos) -> Result<(), Error> {
        let g = history.snapshot(&p.sha)?;
        let Some(previous) = self.last.clone() else {
            self.kept.insert(0, g.clone());
            self.push(p, g, None);
            return Ok(());
        };
        let previous_sha = self.positions[p.pos - 1].sha.clone();
        let mut step = diff(&previous, &g, &history.renames(&previous_sha, &p.sha)?);
        let parents = history.parents(&p.sha)?;
        if parents.len() > 1 {
            step = own_merge_changes(history, step, &g, &previous, &parents[1..])?;
        }
        self.push(p, g, Some(step));
        Ok(())
    }

    fn push(&mut self, p: Pos, g: Rc<Snapshot>, step: Option<Vec<Change>>) {
        let mut events = Vec::new();
        let mut touched = HashSet::new();
        let mut delta = HashMap::new();
        if let (Some(step), Some(previous)) = (step, self.last.clone()) {
            let label = if matches!(p.kind.as_str(), "live" | "snapshot" | "proposal") {
                p.subject.clone()
            } else {
                format!("{} {}", short(&p.sha), p.subject)
            };
            let id = format!("c:{}", p.pos);
            let selection = self.selection(&id, &label, (p.pos - 1, p.pos), &previous, &g, &step);
            self.commit_selections.push(selection);
            for c in &step {
                let node = g.types.get(&c.fqn).or_else(|| previous.types.get(&c.fqn)).expect("a changed type exists");
                let ty = self.type_id(node);
                let moved_from = c.moved_from.as_ref().map(|m| self.type_id(&previous.types[m]));
                let members = (!c.members.is_empty()).then(|| c.members.clone());
                events.push(ChangeEvent { pos: p.pos, ty, kind: c.kind, moved_from, members });
                touched.insert(c.fqn.clone());
                if let Some(m) = &c.moved_from {
                    touched.insert(m.clone());
                }
            }
            let sources: BTreeSet<&String> = previous.edges.keys().chain(g.edges.keys()).collect();
            for source in sources {
                let (before, after) = (previous.edges.get(source), g.edges.get(source));
                if before != after {
                    delta.insert(source.clone(), after.cloned().unwrap_or_default());
                }
            }
            // In a commit, a type whose edges change has changed code too. A plan item `edge` or `unedge` changes no
            // code, so the source of each changed edge counts as touched: else edge_intervals drops the planned edge.
            if p.kind == "proposal" {
                touched.extend(delta.keys().cloned());
            }
        }
        self.positions.push(p);
        self.changes_at.push(events);
        self.touched_at.push(touched);
        self.out_delta.push(delta);
        self.last = Some(g);
    }

    /// `range`: the positions from and to.
    fn selection(
        &mut self,
        id: &str,
        label: &str,
        (from, to): (usize, usize),
        start: &Snapshot,
        end: &Snapshot,
        changes: &[Change],
    ) -> Selection {
        let mut touched = HashSet::new();
        let mut seeds = HashSet::new();
        for c in changes {
            touched.insert(c.fqn.clone());
            if let Some(m) = &c.moved_from {
                touched.insert(m.clone());
            }
            if !c.test && c.kind != ChangeKind::Removed {
                seeds.insert(c.fqn.clone());
            }
        }
        let ranker = Ranker::new(end);
        let score: HashMap<String, f64> =
            ranker.ppr(&seeds, &HashSet::new(), usize::MAX).into_iter().map(|s| (s.fqn, s.score)).collect();
        let uses = new_uses(start, end, changes);
        let related = self.related(&uses, changes, &touched, &score, start, end);
        let mut exclude = touched.clone();
        exclude.extend(uses.iter().map(|u| u.fqn.clone()));
        let context = ranker
            .ppr(&seeds, &exclude, CONTEXT_SIZE)
            .into_iter()
            .map(|s| Ranked { ty: self.type_id(&end.types[&s.fqn]), score: round(s.score) })
            .collect();
        let mut touched_ids: Vec<usize> = Vec::new();
        for c in changes {
            let id = self.type_id(either(end, start, &c.fqn));
            if !touched_ids.contains(&id) {
                touched_ids.push(id);
            }
        }
        Selection { id: id.to_string(), label: label.to_string(), from, to, touched: touched_ids, related, context }
    }

    /// The related types with their state, sorted by score.
    fn related(
        &mut self,
        uses: &[NewUse],
        changes: &[Change],
        touched: &HashSet<String>,
        score: &HashMap<String, f64>,
        start: &Snapshot,
        end: &Snapshot,
    ) -> Vec<Related> {
        let deleted: HashSet<&str> =
            changes.iter().filter(|c| c.kind == ChangeKind::Removed).map(|c| c.fqn.as_str()).collect();
        let mut started_by: BTreeMap<&str, Vec<String>> = BTreeMap::new();
        let mut stopped_by: BTreeMap<&str, Vec<String>> = BTreeMap::new();
        for u in uses {
            if u.added {
                started_by.insert(&u.fqn, u.from.clone());
            } else {
                // A deleted user does not count: the deletion already shows why the edges are gone.
                let users: Vec<String> = u.from.iter().filter(|f| !deleted.contains(f.as_str())).cloned().collect();
                if !users.is_empty() {
                    stopped_by.insert(&u.fqn, users);
                }
            }
        }
        let all: BTreeSet<&str> = started_by.keys().chain(stopped_by.keys()).copied().collect();
        let mut related = Vec::new();
        for fqn in all {
            let started = started_by.get(fqn).cloned().unwrap_or_default();
            let stopped = stopped_by.get(fqn).cloned().unwrap_or_default();
            let state = if stopped.is_empty() {
                "NEWLY_USED"
            } else if started.is_empty() {
                "NO_LONGER_USED"
            } else if stopped.iter().all(|a| started.iter().any(|b| refactoring(a, b, touched, end))) {
                "REFACTOR_MOVE"
            } else {
                "USE_MOVED"
            };
            let ty = self.type_id(either(end, start, fqn));
            let score = round(score.get(fqn).copied().unwrap_or(0.0));
            let started_by = self.ids(&started, start, end);
            let stopped_by = self.ids(&stopped, start, end);
            related.push(Related { ty, score, state, started_by, stopped_by });
        }
        related.sort_by(|a, b| b.score.total_cmp(&a.score));
        related
    }

    fn ids(&mut self, fqns: &[String], start: &Snapshot, end: &Snapshot) -> Vec<usize> {
        fqns.iter().map(|f| self.type_id(either(end, start, f))).collect()
    }

    /// The id of a type. A type gets its id, name, kind and module the first time it is used.
    fn type_id(&mut self, t: &Type) -> usize {
        if let Some(&id) = self.type_ids.get(&t.fqn) {
            return id;
        }
        let module = match self.module_ids.get(&t.module) {
            Some(&m) => m,
            None => {
                self.modules.push(t.module.clone());
                self.module_ids.insert(t.module.clone(), self.modules.len() - 1);
                self.modules.len() - 1
            }
        };
        let id = self.types.len();
        let name = t.fqn.rsplit('.').next().unwrap_or(&t.fqn).to_string();
        self.types.push(TypeInfo { id, fqn: t.fqn.clone(), name, kind: t.kind.clone(), module, test: t.test });
        self.type_ids.insert(t.fqn.clone(), id);
        id
    }

    /// The id of a type by name, from the first kept graph that has it, or the last graph. `None`: no graph has it.
    fn type_id_or_none(&mut self, fqn: &str) -> Option<usize> {
        if let Some(&id) = self.type_ids.get(fqn) {
            return Some(id);
        }
        let graphs: Vec<Rc<Snapshot>> = self.kept.values().cloned().chain(self.last.clone()).collect();
        let node = graphs.iter().find_map(|g| g.types.get(fqn).cloned())?;
        Some(self.type_id(&node))
    }

    /// The intervals of the edges with a touched type at one end, replayed from the base graph and the edge maps
    /// that changed at each position.
    fn edge_intervals(&mut self, base: &Snapshot, touched: &HashSet<String>) -> Vec<EdgeInfo> {
        let is_touched = |s: &str, t: &str| touched.contains(s) || touched.contains(t);
        let mut current: HashMap<String, BTreeMap<String, u8>> = base.edges.clone().into_iter().collect();
        let mut open: HashMap<(String, String), (usize, u8)> = HashMap::new();
        let mut intervals: BTreeMap<(String, String), Vec<Interval>> = BTreeMap::new();
        for (source, targets) in &base.edges {
            for (target, bits) in targets {
                if is_touched(source, target) {
                    open.insert((source.clone(), target.clone()), (0, *bits));
                }
            }
        }
        let empty = BTreeMap::new();
        for (pos, delta) in self.out_delta.iter().enumerate().skip(1) {
            for (source, after) in delta {
                let before = current.get(source).unwrap_or(&empty);
                let targets: BTreeSet<&String> = before.keys().chain(after.keys()).collect();
                for target in targets {
                    if !is_touched(source, target) {
                        continue;
                    }
                    let (was, now) = (before.get(target), after.get(target));
                    if was == now {
                        continue;
                    }
                    let key = (source.clone(), target.clone());
                    if was.is_some()
                        && let Some((since, kind)) = open.remove(&key)
                    {
                        intervals.entry(key.clone()).or_default().push(Interval { from: since, to: Some(pos), kind });
                    }
                    if let Some(&bits) = now {
                        open.insert(key, (pos, bits));
                    }
                }
                current.insert(source.clone(), after.clone());
            }
        }
        for (key, (since, kind)) in open {
            intervals.entry(key).or_default().push(Interval { from: since, to: None, kind });
        }
        let mut edges = Vec::new();
        for ((source, target), mut list) in intervals {
            if let (Some(s), Some(t)) = (self.type_id_or_none(&source), self.type_id_or_none(&target)) {
                list.sort_by_key(|i| i.from);
                edges.push(EdgeInfo { source: s, target: t, intervals: list });
            }
        }
        edges
    }
}

/// The type in `end`, or else in `start`.
fn either<'a>(end: &'a Snapshot, start: &'a Snapshot, fqn: &str) -> &'a Type {
    end.types.get(fqn).or_else(|| start.types.get(fqn)).expect("a type in a selection is in its start or end")
}

/// The changes of a merge commit that the merge made itself: a type counts only when its file differs from the same
/// file on every other parent. A type that is the same as on the other side came in with the merge.
fn own_merge_changes(
    history: &mut dyn History,
    changes: Vec<Change>,
    merged: &Snapshot,
    first_parent: &Snapshot,
    others: &[String],
) -> Result<Vec<Change>, Error> {
    let mut trees = Vec::new();
    for other in others {
        trees.push(history.blobs(other)?);
    }
    Ok(changes
        .into_iter()
        .filter(|c| {
            let node = merged.types.get(&c.fqn);
            let before = first_parent.types.get(c.moved_from.as_ref().unwrap_or(&c.fqn));
            let path = node.or(before).map(|t| t.path.as_str()).unwrap_or_default();
            let blob = node.map(|t| t.shape.blob.as_str());
            !trees.iter().any(|t| t.get(path).map(String::as_str) == blob)
        })
        .collect())
}

/// An unchanged production type at the other end of edges that touched types added (`added`) or removed. `from`:
/// the touched types.
struct NewUse {
    fqn: String,
    added: bool,
    from: Vec<String>,
}

/// The unchanged production types that touched types start or stop depending on: added uses first, each group by
/// FQN.
fn new_uses(start: &Snapshot, end: &Snapshot, changes: &[Change]) -> Vec<NewUse> {
    let mut touched: HashSet<&str> = HashSet::new();
    for c in changes {
        touched.insert(&c.fqn);
        if let Some(m) = &c.moved_from {
            touched.insert(m);
        }
    }
    let is_prod = |g: &Snapshot, fqn: &str| g.types.get(fqn).is_some_and(|t| !t.test);
    let empty = BTreeMap::new();
    let mut added: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut removed: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for c in changes.iter().filter(|c| !c.test) {
        let old = c.moved_from.as_ref().unwrap_or(&c.fqn);
        let before = start.edges.get(old).unwrap_or(&empty);
        let after = end.edges.get(&c.fqn).unwrap_or(&empty);
        for t in after.keys() {
            if !before.contains_key(t) && !touched.contains(t.as_str()) && is_prod(end, t) {
                added.entry(t.clone()).or_default().push(c.fqn.clone());
            }
        }
        for t in before.keys() {
            if !after.contains_key(t) && !touched.contains(t.as_str()) && is_prod(start, t) {
                removed.entry(t.clone()).or_default().push(c.fqn.clone());
            }
        }
    }
    let mut uses: Vec<NewUse> = added.into_iter().map(|(fqn, from)| NewUse { fqn, added: true, from }).collect();
    uses.extend(removed.into_iter().map(|(fqn, from)| NewUse { fqn, added: false, from }));
    uses
}

/// A use that moved from `a` to `b` is a refactoring move when both are in one package, or when `a` uses `b`, also
/// through one touched type.
fn refactoring(a: &str, b: &str, touched: &HashSet<String>, end: &Snapshot) -> bool {
    if package_of(a) == package_of(b) {
        return true;
    }
    let Some(out) = end.edges.get(a) else { return false };
    if out.contains_key(b) {
        return true;
    }
    out.keys().any(|middle| touched.contains(middle) && end.edges.get(middle).is_some_and(|m| m.contains_key(b)))
}

fn package_of(fqn: &str) -> &str {
    fqn.rsplit_once('.').map_or("", |(p, _)| p)
}

/// Four significant digits, rounded half up on the shortest decimal form of `d` (as `%.4g` does in Java and C):
/// 0.034565 is 0.03457.
fn round(d: f64) -> f64 {
    if d == 0.0 || !d.is_finite() {
        return d;
    }
    // The shortest form that reads back as d, in scientific notation: "-3.4565e-2".
    let text = format!("{:e}", d.abs());
    let (mantissa, exponent) = text.split_once('e').expect("scientific notation has an exponent");
    let mut exponent: i32 = exponent.parse().expect("the exponent is a number");
    let digits: Vec<u8> = mantissa.bytes().filter(u8::is_ascii_digit).map(|b| b - b'0').collect();
    if digits.len() <= 4 {
        return d;
    }
    let mut kept = digits[..4].iter().fold(0u32, |n, &x| n * 10 + u32::from(x));
    if digits[4] >= 5 {
        kept += 1;
    }
    if kept == 10_000 {
        kept = 1_000;
        exponent += 1;
    }
    let rounded: f64 = format!("{}.{:03}e{exponent}", kept / 1_000, kept % 1_000).parse().expect("a number");
    rounded.copysign(d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_keeps_four_digits_half_up() {
        // The same results as %.4g in Java.
        let cases = [
            (1.0005, 1.001),
            (0.0012345, 0.001235),
            (0.00012345, 0.0001235),
            (0.034565, 0.03457),
            (0.123456, 0.1235),
            (0.000012344, 0.00001234),
            (0.99995, 1.0),
            (2.5e-7, 2.5e-7),
            (0.1, 0.1),
            (0.0, 0.0),
        ];
        for (d, expected) in cases {
            assert_eq!(round(d), expected, "round({d})");
        }
        assert_eq!(round(-0.034565), -0.03457);
    }

    #[test]
    fn packages() {
        assert_eq!(package_of("a.b.C"), "a.b");
        assert_eq!(package_of("C"), "");
    }
}
