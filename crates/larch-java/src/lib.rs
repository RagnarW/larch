//! The Java analyser of Larch. It reads Java sources with tree-sitter and resolves the names in them to
//! class-to-class edges. It reads syntax only: the rules are in `docs/plan.md`, and the corpus in `tests/corpus/`
//! checks them.

mod extract;
mod paths;
mod resolve;
mod shape;

pub use extract::{Extractor, FileFacts, TypeFacts};
pub use paths::{ROOT_MODULE, source_path};

use larch_core::{Analyser, BlobSource, Cache, Error, Snapshot, SourceFile};
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

/// Changes when the facts of a file change, so that old cache entries are not used.
pub const VERSION: &str = "java-3";

/// The Java analyser. It keeps the facts of each blob that it read in memory, so a second commit of the same
/// repository reads and parses only the files that changed.
#[derive(Default)]
pub struct JavaAnalyser {
    memo: Mutex<HashMap<String, Arc<FileFacts>>>,
    /// The files parsed, and the files read from the cache.
    pub parsed: AtomicUsize,
    pub from_cache: AtomicUsize,
}

impl Analyser for JavaAnalyser {
    fn analyse(&self, files: &[SourceFile], blobs: &mut dyn BlobSource, cache: &dyn Cache) -> Result<Snapshot, Error> {
        let sources: Vec<&SourceFile> = files.iter().filter(|f| source_path(&f.path).is_some()).collect();
        let facts = self.facts_by_blob(&sources, blobs, cache)?;
        let by_path: BTreeMap<String, Arc<FileFacts>> =
            sources.iter().map(|f| (f.path.clone(), facts[f.blob.as_str()].clone())).collect();
        let (mut types, edges) = resolve::resolve(&by_path);
        let blobs: HashMap<&str, &str> = sources.iter().map(|f| (f.path.as_str(), f.blob.as_str())).collect();
        for t in types.values_mut() {
            t.shape.blob = blobs[t.path.as_str()].to_string();
        }
        let files = by_path.into_iter().map(|(path, f)| (path, f.error.clone())).collect();
        Ok(Snapshot { types, edges, files })
    }
}

impl JavaAnalyser {
    /// The facts of each blob: from memory, from the cache, or read and parsed, in parallel.
    fn facts_by_blob(
        &self,
        sources: &[&SourceFile],
        blobs: &mut dyn BlobSource,
        cache: &dyn Cache,
    ) -> Result<HashMap<String, Arc<FileFacts>>, Error> {
        let mut memo = self.memo.lock().expect("the memo lock is not poisoned");
        let mut facts: HashMap<String, Arc<FileFacts>> = HashMap::new();
        let mut missing: Vec<&str> = Vec::new();
        for source in sources {
            let blob = source.blob.as_str();
            if facts.contains_key(blob) || missing.contains(&blob) {
                continue;
            }
            if let Some(known) = memo.get(blob) {
                facts.insert(blob.to_string(), known.clone());
                continue;
            }
            match cache.get(&cache_key(blob)).and_then(|bytes| serde_json::from_slice::<FileFacts>(&bytes).ok()) {
                Some(cached) => {
                    self.from_cache.fetch_add(1, Ordering::Relaxed);
                    facts.insert(blob.to_string(), Arc::new(cached));
                }
                None => missing.push(blob),
            }
        }
        if !missing.is_empty() {
            self.parsed.fetch_add(missing.len(), Ordering::Relaxed);
            facts.extend(parse(&missing, blobs, cache)?.into_iter().map(|(id, f)| (id.to_string(), Arc::new(f))));
        }
        for (blob, f) in &facts {
            memo.entry(blob.clone()).or_insert_with(|| f.clone());
        }
        Ok(facts)
    }
}

/// The stack of a parser thread: the walks of a syntax tree recurse, up to [`extract::MAX_DEPTH`] levels. The default
/// 2 MiB holds about 5000 levels of nested brackets; this is a wide margin above the limit. It is reserved, and only
/// the pages that a deep file uses are taken.
pub const PARSER_STACK: usize = 64 << 20;

/// Reads and parses blobs, in parallel, and puts their facts in the cache.
fn parse<'a>(
    missing: &[&'a str],
    blobs: &mut dyn BlobSource,
    cache: &dyn Cache,
) -> Result<Vec<(&'a str, FileFacts)>, Error> {
    let contents = blobs.read_blobs(missing)?;
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(missing.len());
    let chunk = missing.len().div_ceil(threads);
    std::thread::scope(|scope| -> Result<Vec<(&'a str, FileFacts)>, Error> {
        let handles: Vec<_> = missing
            .chunks(chunk)
            .map(|ids| {
                let contents = &contents;
                std::thread::Builder::new().stack_size(PARSER_STACK).spawn_scoped(scope, move || {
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
            .collect::<Result<Vec<_>, _>>()?;
        // A panic in a parser thread is an error of this analysis, not a panic of the caller (the live server).
        let mut facts = Vec::new();
        for h in handles {
            facts.extend(h.join().map_err(|_| "a parser thread stopped with a panic")?);
        }
        Ok(facts)
    })
}

fn cache_key(blob: &str) -> String {
    let (dir, rest) = blob.split_at(blob.len().min(2));
    format!("{VERSION}/{dir}/{rest}.json")
}
