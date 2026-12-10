//! From the facts of each file to the types of a commit and the edges between them.

use crate::extract::{FileFacts, TypeFacts};
use crate::paths::source_path;
use larch_core::kind::{BODY, CREATES};
use larch_core::{Shape, Type};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

/// Source FQN → target FQN → edge kinds.
pub type Edges = BTreeMap<String, BTreeMap<String, u8>>;

struct Owner<'a> {
    file: &'a FileFacts,
    facts: &'a TypeFacts,
    package: &'a str,
}

/// The types and edges of the files of one commit, by path.
pub fn resolve(files: &BTreeMap<String, Arc<FileFacts>>) -> (BTreeMap<String, Type>, Edges) {
    let mut types: BTreeMap<String, Type> = BTreeMap::new();
    let mut owners: HashMap<String, Owner> = HashMap::new();
    // In path order. For an FQN that two files declare, the first wins, but main code wins over test code.
    for (path, file) in files {
        let file: &FileFacts = file;
        let Some((module, test)) = source_path(path) else { continue };
        for facts in &file.types {
            let fqn =
                if file.package.is_empty() { facts.name.clone() } else { format!("{}.{}", file.package, facts.name) };
            let replace = types.get(&fqn).is_none_or(|previous| previous.test && !test);
            if replace {
                let t = Type {
                    fqn: fqn.clone(),
                    kind: facts.kind.clone(),
                    path: path.clone(),
                    module: module.clone(),
                    test,
                    // The analyser adds the blob.
                    shape: Shape { blob: String::new(), members: facts.members.clone(), body: facts.body.clone() },
                };
                types.insert(fqn.clone(), t);
                owners.insert(fqn, Owner { file, facts, package: &file.package });
            }
        }
    }
    let known: HashSet<&str> = types.keys().map(String::as_str).collect();
    let mut edges = Edges::new();
    for (fqn, owner) in &owners {
        edges.insert(fqn.clone(), type_edges(fqn, owner, &known));
    }
    (types, edges)
}

fn type_edges(fqn: &str, owner: &Owner, known: &HashSet<&str>) -> BTreeMap<String, u8> {
    // For two imports with the same simple name, the last one counts.
    let imports: HashMap<&str, &str> =
        owner.file.imports.iter().map(|i| (i.rsplit('.').next().unwrap_or(i), i.as_str())).collect();
    let mut edges: BTreeMap<String, u8> = BTreeMap::new();
    for (name, bits) in &owner.facts.refs {
        if let Some(target) = resolve_name(name, fqn, owner, &imports, known)
            && target != fqn
        {
            *edges.entry(target).or_insert(0) |= bits;
        }
    }
    for (target, bits) in edges.iter_mut() {
        if owner.facts.creates.contains(simple(target)) {
            *bits |= CREATES;
        }
    }
    for holder in &owner.file.static_import_types {
        if let Some(target) = fold(holder, known)
            && target != fqn
        {
            *edges.entry(target).or_insert(0) |= BODY;
        }
    }
    edges
}

fn resolve_name(
    name: &str,
    fqn: &str,
    owner: &Owner,
    imports: &HashMap<&str, &str>,
    known: &HashSet<&str>,
) -> Option<String> {
    let (first, rest) = match name.find('.') {
        Some(dot) => (&name[..dot], &name[dot..]),
        None => (name, ""),
    };
    if first == owner.facts.name || owner.facts.local_names.contains(first) {
        return Some(fqn.to_string());
    }
    if !rest.is_empty() && first.starts_with(char::is_lowercase) {
        return fold(name, known);
    }
    if let Some(import) = imports.get(first) {
        return fold(&format!("{import}{rest}"), known);
    }
    let same_package = if owner.package.is_empty() { first.to_string() } else { format!("{}.{first}", owner.package) };
    if known.contains(same_package.as_str()) {
        return Some(same_package);
    }
    owner.file.wildcard_imports.iter().map(|w| format!("{w}.{first}")).find(|c| known.contains(c.as_str()))
}

/// The longest prefix of a dotted name that is a known type: `a.b.Outer` for `a.b.Outer.Inner`.
fn fold(name: &str, known: &HashSet<&str>) -> Option<String> {
    let mut candidate = name;
    loop {
        if known.contains(candidate) {
            return Some(candidate.to_string());
        }
        candidate = &candidate[..candidate.rfind('.')?];
    }
}

fn simple(fqn: &str) -> &str {
    fqn.rsplit('.').next().unwrap_or(fqn)
}
