//! The Java analyser of Larch. It reads Java sources with tree-sitter and resolves the names in them to
//! class-to-class edges. It reads syntax only: the rules are in `docs/plan.md`, and the corpus in `tests/corpus/`
//! checks them.

mod extract;
mod paths;
mod resolve;
mod shape;

pub use extract::{Extractor, FileFacts, TypeFacts};
pub use paths::{ROOT_MODULE, source_path};

use larch_core::{Analyser, BlobSource, Cache, Error, Shape, Snapshot, SourceFile};
use std::collections::{BTreeMap, HashMap};

/// Changes when the facts of a file change, so that old cache entries are not used.
pub const VERSION: &str = "java-2";

/// The Java analyser.
#[derive(Default)]
pub struct JavaAnalyser;

impl Analyser for JavaAnalyser {
    fn analyse(&self, files: &[SourceFile], blobs: &mut dyn BlobSource, cache: &dyn Cache) -> Result<Snapshot, Error> {
        let sources: Vec<&SourceFile> = files.iter().filter(|f| source_path(&f.path).is_some()).collect();
        let facts = facts_by_blob(&sources, blobs, cache)?;
        let by_path: BTreeMap<String, FileFacts> =
            sources.iter().map(|f| (f.path.clone(), facts[f.blob.as_str()].clone())).collect();
        let (types, edges) = resolve::resolve(&by_path);
        let blobs: HashMap<&str, &str> = sources.iter().map(|f| (f.path.as_str(), f.blob.as_str())).collect();
        let shapes = types
            .values()
            .filter_map(|t| {
                let simple = t.fqn.rsplit('.').next().unwrap_or(&t.fqn);
                let facts = by_path.get(&t.path)?.types.iter().find(|f| f.name == simple)?;
                let shape = Shape {
                    blob: blobs[t.path.as_str()].to_string(),
                    members: facts.members.clone(),
                    body: facts.body.clone(),
                };
                Some((t.fqn.clone(), shape))
            })
            .collect();
        let files = by_path
            .into_iter()
            .map(|(path, f)| Ok((path, serde_json::to_value(f)?)))
            .collect::<Result<_, serde_json::Error>>()?;
        Ok(Snapshot { types, edges, files, shapes })
    }
}

/// The facts of each blob: from the cache, or read and parsed, in parallel.
fn facts_by_blob<'a>(
    sources: &[&'a SourceFile],
    blobs: &mut dyn BlobSource,
    cache: &dyn Cache,
) -> Result<HashMap<&'a str, FileFacts>, Error> {
    let mut facts: HashMap<&str, FileFacts> = HashMap::new();
    let mut missing: Vec<&str> = Vec::new();
    for source in sources {
        let blob = source.blob.as_str();
        if facts.contains_key(blob) || missing.contains(&blob) {
            continue;
        }
        match cache.get(&cache_key(blob)).and_then(|bytes| serde_json::from_slice::<FileFacts>(&bytes).ok()) {
            Some(cached) => {
                facts.insert(blob, cached);
            }
            None => missing.push(blob),
        }
    }
    if missing.is_empty() {
        return Ok(facts);
    }
    let contents = blobs.read_blobs(&missing)?;
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(missing.len());
    let chunk = missing.len().div_ceil(threads);
    let parsed: Vec<(&str, FileFacts)> = std::thread::scope(|scope| {
        let handles: Vec<_> = missing
            .chunks(chunk)
            .map(|ids| {
                let contents = &contents;
                scope.spawn(move || {
                    let mut extractor = Extractor::new();
                    ids.iter()
                        .map(|id| {
                            let Some(bytes) = contents.get(*id) else {
                                let error = Some("the blob could not be read".to_string());
                                return (*id, FileFacts { error, ..Default::default() });
                            };
                            let f = extractor.extract(bytes);
                            if let Ok(json) = serde_json::to_vec(&f) {
                                cache.put(&cache_key(id), &json);
                            }
                            (*id, f)
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        handles.into_iter().flat_map(|h| h.join().expect("a parser thread does not panic")).collect()
    });
    facts.extend(parsed);
    Ok(facts)
}

fn cache_key(blob: &str) -> String {
    let (dir, rest) = blob.split_at(blob.len().min(2));
    format!("{VERSION}/{dir}/{rest}.json")
}
