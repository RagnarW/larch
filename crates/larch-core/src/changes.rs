//! Change events between two snapshots: a type added, removed, moved, or changed in its signature or its body.
//!
//! The rules are in `docs/plan.md` ("Change events"), and the change corpus (`tests/changes/`) checks them.

use crate::{Snapshot, Type};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

/// A member of a type that other types can see: a method, a constructor, a field, an enum constant.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Member {
    /// The name in change events: `run`, or `<init>:Thing` for a constructor of `Thing`.
    pub name: String,
    /// Changes when the signature of the member changes.
    pub fingerprint: String,
    /// An abstract method, or an annotation element without a default value.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_abstract: bool,
}

/// What a change of a type is compared on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Shape {
    /// The ID of the file content. The same blob gives no change.
    pub blob: String,
    /// The members that other types can see, by a key that the analyser chooses (unique in the type). Shared
    /// between the snapshots that hold the same file.
    pub members: Arc<BTreeMap<String, Member>>,
    /// Changes when the code of the type changes, but not its comments or its formatting.
    pub body: String,
}

/// The kinds of change, in the order of the change list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum ChangeKind {
    Added,
    Removed,
    Moved,
    Sig,
    Body,
}

/// One change event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    /// The FQN of the type: the new FQN of a moved type, the old FQN of a removed type.
    pub fqn: String,
    pub kind: ChangeKind,
    /// The old FQN of a moved type.
    pub moved_from: Option<String>,
    /// For `Sig`: the names of the members that changed or were removed, sorted.
    pub members: Vec<String>,
    /// For `Sig`: an abstract member or the kind of the type changed.
    pub abstract_changed: bool,
    /// The type is test code (the old type for `Removed`, else the new type).
    pub test: bool,
}

impl Change {
    fn new(ty: &Type, kind: ChangeKind, moved_from: Option<&str>) -> Self {
        Self {
            fqn: ty.fqn.clone(),
            test: ty.test,
            kind,
            moved_from: moved_from.map(str::to_string),
            members: Vec::new(),
            abstract_changed: false,
        }
    }
}

/// The change events from `a` to `b`, sorted by kind, then FQN. `renames` holds the files that git sees as renamed:
/// old path → new path.
pub fn diff(a: &Snapshot, b: &Snapshot, renames: &BTreeMap<String, String>) -> Vec<Change> {
    let mut changes = Vec::new();
    let mut added: Vec<&Type> = Vec::new();
    for (fqn, tb) in &b.types {
        let Some(ta) = a.types.get(fqn) else {
            added.push(tb);
            continue;
        };
        if ta.shape.blob == tb.shape.blob {
            continue;
        }
        changes.extend(compare(ta, tb));
    }

    // The removed types by simple name, each list in FQN order.
    let mut removed: BTreeMap<&str, Vec<&Type>> = BTreeMap::new();
    for (fqn, ta) in &a.types {
        if !b.types.contains_key(fqn) {
            removed.entry(simple_name(fqn)).or_default().push(ta);
        }
    }

    // Moves from git's rename detection first: a type in a renamed file, also when the type has a new name.
    let renamed_to: HashMap<&str, &str> = renames.iter().map(|(old, new)| (new.as_str(), old.as_str())).collect();
    let mut not_matched: Vec<&Type> = Vec::new();
    for tb in added {
        let mut from: Option<&Type> = None;
        if let Some(old_path) = renamed_to.get(tb.path.as_str()) {
            for ta in removed.values().flatten() {
                if ta.path == *old_path && (from.is_none() || simple_name(&ta.fqn) == simple_name(&tb.fqn)) {
                    from = Some(ta);
                }
            }
        }
        match from {
            Some(ta) => {
                let list = removed.get_mut(simple_name(&ta.fqn)).expect("a removed type is in its list");
                list.retain(|t| t.fqn != ta.fqn);
                changes.push(Change::new(tb, ChangeKind::Moved, Some(&ta.fqn)));
            }
            None => not_matched.push(tb),
        }
    }

    // Then one removed and one added type with the same simple name.
    let mut added_names: HashMap<&str, usize> = HashMap::new();
    for tb in &not_matched {
        *added_names.entry(simple_name(&tb.fqn)).or_default() += 1;
    }
    for tb in not_matched {
        let name = simple_name(&tb.fqn);
        match removed.get_mut(name) {
            Some(list) if list.len() == 1 && added_names[name] == 1 => {
                let ta = list.remove(0);
                changes.push(Change::new(tb, ChangeKind::Moved, Some(&ta.fqn)));
            }
            _ => changes.push(Change::new(tb, ChangeKind::Added, None)),
        }
    }
    for ta in removed.values().flatten() {
        changes.push(Change::new(ta, ChangeKind::Removed, None));
    }
    changes.sort_by(|x, y| (x.kind, &x.fqn).cmp(&(y.kind, &y.fqn)));
    changes
}

/// A signature change, a body change, or none (only comments or formatting changed).
fn compare(ta: &Type, tb: &Type) -> Option<Change> {
    let (sa, sb) = (&ta.shape, &tb.shape);
    let mut names = BTreeSet::new();
    let mut abstract_changed = false;
    for (key, ma) in sa.members.iter() {
        if sb.members.get(key).is_none_or(|mb| mb.fingerprint != ma.fingerprint) {
            names.insert(ma.name.clone());
            abstract_changed |= ma.is_abstract;
        }
    }
    let members_added = sb.members.keys().any(|k| !sa.members.contains_key(k));
    for (key, mb) in sb.members.iter() {
        abstract_changed |= mb.is_abstract && !sa.members.get(key).is_some_and(|ma| ma.is_abstract);
    }
    let kind_changed = ta.kind != tb.kind;
    if !names.is_empty() || members_added || abstract_changed || kind_changed {
        let mut change = Change::new(tb, ChangeKind::Sig, None);
        change.members = names.into_iter().collect();
        change.abstract_changed = abstract_changed || kind_changed;
        return Some(change);
    }
    (sa.body != sb.body).then(|| Change::new(tb, ChangeKind::Body, None))
}

fn simple_name(fqn: &str) -> &str {
    fqn.rsplit('.').next().unwrap_or(fqn)
}

/// A short, stable hash of a text, for fingerprints. It does not change between runs, platforms or versions, so a
/// cache can keep it. FNV-1a, 64 bits.
pub fn fingerprint(text: &str) -> String {
    let mut hasher = Fingerprint::default();
    hasher.write(text);
    hasher.finish()
}

/// Builds a fingerprint from parts. Two lists of parts give the same fingerprint only when they are the same.
#[derive(Clone, Debug)]
pub struct Fingerprint(u64);

impl Default for Fingerprint {
    fn default() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
}

impl Fingerprint {
    /// Adds a part.
    pub fn write(&mut self, part: &str) {
        for byte in part.bytes().chain([0x1f]) {
            self.0 ^= u64::from(byte);
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }

    pub fn finish(&self) -> String {
        format!("{:016x}", self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// FQN, path, blob, members (key and fingerprint), body.
    type TestType<'a> = (&'a str, &'a str, &'a str, &'a [(&'a str, &'a str)], &'a str);

    fn snapshot(types: &[TestType]) -> Snapshot {
        let mut s = Snapshot::default();
        for (fqn, path, blob, members, body) in types {
            let members = members
                .iter()
                .map(|(key, fp)| {
                    (key.to_string(), Member { name: key.to_string(), fingerprint: fp.to_string(), is_abstract: false })
                })
                .collect();
            let ty = Type {
                fqn: fqn.to_string(),
                kind: "class".into(),
                path: path.to_string(),
                module: "m".into(),
                test: false,
                shape: Shape { blob: blob.to_string(), members: Arc::new(members), body: body.to_string() },
            };
            s.types.insert(fqn.to_string(), ty);
        }
        s
    }

    fn lines(changes: &[Change]) -> Vec<String> {
        changes.iter().map(|c| format!("{} {:?} {:?} {:?}", c.fqn, c.kind, c.moved_from, c.members)).collect()
    }

    #[test]
    fn the_same_blob_gives_no_change() {
        let a = snapshot(&[("p.A", "A.java", "1", &[("f", "x")], "b")]);
        let b = snapshot(&[("p.A", "A.java", "1", &[("f", "y")], "c")]);
        assert!(diff(&a, &b, &BTreeMap::new()).is_empty());
    }

    #[test]
    fn signature_then_body() {
        let a = snapshot(&[("p.A", "A.java", "1", &[("f", "x"), ("g", "x")], "b"), ("p.B", "B.java", "1", &[], "b")]);
        let b = snapshot(&[("p.A", "A.java", "2", &[("f", "y"), ("g", "x")], "b"), ("p.B", "B.java", "2", &[], "c")]);
        assert_eq!(lines(&diff(&a, &b, &BTreeMap::new())), ["p.A Sig None [\"f\"]", "p.B Body None []"]);
    }

    #[test]
    fn moves_by_rename_then_by_name() {
        let a = snapshot(&[("p.A", "p/A.java", "1", &[], ""), ("p.C", "p/C.java", "1", &[], "")]);
        let b = snapshot(&[("q.B", "q/B.java", "1", &[], ""), ("r.C", "r/C.java", "2", &[], "")]);
        let renames = BTreeMap::from([("p/A.java".to_string(), "q/B.java".to_string())]);
        assert_eq!(lines(&diff(&a, &b, &renames)), ["q.B Moved Some(\"p.A\") []", "r.C Moved Some(\"p.C\") []"]);
    }

    #[test]
    fn two_added_types_with_one_name_do_not_pair() {
        let a = snapshot(&[("p.A", "p/A.java", "1", &[], "")]);
        let b = snapshot(&[("q.A", "q/A.java", "2", &[], ""), ("r.A", "r/A.java", "3", &[], "")]);
        assert_eq!(
            lines(&diff(&a, &b, &BTreeMap::new())),
            ["q.A Added None []", "r.A Added None []", "p.A Removed None []"]
        );
    }

    #[test]
    fn fingerprints_are_stable() {
        assert_eq!(fingerprint(""), "af63d24c8601db8e");
        let mut two = Fingerprint::default();
        two.write("a");
        two.write("b");
        assert_ne!(two.finish(), fingerprint("ab"));
    }
}
