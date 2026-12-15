//! Proposals: a planned architecture change, written before the code (the format: `docs/proposals.md`). A proposal is
//! kept as versions, and the map compares it with what was built.
//!
//! This module reads the format, checks a version, binds a proposal to the timeline, applies the items of a version
//! to a graph (the planned graph), and compares the items with a real change. The files are read and written by the
//! caller.

use crate::changes::{Change, ChangeKind};
use crate::{Shape, Snapshot, Type, kind};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

const EDGE_KINDS: [&str; 3] = ["uses", "extends", "implements"];
/// The bits of `uses`: any kind other than extends and implements.
const USES: u8 = kind::FIELD | kind::SIGNATURE | kind::BODY | kind::CREATES;

/// The bits of an edge kind of a plan; 0 for an unknown kind.
fn edge_bits(kind: &str) -> u8 {
    match kind {
        "extends" => kind::EXTENDS,
        "implements" => kind::IMPLEMENTS,
        "uses" => USES,
        _ => 0,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Op {
    Add,
    Move,
    Remove,
    Edge,
    Unedge,
}

impl Op {
    fn parse(s: &str) -> Option<Op> {
        Some(match s {
            "add" => Op::Add,
            "move" => Op::Move,
            "remove" => Op::Remove,
            "edge" => Op::Edge,
            "unedge" => Op::Unedge,
            _ => return None,
        })
    }

    /// The op as the version file writes it.
    pub fn name(self) -> &'static str {
        match self {
            Op::Add => "add",
            Op::Move => "move",
            Op::Remove => "remove",
            Op::Edge => "edge",
            Op::Unedge => "unedge",
        }
    }

    /// True for `edge` and `unedge`: the item names an edge, not a type.
    pub fn is_edge(self) -> bool {
        matches!(self, Op::Edge | Op::Unedge)
    }
}

/// An op that is not known reads as none, so that the check can name the item.
fn op_or_none<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Op>, D::Error> {
    Ok(Option::<String>::deserialize(d)?.as_deref().and_then(Op::parse))
}

/// A plan item. `kind`: the kind of type for `add`, the edge kind for `edge` and `unedge`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Item {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, deserialize_with = "op_or_none", skip_serializing_if = "Option::is_none")]
    pub op: Option<Op>,
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub ty: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

impl Item {
    fn id(&self) -> &str {
        self.id.as_deref().unwrap_or("")
    }

    fn ty(&self) -> &str {
        self.ty.as_deref().unwrap_or("")
    }

    fn to(&self) -> &str {
        self.to.as_deref().unwrap_or("")
    }

    fn from(&self) -> &str {
        self.from.as_deref().unwrap_or("")
    }

    fn kind(&self) -> &str {
        self.kind.as_deref().unwrap_or("")
    }
}

/// A slice of the split: the items of one pull request.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Slice {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items: Option<Vec<String>>,
}

/// A version file. `split`: none when the file has none.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VersionFile {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub base: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub items: Option<Vec<Item>>,
    #[serde(default)]
    pub split: Option<Vec<Slice>>,
}

/// `index.json`: the versions, and the number of the agreed version.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Index {
    #[serde(default, deserialize_with = "list_or_empty")]
    pub versions: Vec<Entry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agreed: Option<usize>,
}

fn list_or_empty<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Vec<T>, D::Error> {
    Ok(Option::<Vec<T>>::deserialize(d)?.unwrap_or_default())
}

impl Index {
    /// The number of the version that counts: the agreed version, or the latest.
    pub fn counted(&self) -> usize {
        self.agreed.unwrap_or(self.versions.len())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub number: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// A line of `notes.jsonl`. `kind`: `note` or `realized-as`; `fqn`: the real FQN of a `realized-as` note.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Note {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fqn: Option<String>,
}

/// One version in the section: the entry of `index.json`, and the items (mapped through the `realized-as` notes)
/// and the split of the version file.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Version {
    pub number: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub items: Vec<Item>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub split: Option<Vec<Slice>>,
}

/// The `proposal` section of the timeline. `bound`: false for a plan view, off the branch; `compare` is empty then.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Section {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    pub bound: bool,
    pub versions: Vec<Version>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agreed: Option<usize>,
    pub counted: usize,
    pub notes: Vec<Note>,
    pub compare: BTreeMap<String, Compare>,
}

/// One entry of the `proposals` list.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub name: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    pub counted: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agreed: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    pub bound: bool,
    pub branch_exists: bool,
}

/// The three groups of a compare, with type ids. `as_planned` and `not_done` are item ids.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Compare {
    pub as_planned: Vec<String>,
    pub not_done: Vec<String>,
    pub not_planned: NotPlanned,
}

/// Done and not planned. `links[i]` says how `types[i]` follows from the plan (none: not connected); the same for
/// `changed` and `changed_links`.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NotPlanned {
    pub types: Vec<usize>,
    pub links: Vec<Option<Link>>,
    pub edges: Vec<EdgeRef>,
    pub changed: Vec<usize>,
    pub changed_links: Vec<Option<Link>>,
}

/// How a change that is not planned follows from the plan: it has an edge with the type `ty`, which item `item`
/// changes. `out`: the change uses that type, else that type uses it. `past`: the edge is only at the start.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Link {
    pub item: String,
    #[serde(rename = "type")]
    pub ty: usize,
    pub out: bool,
    pub past: bool,
}

/// An edge that is not planned. `item`: the item that names one of its ends, none when it is not connected.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct EdgeRef {
    pub source: usize,
    pub target: usize,
    pub kind: String,
    pub op: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
}

/// An edge kind between two types, by FQN. `op`: `edge` (added) or `unedge` (removed).
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Edge {
    pub from: String,
    pub to: String,
    pub kind: String,
    pub op: String,
}

/// How a type follows from the plan, by FQN.
#[derive(Clone, Debug, PartialEq)]
pub struct FqnLink {
    pub item: String,
    pub ty: String,
    pub out: bool,
    pub past: bool,
}

/// The three groups of a compare, by FQN: the result of [`compare`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Groups {
    pub as_planned: Vec<String>,
    pub not_done: Vec<String>,
    /// Types added, removed or moved that no item names, in name order.
    pub types: Vec<String>,
    /// Edge kinds added or removed that no item names.
    pub edges: Vec<Edge>,
    /// For the types of `types` and `changed` that follow from the plan.
    pub type_links: HashMap<String, FqnLink>,
    /// For the edges that an item names an end of.
    pub edge_items: HashMap<Edge, String>,
    /// Types whose signature or body changed and that no item names, in name order.
    pub changed: Vec<String>,
}

/// One proposal, read. `version`: the version file that counts, `counted` its number. `versions`: all versions, with
/// the items mapped through the `realized-as` notes. `branch_exists`: the branch of the version that counts is a local
/// branch or a branch of `origin`.
#[derive(Clone, Debug, PartialEq)]
pub struct Loaded {
    pub name: String,
    pub version: VersionFile,
    pub counted: usize,
    pub agreed: Option<usize>,
    pub versions: Vec<Version>,
    pub notes: Vec<Note>,
    pub branch_exists: bool,
}

impl Loaded {
    /// Builds a proposal from its index, its version files in order, and its notes.
    pub fn new(name: &str, index: &Index, files: Vec<VersionFile>, notes: Vec<Note>) -> Result<Loaded, String> {
        if index.versions.is_empty() {
            return Err("the proposal has no version".into());
        }
        let counted = index.counted();
        if counted == 0 || counted > files.len() {
            return Err(format!("there is no version v{}", pad(counted)));
        }
        let versions = index
            .versions
            .iter()
            .zip(&files)
            .map(|(e, f)| Version {
                number: e.number,
                date: e.date.clone(),
                note: e.note.clone(),
                items: mapped(f.items.as_deref().unwrap_or_default(), &notes),
                split: f.split.clone(),
            })
            .collect();
        Ok(Loaded {
            name: name.to_string(),
            version: files[counted - 1].clone(),
            counted,
            agreed: index.agreed,
            versions,
            notes,
            branch_exists: false,
        })
    }

    /// The items of the version that counts, mapped.
    pub fn items(&self) -> &[Item] {
        &self.versions[self.counted - 1].items
    }

    /// The items of the first `slices` slices of the split.
    pub fn items_of_slices(&self, slices: usize) -> Vec<Item> {
        let split = self.version.split.as_deref().unwrap_or_default();
        let ids: HashSet<&str> = split[..slices.min(split.len())]
            .iter()
            .flat_map(|s| s.items.iter().flatten().map(String::as_str))
            .collect();
        self.items().iter().filter(|i| ids.contains(i.id())).cloned().collect()
    }

    pub fn section(&self, compare: BTreeMap<String, Compare>, bound: bool) -> Section {
        Section {
            name: self.name.clone(),
            title: self.version.title.clone(),
            branch: self.version.branch.clone(),
            bound,
            versions: self.versions.clone(),
            agreed: self.agreed,
            counted: self.counted,
            notes: self.notes.clone(),
            compare,
        }
    }
}

/// The first problem of a version, or none.
pub fn validate(version: &VersionFile) -> Result<(), String> {
    let Some(items) = &version.items else { return Err("the version has no items list".into()) };
    let mut ids = HashSet::new();
    for item in items {
        let Some(id) = &item.id else {
            return Err(format!("an item has no id: {}", serde_json::to_string(item).unwrap_or_default()));
        };
        if !ids.insert(id.as_str()) {
            return Err(format!("duplicate item id {id}"));
        }
        let Some(op) = item.op else { return Err(format!("item {id} has an unknown op")) };
        let missing = match op {
            Op::Add => [("type", &item.ty), ("kind", &item.kind)].into_iter().find(|(_, v)| v.is_none()),
            Op::Move => [("type", &item.ty), ("to", &item.to)].into_iter().find(|(_, v)| v.is_none()),
            Op::Remove => [("type", &item.ty)].into_iter().find(|(_, v)| v.is_none()),
            Op::Edge | Op::Unedge => {
                [("from", &item.from), ("to", &item.to), ("kind", &item.kind)].into_iter().find(|(_, v)| v.is_none())
            }
        };
        if let Some((field, _)) = missing {
            return Err(format!("item {id} ({}) lacks the field {field}", op.name()));
        }
        if op.is_edge() && !EDGE_KINDS.contains(&item.kind()) {
            return Err(format!("item {id} has an unknown edge kind: {}", item.kind()));
        }
    }
    for slice in version.split.iter().flatten() {
        let Some(refs) = &slice.items else {
            return Err(format!(
                "a split slice has no items list: {}",
                serde_json::to_string(slice).unwrap_or_default()
            ));
        };
        if let Some(unknown) = refs.iter().find(|r| !ids.contains(r.as_str())) {
            return Err(format!("a split names an unknown item id: {unknown}"));
        }
    }
    Ok(())
}

/// The items with the `realized-as` notes applied: a note maps the planned FQN of its item (`type`, or `to` of a
/// move) to the real FQN, in every item.
pub fn mapped(items: &[Item], notes: &[Note]) -> Vec<Item> {
    let by_id: HashMap<&str, &Item> = items.iter().map(|i| (i.id(), i)).collect();
    let mut real: HashMap<String, String> = HashMap::new();
    for n in notes {
        let (Some(item), Some(fqn)) = (n.item.as_deref().and_then(|i| by_id.get(i)), &n.fqn) else { continue };
        if n.kind.as_deref() != Some("realized-as") {
            continue;
        }
        let planned = match item.op {
            Some(Op::Move) => item.to.clone(),
            Some(Op::Add | Op::Remove) => item.ty.clone(),
            _ => None,
        };
        if let Some(p) = planned {
            real.insert(p, fqn.clone());
        }
    }
    let map = |v: &Option<String>| v.as_ref().map(|s| real.get(s).cloned().unwrap_or_else(|| s.clone()));
    items.iter().map(|i| Item { ty: map(&i.ty), to: map(&i.to), from: map(&i.from), ..i.clone() }).collect()
}

/// The first proposal, in name order, whose version that counts has its branch in `branches`.
pub fn bind(all: &[Loaded], branches: &BTreeSet<String>) -> Option<usize> {
    all.iter().position(|p| p.version.branch.as_ref().is_some_and(|b| branches.contains(b)))
}

/// The proposal list: the bound proposal first, then those whose branch exists, then the rest. In each group the
/// latest version first. None when there are no proposals.
pub fn list(all: &[Loaded], bound: Option<usize>) -> Option<Vec<Summary>> {
    if all.is_empty() {
        return None;
    }
    let mut list: Vec<Summary> = all
        .iter()
        .enumerate()
        .map(|(i, p)| Summary {
            name: p.name.clone(),
            title: p.version.title.clone().unwrap_or_else(|| p.name.clone()),
            branch: p.version.branch.clone(),
            counted: p.counted,
            agreed: p.agreed,
            date: p.versions.last().and_then(|v| v.date.clone()),
            bound: Some(i) == bound,
            branch_exists: p.branch_exists,
        })
        .collect();
    list.sort_by(|a, b| {
        (!a.bound, !a.branch_exists)
            .cmp(&(!b.bound, !b.branch_exists))
            .then_with(|| match (&a.date, &b.date) {
                (Some(x), Some(y)) => y.cmp(x),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            })
            .then_with(|| a.name.cmp(&b.name))
    });
    Some(list)
}

// ---------------------------------------------------------------- the planned graph

/// A copy of `g` with the items applied in order. `add` makes a type with no members, in the source root of the type
/// whose package is nearest; `remove` drops the type and its edges; `move` gives the type the new FQN and the path in
/// the same source root; `edge` sets the bits of the kind (`uses` sets `body`); `unedge` clears them. An item that is
/// already true changes nothing. `renames` gets the old path → the new path of each move. `misfits` gets each item
/// that does not fit `g`.
pub fn apply(
    g: &Snapshot,
    items: &[Item],
    renames: &mut BTreeMap<String, String>,
    misfits: &mut Vec<String>,
) -> Snapshot {
    let mut out = g.clone();
    for item in items {
        let (ty, to) = (item.ty(), item.to());
        match item.op {
            Some(Op::Add) => {
                if out.types.contains_key(ty) {
                    misfits.push(format!("{}: the type exists", describe(item)));
                } else {
                    let node = planned(&out, ty, item.kind());
                    out.types.insert(ty.to_string(), node);
                    out.edges.insert(ty.to_string(), BTreeMap::new());
                }
            }
            Some(Op::Remove) => {
                if out.types.remove(ty).is_none() {
                    misfits.push(format!("{}: the type does not exist", describe(item)));
                } else {
                    out.edges.remove(ty);
                    for targets in out.edges.values_mut() {
                        targets.remove(ty);
                    }
                }
            }
            Some(Op::Move) => match out.types.get(ty).cloned() {
                None => misfits.push(format!("{}: the type does not exist", describe(item))),
                Some(node) if !out.types.contains_key(to) => {
                    let new = moved(&node, to);
                    renames.insert(node.path.clone(), new.path.clone());
                    out.types.remove(ty);
                    out.types.insert(to.to_string(), new);
                    if let Some(targets) = out.edges.remove(ty) {
                        out.edges.insert(to.to_string(), targets);
                    }
                    for targets in out.edges.values_mut() {
                        if let Some(bits) = targets.remove(ty) {
                            targets.insert(to.to_string(), bits);
                        }
                    }
                }
                Some(_) => {}
            },
            Some(op @ (Op::Edge | Op::Unedge)) => {
                let from = item.from();
                if !out.types.contains_key(from) || !out.types.contains_key(to) {
                    misfits.push(format!("{}: an end does not exist", describe(item)));
                    continue;
                }
                let targets = out.edges.entry(from.to_string()).or_default();
                let mask = edge_bits(item.kind());
                let bits = targets.get(to).copied().unwrap_or(0);
                if op == Op::Edge && bits & mask == 0 && mask != 0 {
                    targets.insert(to.to_string(), bits | if mask == USES { kind::BODY } else { mask });
                } else if op == Op::Unedge && bits & mask != 0 {
                    if bits & !mask == 0 {
                        targets.remove(to);
                    } else {
                        targets.insert(to.to_string(), bits & !mask);
                    }
                }
            }
            None => {}
        }
    }
    out
}

/// A planned type: no members, in the source root of the type whose package is nearest (then main code before test
/// code, then the first path).
fn planned(g: &Snapshot, fqn: &str, kind: &str) -> Type {
    let pkg = package_of(fqn);
    let mut near: Option<(usize, bool, &Type)> = None;
    for t in g.types.values() {
        let key = (shared_segments(package_of(&t.fqn), pkg), !t.test);
        let better = match near {
            None => true,
            Some((s, m, n)) => key > (s, m) || (key == (s, m) && t.path < n.path),
        };
        if better {
            near = Some((key.0, key.1, t));
        }
    }
    let path =
        format!("{}{}.java", near.map_or_else(String::new, |(_, _, t)| source_root(&t.path)), fqn.replace('.', "/"));
    let (module, test) = module_and_test(&path);
    Type {
        fqn: fqn.to_string(),
        kind: kind.to_string(),
        path,
        module,
        test,
        shape: Shape { blob: "proposal".into(), members: Arc::default(), body: String::new() },
    }
}

/// The type under a new FQN, with the path that the FQN gives in the same source root.
fn moved(node: &Type, fqn: &str) -> Type {
    Type {
        fqn: fqn.to_string(),
        path: format!("{}{}.java", source_root(&node.path), fqn.replace('.', "/")),
        ..node.clone()
    }
}

/// The parts of a source path `[MODULE/]src/(main|test|integration)/java/....java`: the module folder (none at the
/// top) and the folder after `src/`. With more than one such part, the last counts.
fn source_parts(path: &str) -> Option<(Option<&str>, &str)> {
    if !path.ends_with(".java") {
        return None;
    }
    let starts: Vec<usize> =
        path.match_indices("src/").map(|(i, _)| i).filter(|&i| i == 0 || path.as_bytes()[i - 1] == b'/').collect();
    for start in starts.into_iter().rev() {
        let rest = &path[start + 4..];
        let Some((folder, file)) = rest.split_once("/java/") else { continue };
        if matches!(folder, "main" | "test" | "integration") && file.len() > ".java".len() {
            return Some(((start > 0).then(|| &path[..start - 1]), folder));
        }
    }
    None
}

/// `module/src/main/java/`, `src/main/java/` for the top module, or empty for a path outside the source layout.
fn source_root(path: &str) -> String {
    match source_parts(path) {
        Some((Some(module), folder)) => format!("{module}/src/{folder}/java/"),
        Some((None, folder)) => format!("src/{folder}/java/"),
        None => String::new(),
    }
}

/// The module (`.` at the top; empty outside the source layout) and the test flag of a path.
fn module_and_test(path: &str) -> (String, bool) {
    match source_parts(path) {
        Some((module, folder)) => (module.unwrap_or(".").to_string(), folder != "main"),
        None => (String::new(), false),
    }
}

fn package_of(fqn: &str) -> &str {
    fqn.rsplit_once('.').map_or("", |(p, _)| p)
}

fn shared_segments(a: &str, b: &str) -> usize {
    a.split('.').zip(b.split('.')).take_while(|(x, y)| x == y).count()
}

/// `a1 add p.Foo`, `m1 move p.Foo -> q.Foo`, `e1 edge p.A -> p.B implements`.
pub fn describe(item: &Item) -> String {
    let op = item.op.map_or("?", Op::name);
    let what = match item.op {
        Some(Op::Move) => format!("{} -> {}", item.ty(), item.to()),
        Some(Op::Edge | Op::Unedge) => format!("{} -> {} {}", item.from(), item.to(), item.kind()),
        _ => item.ty().to_string(),
    };
    format!("{} {op} {what}", item.id())
}

/// A version number with three digits: 1 → `001`.
pub fn pad(number: usize) -> String {
    format!("{number:03}")
}

// ---------------------------------------------------------------- the compare

/// Compares the items with the real change from `start` to `end`. An item is as planned when it is true at `end`.
/// Done and not planned: the types added, removed or moved that no `add`, `remove` or `move` item names, and the edge
/// kinds added or removed that no `edge` or `unedge` item names. Edges of a type that is gone at `end` are left out
/// (the removal shows them), and so are the `uses` edges of a type that is new at `end` (the type shows them). Changed:
/// the signature and body changes of types that no item names (both ends of an edge item count as named).
pub fn compare(items: &[Item], start: &Snapshot, end: &Snapshot, changes: &[Change]) -> Groups {
    let mut groups = Groups::default();
    let mut named_types: HashSet<&str> = HashSet::new();
    let mut named_edges: HashSet<Edge> = HashSet::new();
    let mut named: HashSet<&str> = HashSet::new();
    // A type that the plan changes → the first item that changes it. For an edge item that is the type that starts or
    // stops the use, not the type that it uses: a widely used type there would link every type that uses it.
    let mut touched_by: BTreeMap<String, String> = BTreeMap::new();
    for item in items {
        let Some(op) = item.op else { continue };
        for t in [&item.ty, &item.to, &item.from].into_iter().flatten() {
            named.insert(t);
            if !(op.is_edge() && Some(t) == item.to.as_ref()) {
                touched_by.entry(t.clone()).or_insert_with(|| item.id().to_string());
            }
        }
        if done(item, op, end) { &mut groups.as_planned } else { &mut groups.not_done }.push(item.id().to_string());
        match op {
            Op::Edge | Op::Unedge => {
                named_edges.insert(edge(item.from(), item.to(), item.kind(), "edge"));
            }
            Op::Move => {
                named_types.insert(item.ty());
                named_types.insert(item.to());
            }
            Op::Add | Op::Remove => {
                named_types.insert(item.ty());
            }
        }
    }
    let mut moved_to: HashMap<String, String> = HashMap::new();
    for c in changes {
        if let Some(m) = &c.moved_from {
            moved_to.insert(m.clone(), c.fqn.clone());
        }
        let structure = matches!(c.kind, ChangeKind::Added | ChangeKind::Removed | ChangeKind::Moved);
        if structure
            && !named_types.contains(c.fqn.as_str())
            && !c.moved_from.as_deref().is_some_and(|m| named_types.contains(m))
        {
            groups.types.push(c.fqn.clone());
        }
        if matches!(c.kind, ChangeKind::Sig | ChangeKind::Body) && !named.contains(c.fqn.as_str()) {
            groups.changed.push(c.fqn.clone());
        }
    }
    let before = edges(start, &moved_to);
    let after = edges(end, &HashMap::new());
    let old: HashSet<String> =
        start.types.keys().map(|t| moved_to.get(t).cloned().unwrap_or_else(|| t.clone())).collect();
    for e in &after {
        if !before.contains(e)
            && !named_edges.contains(e)
            && (e.kind != "uses" || old.contains(&e.from) && old.contains(&e.to))
        {
            groups.edges.push(e.clone());
        }
    }
    for e in &before {
        if !after.contains(e)
            && !named_edges.contains(e)
            && end.types.contains_key(&e.from)
            && end.types.contains_key(&e.to)
        {
            groups.edges.push(Edge { op: "unedge".into(), ..e.clone() });
        }
    }
    groups.types.sort();
    groups.changed.sort();
    groups.edges.sort_by(|a, b| (&a.from, &a.to, &a.kind).cmp(&(&b.from, &b.to, &b.kind)));
    let moved_from: HashMap<&str, &str> = moved_to.iter().map(|(f, t)| (t.as_str(), f.as_str())).collect();
    for t in groups.types.iter().chain(&groups.changed) {
        let old = moved_from.get(t.as_str()).copied().unwrap_or(t);
        if let Some(l) = link(t, old, &touched_by, start, end) {
            groups.type_links.insert(t.clone(), l);
        }
    }
    for e in &groups.edges {
        if let Some(item) = touched_by.get(&e.from).or_else(|| touched_by.get(&e.to)) {
            groups.edge_items.insert(e.clone(), item.clone());
        }
    }
    groups
}

fn edge(from: &str, to: &str, kind: &str, op: &str) -> Edge {
    Edge { from: from.into(), to: to.into(), kind: kind.into(), op: op.into() }
}

/// How type `t` (named `old` at the start) follows from the plan: the first planned type, in name order, that it has
/// an edge with. An edge at the end comes before an edge that is only at the start.
fn link(
    t: &str,
    old: &str,
    touched_by: &BTreeMap<String, String>,
    start: &Snapshot,
    end: &Snapshot,
) -> Option<FqnLink> {
    for past in [false, true] {
        let (g, me) = if past { (start, old) } else { (end, t) };
        for (planned, item) in touched_by {
            if planned == me {
                continue;
            }
            let found = |from: &str, to: &str| g.edges.get(from).is_some_and(|targets| targets.contains_key(to));
            if found(me, planned) {
                return Some(FqnLink { item: item.clone(), ty: planned.clone(), out: true, past });
            }
            if found(planned, me) {
                return Some(FqnLink { item: item.clone(), ty: planned.clone(), out: false, past });
            }
        }
    }
    None
}

/// Each edge kind of `g` as an edge with op `edge`, its ends renamed by `rename`.
fn edges(g: &Snapshot, rename: &HashMap<String, String>) -> HashSet<Edge> {
    let name = |s: &String| rename.get(s).cloned().unwrap_or_else(|| s.clone());
    let mut out = HashSet::new();
    for (source, targets) in &g.edges {
        for (target, &bits) in targets {
            for k in EDGE_KINDS {
                if bits & edge_bits(k) != 0 {
                    out.insert(Edge { from: name(source), to: name(target), kind: k.into(), op: "edge".into() });
                }
            }
        }
    }
    out
}

fn done(item: &Item, op: Op, end: &Snapshot) -> bool {
    match op {
        Op::Add => end.types.contains_key(item.ty()),
        Op::Remove => !end.types.contains_key(item.ty()),
        Op::Move => end.types.contains_key(item.to()) && !end.types.contains_key(item.ty()),
        Op::Edge | Op::Unedge => {
            let bits = end.edges.get(item.from()).and_then(|t| t.get(item.to())).copied().unwrap_or(0);
            (op == Op::Edge) == (bits & edge_bits(item.kind()) != 0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ty(fqn: &str, path: &str) -> Type {
        let (module, test) = module_and_test(path);
        Type { fqn: fqn.into(), kind: "class".into(), path: path.into(), module, test, shape: Shape::default() }
    }

    fn item(json: &str) -> Item {
        serde_json::from_str(json).expect("an item")
    }

    fn graph() -> Snapshot {
        let mut g = Snapshot::default();
        for (fqn, path) in [
            ("p.core.Store", "core/src/main/java/p/core/Store.java"),
            ("p.core.Reader", "core/src/main/java/p/core/Reader.java"),
            ("p.core.StoreTest", "core/src/test/java/p/core/StoreTest.java"),
            ("p.app.App", "app/src/main/java/p/app/App.java"),
        ] {
            g.types.insert(fqn.into(), ty(fqn, path));
        }
        g.edges.insert("p.core.Reader".into(), BTreeMap::from([("p.core.Store".into(), kind::FIELD)]));
        g.edges.insert("p.app.App".into(), BTreeMap::from([("p.core.Store".into(), kind::BODY | kind::EXTENDS)]));
        g
    }

    #[test]
    fn the_check_names_the_first_problem() {
        let v =
            |items: &str| -> VersionFile { serde_json::from_str(&format!(r#"{{"items": {items}}}"#)).expect("JSON") };
        let err = |items: &str| validate(&v(items)).expect_err("a problem");
        assert_eq!(
            validate(&serde_json::from_str(r#"{"title": "t"}"#).expect("JSON")).expect_err("x"),
            "the version has no items list"
        );
        assert!(err(r#"[{"op": "add", "type": "p.A", "kind": "class"}]"#).starts_with("an item has no id"));
        let add = r#"{"id": "a1", "op": "add", "type": "p.A", "kind": "class"}"#;
        assert_eq!(err(&format!("[{add}, {add}]")), "duplicate item id a1");
        assert_eq!(err(r#"[{"id": "x", "op": "paint"}]"#), "item x has an unknown op");
        assert_eq!(err(r#"[{"id": "e", "op": "edge"}]"#), "item e (edge) lacks the field from");
        assert_eq!(err(r#"[{"id": "m", "op": "move", "type": "p.A"}]"#), "item m (move) lacks the field to");
        assert_eq!(
            err(r#"[{"id": "e", "op": "edge", "from": "a", "to": "b", "kind": "likes"}]"#),
            "item e has an unknown edge kind: likes"
        );
        let split = |s: &str| -> VersionFile {
            serde_json::from_str(&format!(r#"{{"items": [{add}], "split": {s}}}"#)).expect("JSON")
        };
        assert_eq!(
            validate(&split(r#"[{"name": "x", "items": ["zz"]}]"#)).expect_err("x"),
            "a split names an unknown item id: zz"
        );
        assert!(validate(&split(r#"[{"name": "x"}]"#)).expect_err("x").starts_with("a split slice has no items list"));
        assert_eq!(validate(&split(r#"[{"name": "x", "items": ["a1"]}]"#)), Ok(()));
    }

    #[test]
    fn items_apply_in_order_and_misfits_are_named() {
        let items = [
            item(r#"{"id": "a1", "op": "add", "type": "p.core.Cache", "kind": "class"}"#),
            item(r#"{"id": "e1", "op": "edge", "from": "p.core.Cache", "to": "p.core.Store", "kind": "uses"}"#),
            item(r#"{"id": "m1", "op": "move", "type": "p.core.Reader", "to": "p.read.Reader"}"#),
            item(r#"{"id": "u1", "op": "unedge", "from": "p.app.App", "to": "p.core.Store", "kind": "extends"}"#),
            item(r#"{"id": "r1", "op": "remove", "type": "p.core.Gone"}"#),
            item(r#"{"id": "a2", "op": "add", "type": "p.core.Store", "kind": "class"}"#),
            item(r#"{"id": "m2", "op": "move", "type": "p.app.App", "to": "p.core.Store"}"#),
        ];
        let (mut renames, mut misfits) = (BTreeMap::new(), Vec::new());
        let g = apply(&graph(), &items, &mut renames, &mut misfits);
        let cache = &g.types["p.core.Cache"];
        assert_eq!(
            (cache.path.as_str(), cache.module.as_str(), cache.test),
            ("core/src/main/java/p/core/Cache.java", "core", false)
        );
        assert_eq!(g.edges["p.core.Cache"]["p.core.Store"], kind::BODY);
        assert_eq!(g.types["p.read.Reader"].path, "core/src/main/java/p/read/Reader.java");
        assert_eq!(renames["core/src/main/java/p/core/Reader.java"], "core/src/main/java/p/read/Reader.java");
        assert_eq!(g.edges["p.read.Reader"]["p.core.Store"], kind::FIELD);
        assert_eq!(g.edges["p.app.App"]["p.core.Store"], kind::BODY, "extends is cleared, the use stays");
        assert_eq!(misfits, ["r1 remove p.core.Gone: the type does not exist", "a2 add p.core.Store: the type exists"]);
        assert!(g.types.contains_key("p.app.App"), "a move onto a type that exists changes nothing");
        assert_eq!(g.types["p.core.Store"].path, "core/src/main/java/p/core/Store.java");
    }

    #[test]
    fn the_compare_finds_the_three_groups_and_the_links() {
        let start = graph();
        let items = [
            item(r#"{"id": "a1", "op": "add", "type": "p.core.Cache", "kind": "class"}"#),
            item(r#"{"id": "e1", "op": "edge", "from": "p.app.App", "to": "p.core.Cache", "kind": "uses"}"#),
        ];
        let mut end = start.clone();
        end.types.insert("p.core.Cache".into(), ty("p.core.Cache", "core/src/main/java/p/core/Cache.java"));
        end.types.insert("p.core.Stats".into(), ty("p.core.Stats", "core/src/main/java/p/core/Stats.java"));
        end.edges.insert("p.core.Stats".into(), BTreeMap::from([("p.core.Cache".into(), kind::FIELD)]));
        end.types.insert("p.app.Banner".into(), ty("p.app.Banner", "app/src/main/java/p/app/Banner.java"));
        end.edges.get_mut("p.core.Reader").expect("edges").insert("p.app.App".into(), kind::BODY);
        let changes = crate::changes::diff(&start, &end, &BTreeMap::new());
        let g = compare(&items, &start, &end, &changes);
        assert_eq!(
            (g.as_planned.as_slice(), g.not_done.as_slice()),
            (&["a1".to_string()][..], &["e1".to_string()][..])
        );
        assert_eq!(g.types, ["p.app.Banner", "p.core.Stats"]);
        assert_eq!(g.type_links.get("p.app.Banner"), None);
        assert_eq!(
            g.type_links["p.core.Stats"],
            FqnLink { item: "a1".into(), ty: "p.core.Cache".into(), out: true, past: false }
        );
        assert_eq!(g.edges, [edge("p.core.Reader", "p.app.App", "uses", "edge")]);
        assert_eq!(g.edge_items.get(&g.edges[0]), Some(&"e1".to_string()), "App is the from of e1");
    }

    #[test]
    fn a_change_that_only_uses_the_target_of_an_edge_item_is_not_connected() {
        // e1 makes App use Store. Store is used by many types, so a new type that uses Store does not follow from e1.
        let start = graph();
        let items = [item(r#"{"id": "e1", "op": "edge", "from": "p.app.App", "to": "p.core.Store", "kind": "uses"}"#)];
        let mut end = start.clone();
        end.types.insert("p.core.Banner".into(), ty("p.core.Banner", "core/src/main/java/p/core/Banner.java"));
        end.edges.insert("p.core.Banner".into(), BTreeMap::from([("p.core.Store".into(), kind::FIELD)]));
        let changes = crate::changes::diff(&start, &end, &BTreeMap::new());
        let g = compare(&items, &start, &end, &changes);
        assert_eq!(g.types, ["p.core.Banner"]);
        assert_eq!(g.type_links.get("p.core.Banner"), None);
    }

    #[test]
    fn a_move_that_no_item_names_is_done_and_not_planned() {
        let start = graph();
        let mut end = start.clone();
        let reader = end.types.remove("p.core.Reader").expect("the reader");
        end.types.insert("p.read.Reader".into(), Type { fqn: "p.read.Reader".into(), ..reader });
        let changes = crate::changes::diff(&start, &end, &BTreeMap::new());
        assert_eq!(changes[0].kind, ChangeKind::Moved);
        let g = compare(&[], &start, &end, &changes);
        assert_eq!(g.types, ["p.read.Reader"]);
    }

    #[test]
    fn realized_as_notes_map_the_planned_names() {
        let items = [
            item(r#"{"id": "a1", "op": "add", "type": "p.Cache", "kind": "class"}"#),
            item(r#"{"id": "e1", "op": "edge", "from": "p.App", "to": "p.Cache", "kind": "uses"}"#),
            item(r#"{"id": "m1", "op": "move", "type": "p.Old", "to": "p.New"}"#),
        ];
        let note = |item: &str, fqn: &str| -> Note {
            serde_json::from_value(serde_json::json!({"item": item, "kind": "realized-as", "text": "t", "fqn": fqn}))
                .expect("a note")
        };
        let m = mapped(&items, &[note("a1", "p.OrderCache"), note("m1", "p.Newer")]);
        assert_eq!((m[0].ty.as_deref(), m[1].to.as_deref()), (Some("p.OrderCache"), Some("p.OrderCache")));
        assert_eq!(
            (m[2].ty.as_deref(), m[2].to.as_deref()),
            (Some("p.Old"), Some("p.Newer")),
            "a move maps its target"
        );
    }

    #[test]
    fn the_list_puts_the_bound_then_existing_branches_then_the_latest() {
        let p = |name: &str, date: &str, exists: bool| {
            let index =
                Index { versions: vec![Entry { number: 1, date: Some(date.into()), note: None }], agreed: None };
            let file = VersionFile {
                title: None,
                base: None,
                branch: Some(format!("feat/{name}")),
                summary: None,
                items: Some(vec![]),
                split: None,
            };
            Loaded { branch_exists: exists, ..Loaded::new(name, &index, vec![file], vec![]).expect("a proposal") }
        };
        let all = [
            p("a", "2026-01-01", false),
            p("b", "2026-01-02", false),
            p("c", "2026-01-01", true),
            p("d", "2026-01-03", true),
        ];
        let bound = bind(&all, &BTreeSet::from(["feat/c".to_string()]));
        assert_eq!(bound, Some(2));
        let names: Vec<String> = list(&all, bound).expect("a list").into_iter().map(|s| s.name).collect();
        assert_eq!(names, ["c", "d", "b", "a"]);
        assert_eq!(list(&[], None), None);
    }

    #[test]
    fn edges_follow_a_move_and_go_with_a_removal_and_an_unedge() {
        let apply_one = |json: &str| -> (Snapshot, Vec<String>) {
            let mut misfits = Vec::new();
            (apply(&graph(), &[item(json)], &mut BTreeMap::new(), &mut misfits), misfits)
        };
        let (g, _) = apply_one(r#"{"id": "m", "op": "move", "type": "p.core.Store", "to": "p.store.Store"}"#);
        assert_eq!(g.edges["p.core.Reader"].get("p.store.Store"), Some(&kind::FIELD), "the use follows the move");
        assert!(!g.edges["p.core.Reader"].contains_key("p.core.Store"));
        let (g, _) = apply_one(r#"{"id": "r", "op": "remove", "type": "p.core.Store"}"#);
        assert!(
            !g.edges["p.core.Reader"].contains_key("p.core.Store")
                && !g.edges["p.app.App"].contains_key("p.core.Store")
        );
        let (g, _) =
            apply_one(r#"{"id": "u", "op": "unedge", "from": "p.core.Reader", "to": "p.core.Store", "kind": "uses"}"#);
        assert!(!g.edges["p.core.Reader"].contains_key("p.core.Store"), "no edge with no kinds is left");
        let (_, misfits) =
            apply_one(r#"{"id": "e", "op": "edge", "from": "p.core.Reader", "to": "p.core.Gone", "kind": "uses"}"#);
        assert_eq!(misfits, ["e edge p.core.Reader -> p.core.Gone uses: an end does not exist"]);
    }

    #[test]
    fn a_move_is_done_only_when_the_old_type_is_gone() {
        let start = graph();
        let mut end = start.clone();
        end.types.insert("p.read.Reader".into(), ty("p.read.Reader", "core/src/main/java/p/read/Reader.java"));
        let items = [item(r#"{"id": "m1", "op": "move", "type": "p.core.Reader", "to": "p.read.Reader"}"#)];
        let g = compare(&items, &start, &end, &crate::changes::diff(&start, &end, &BTreeMap::new()));
        assert_eq!(g.not_done, ["m1"]);
    }

    #[test]
    fn the_edges_that_are_not_planned_are_in_order() {
        let start = graph();
        let mut end = start.clone();
        for (from, to) in [
            ("p.core.Store", "p.app.App"),
            ("p.app.App", "p.core.Reader"),
            ("p.core.Reader", "p.app.App"),
            ("p.app.App", "p.core.StoreTest"),
        ] {
            end.edges.entry(from.into()).or_default().insert(to.into(), kind::FIELD);
        }
        let g = compare(&[], &start, &end, &[]);
        let order: Vec<(&str, &str)> = g.edges.iter().map(|e| (e.from.as_str(), e.to.as_str())).collect();
        assert_eq!(
            order,
            [
                ("p.app.App", "p.core.Reader"),
                ("p.app.App", "p.core.StoreTest"),
                ("p.core.Reader", "p.app.App"),
                ("p.core.Store", "p.app.App"),
            ]
        );
    }

    #[test]
    fn the_version_that_counts_must_exist() {
        let file =
            || VersionFile { title: None, base: None, branch: None, summary: None, items: Some(vec![]), split: None };
        let index = |agreed| Index { versions: vec![Entry { number: 1, date: None, note: None }], agreed };
        assert_eq!(
            Loaded::new("p", &index(Some(0)), vec![file()], vec![]).expect_err("v0"),
            "there is no version v000"
        );
        assert_eq!(
            Loaded::new("p", &index(Some(2)), vec![file()], vec![]).expect_err("v2"),
            "there is no version v002"
        );
        assert_eq!(Loaded::new("p", &index(Some(1)), vec![file()], vec![]).map(|p| p.counted), Ok(1));
    }

    #[test]
    fn the_list_breaks_ties_by_name_and_puts_no_date_last() {
        let p = |name: &str, date: Option<&str>| {
            let index =
                Index { versions: vec![Entry { number: 1, date: date.map(String::from), note: None }], agreed: None };
            let file =
                VersionFile { title: None, base: None, branch: None, summary: None, items: Some(vec![]), split: None };
            Loaded::new(name, &index, vec![file], vec![]).expect("a proposal")
        };
        let all = [p("none", None), p("b", Some("2026-01-01")), p("a", Some("2026-01-01"))];
        let names: Vec<String> = list(&all, None).expect("a list").into_iter().map(|s| s.name).collect();
        assert_eq!(names, ["a", "b", "none"]);
    }

    #[test]
    fn only_realized_as_notes_map_names_also_of_removals_and_edge_starts() {
        let items = [
            item(r#"{"id": "a1", "op": "add", "type": "p.Cache", "kind": "class"}"#),
            item(r#"{"id": "e1", "op": "edge", "from": "p.Cache", "to": "p.Store", "kind": "uses"}"#),
            item(r#"{"id": "r1", "op": "remove", "type": "p.Old"}"#),
        ];
        let note = |item: &str, kind: &str, fqn: &str| -> Note {
            serde_json::from_value(serde_json::json!({"item": item, "kind": kind, "text": "t", "fqn": fqn}))
                .expect("a note")
        };
        let m = mapped(&items, &[note("a1", "realized-as", "p.OrderCache"), note("r1", "realized-as", "p.Older")]);
        assert_eq!(m[1].from.as_deref(), Some("p.OrderCache"), "the start of an edge is mapped");
        assert_eq!(m[2].ty.as_deref(), Some("p.Older"), "a removal is mapped");
        let m = mapped(&items, &[note("a1", "note", "p.OrderCache")]);
        assert_eq!(m[0].ty.as_deref(), Some("p.Cache"), "a plain note maps nothing");
    }
}
