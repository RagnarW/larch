//! The Java analyser of Larch. It reads Java sources with tree-sitter and resolves the names in them to
//! class-to-class edges. It reads syntax only: the rules are in `docs/plan.md`, and the corpus in `tests/corpus/`
//! checks them.

mod extract;
mod paths;
mod resolve;
mod shape;

pub use extract::{Extractor, FileFacts, TypeFacts};
pub use paths::{ROOT_MODULE, source_path};

use larch_core::progress::{Progress, count};
use larch_core::{Analyser, BlobSource, Cache, Error, MAX_BLOB, Snapshot, SourceFile};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};

/// Changes when the facts of a file change, so that old cache entries are not used.
pub const VERSION: &str = "java-4";

/// The Java analyser. It keeps the facts of each blob that it read in memory, so a second commit of the same
/// repository reads and parses only the files that changed.
#[derive(Default)]
pub struct JavaAnalyser {
    memo: Mutex<HashMap<String, Arc<FileFacts>>>,
    /// The files parsed, and the files read from the cache.
    pub parsed: AtomicUsize,
    pub from_cache: AtomicUsize,
    /// Where a large parse reports its steps and its count, for a page that waits for it.
    pub progress: Arc<Progress>,
}

/// A parse of fewer files is no step of its own in the progress: a commit, not a tree.
const REPORTED: usize = 100;

/// Fewer cache entries than this are read in the calling thread: starting threads would cost more.
const INLINE: usize = 32;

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
        // A panic while the lock was held (a thread of the analysis) leaves the memo as it was: still good to use.
        let mut memo = self.memo.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut facts: HashMap<String, Arc<FileFacts>> = HashMap::new();
        // Each blob once (a set: a tree has tens of thousands), first from memory.
        let mut seen: HashSet<&str> = HashSet::new();
        let mut wanted: Vec<&str> = Vec::new();
        for source in sources {
            let blob = source.blob.as_str();
            if !seen.insert(blob) {
                continue;
            }
            match memo.get(blob) {
                Some(known) => {
                    facts.insert(blob.to_string(), known.clone());
                }
                None => wanted.push(blob),
            }
        }
        // Then from the cache: a file for each blob, read and decoded, on all cores when there are many (a tree; a commit
        // has a few, and threads would cost more than they save).
        let read = |blob: &str| cache.get(&cache_key(blob)).and_then(|b| serde_json::from_slice::<FileFacts>(&b).ok());
        let cached: Vec<(&str, Option<FileFacts>)> = match wanted.len() < INLINE {
            true => wanted.iter().map(|blob| (*blob, read(blob))).collect(),
            false => on_all_cores(&wanted, || (), |(), blob| (*blob, read(blob)))?,
        };
        let mut missing: Vec<&str> = Vec::new();
        for (blob, found) in cached {
            match found {
                Some(f) => {
                    self.from_cache.fetch_add(1, Ordering::Relaxed);
                    facts.insert(blob.to_string(), Arc::new(f));
                }
                None => missing.push(blob),
            }
        }
        // In the order of the IDs: the cache answers in no order, and git reads a pack faster in some order.
        missing.sort_unstable();
        if !missing.is_empty() {
            self.parsed.fetch_add(missing.len(), Ordering::Relaxed);
            let progress = (missing.len() >= REPORTED).then_some(self.progress.as_ref());
            let parsed = parse(&missing, blobs, cache, progress)?;
            facts.extend(parsed.into_iter().map(|(id, f)| (id.to_string(), Arc::new(f))));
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

/// Reads and parses blobs, in parallel, and puts their facts in the cache. With `progress`: a step for the read (it
/// can fetch the blobs from GitHub) and one for the parse, which counts the files.
fn parse<'a>(
    missing: &[&'a str],
    blobs: &mut dyn BlobSource,
    cache: &dyn Cache,
    progress: Option<&Progress>,
) -> Result<Vec<(&'a str, FileFacts)>, Error> {
    if let Some(p) = progress {
        p.begin(format!("Reading {} Java files", count(missing.len())));
    }
    let contents = blobs.read_blobs(missing)?;
    if let Some(p) = progress {
        p.begin(format!("Parsing {} Java files", count(missing.len())));
        p.count_to(missing.len());
    }
    let budget = Budget::default();
    let facts = on_all_cores(missing, Extractor::new, |extractor, id| {
        let Some(bytes) = contents.get(*id) else {
            let error = Some("the blob could not be read".to_string());
            return (*id, FileFacts { error, ..Default::default() });
        };
        let f = match bytes.len() > MAX_BLOB {
            true => FileFacts {
                error: Some(format!("larger than {} MiB: not parsed", MAX_BLOB >> 20)),
                ..Default::default()
            },
            false => {
                let _taken = budget.take(bytes.len());
                extractor.extract(bytes)
            }
        };
        if let Ok(json) = serde_json::to_vec(&f) {
            cache.put(&cache_key(id), &json);
        }
        if let Some(p) = progress {
            p.add(1);
        }
        (*id, f)
    })?;
    // What comes after a large parse: the types are resolved, and the commits compared.
    if let Some(p) = progress {
        p.begin("Resolving the types and comparing the commits");
    }
    Ok(facts)
}

/// The most bytes of files that the threads of a parse parse at the same time. A parse takes 100 to 150 times the size
/// of its file in memory: the budget bounds the memory of a parse on any number of cores (a pull request can split a
/// large file in many files just below [`MAX_BLOB`]). Small files run side by side; large ones one after the other.
const PARSE_BUDGET: usize = MAX_BLOB;

/// The bytes of the files that are being parsed, at most [`PARSE_BUDGET`]. Each `parse` makes its own: this bounds the
/// memory of the process only because one analysis runs at a time (the lock on the memo of [`JavaAnalyser`]).
#[derive(Default)]
struct Budget {
    used: Mutex<usize>,
    freed: Condvar,
}

impl Budget {
    /// Waits until `bytes` fit in the budget, and takes them until the guard drops (also on a panic). A file larger
    /// than the budget takes all of it, so it runs alone and never waits forever.
    fn take(&self, bytes: usize) -> Taken<'_> {
        let bytes = bytes.min(PARSE_BUDGET);
        let mut used = self.used.lock().unwrap_or_else(|e| e.into_inner());
        while *used + bytes > PARSE_BUDGET {
            used = self.freed.wait(used).unwrap_or_else(|e| e.into_inner());
        }
        *used += bytes;
        Taken { budget: self, bytes }
    }
}

/// Bytes taken from a [`Budget`]: given back when it drops.
struct Taken<'a> {
    budget: &'a Budget,
    bytes: usize,
}

impl Drop for Taken<'_> {
    fn drop(&mut self) {
        *self.budget.used.lock().unwrap_or_else(|e| e.into_inner()) -= self.bytes;
        self.budget.freed.notify_all();
    }
}

/// Runs `work` on each item, on all cores, with the stack of a parser thread. Each thread takes the next item from a
/// shared counter, so a few large items (a generated parser) keep one thread busy while the others take the rest; fixed
/// chunks would leave the others waiting. `state` makes the state of each thread. The results come in no order. A
/// panic in a thread, or a thread that cannot start, is an error of this analysis, not a panic of the caller (the live
/// server): every thread that started is joined first.
fn on_all_cores<'a, T: Sync, S, R: Send>(
    items: &'a [T],
    state: impl Fn() -> S + Sync,
    work: impl Fn(&mut S, &'a T) -> R + Sync,
) -> Result<Vec<R>, Error> {
    if items.is_empty() {
        return Ok(Vec::new());
    }
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(items.len());
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| -> Result<Vec<R>, Error> {
        // A thread that cannot start ends the start of more; the ones that started are joined below all the same.
        let mut handles = Vec::with_capacity(threads);
        let mut not_started = None;
        for _ in 0..threads {
            let started = std::thread::Builder::new().stack_size(PARSER_STACK).spawn_scoped(scope, || {
                let mut own = state();
                let mut out = Vec::new();
                while let Some(item) = items.get(next.fetch_add(1, Ordering::Relaxed)) {
                    out.push(work(&mut own, item));
                }
                out
            });
            match started {
                Ok(handle) => handles.push(handle),
                Err(e) => {
                    not_started = Some(e);
                    break;
                }
            }
        }
        // Every thread is joined, also after a panic: the scope panics when a thread that panicked is not joined.
        let mut all = Vec::with_capacity(items.len());
        let mut panicked = false;
        for h in handles {
            match h.join() {
                Ok(out) => all.extend(out),
                Err(_) => panicked = true,
            }
        }
        match (not_started, panicked) {
            (Some(e), _) => Err(format!("a thread of the analysis could not start: {e}").into()),
            (None, true) => Err("a thread of the analysis stopped with a panic".into()),
            (None, false) => Ok(all),
        }
    })
}

fn cache_key(blob: &str) -> String {
    let (dir, rest) = blob.split_at(blob.len().min(2));
    format!("{VERSION}/{dir}/{rest}.json")
}

#[cfg(test)]
mod progress_tests {
    use super::*;
    use larch_core::NoCache;

    /// Blobs in memory.
    struct Blobs(HashMap<String, Vec<u8>>);

    impl BlobSource for Blobs {
        fn read_blobs(&mut self, ids: &[&str]) -> Result<HashMap<String, Vec<u8>>, Error> {
            Ok(ids.iter().filter_map(|id| Some((id.to_string(), self.0.get(*id)?.clone()))).collect())
        }
    }

    fn files(n: usize) -> (Vec<SourceFile>, Blobs) {
        let files = (0..n)
            .map(|i| SourceFile { path: format!("m/src/main/java/p/C{i}.java"), blob: format!("{i:040x}") })
            .collect::<Vec<_>>();
        let blobs: HashMap<String, Vec<u8>> = files
            .iter()
            .enumerate()
            .map(|(i, f)| (f.blob.clone(), format!("package p; class C{i} {{}}").into_bytes()))
            .collect();
        (files, Blobs(blobs))
    }

    /// A parse of a tree reports a read, a parse that counts each file, and what comes after it; a parse of a commit
    /// (fewer than `REPORTED` files) reports nothing.
    #[test]
    fn a_large_parse_reports_its_steps_and_counts_each_file() {
        let analyser = JavaAnalyser::default();
        let (few, mut blobs) = files(REPORTED - 1);
        analyser.analyse(&few, &mut blobs, &NoCache).expect("the analysis");
        assert_eq!(analyser.progress.seen().steps, Vec::<String>::new());

        let analyser = JavaAnalyser::default();
        let (many, mut blobs) = files(1200);
        analyser.analyse(&many, &mut blobs, &NoCache).expect("the analysis");
        let seen = analyser.progress.seen();
        assert_eq!(
            seen.steps,
            ["Reading 1,200 Java files", "Parsing 1,200 Java files", "Resolving the types and comparing the commits"]
        );
        // The last step does not count; the parse counted to its total before it.
        assert_eq!((seen.done, seen.total), (0, 0));
    }
}

#[cfg(test)]
mod parallel_tests {
    use super::*;

    #[test]
    fn on_all_cores_gives_each_result_once() {
        assert_eq!(on_all_cores(&[] as &[u32], || (), |(), n| *n).expect("no items"), Vec::<u32>::new());
        assert_eq!(on_all_cores(&[7], || (), |(), n| *n * 2).expect("one item"), [14]);
        let items: Vec<u32> = (0..1000).collect();
        let mut out = on_all_cores(
            &items,
            || 0u32,
            |seen, n| {
                *seen += 1;
                *n
            },
        )
        .expect("many items");
        out.sort_unstable();
        assert_eq!(out, items, "each item once, none twice");
    }

    /// A panic in a thread is an error, also when two threads panic: the scope panics when one that panicked is not
    /// joined.
    #[test]
    fn a_panic_in_two_threads_is_an_error_not_a_panic() {
        let items: Vec<u32> = (0..200).collect();
        let result = on_all_cores(
            &items,
            || (),
            |(), n| {
                if *n == 3 || *n == 150 {
                    panic!("a bad file");
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
                *n
            },
        );
        assert!(result.is_err());
    }

    /// A file above [`MAX_BLOB`] is not parsed (its parse would take gigabytes): its error, cached, and no types.
    #[test]
    fn a_file_larger_than_the_limit_is_not_parsed() {
        struct Large;
        impl BlobSource for Large {
            fn read_blobs(&mut self, ids: &[&str]) -> Result<HashMap<String, Vec<u8>>, Error> {
                let mut text = b"package p; class Big {}\n".to_vec();
                text.resize(MAX_BLOB + 1, b' ');
                Ok(ids.iter().map(|id| (id.to_string(), text.clone())).collect())
            }
        }
        #[derive(Default)]
        struct Kept(Mutex<HashMap<String, Vec<u8>>>);
        impl Cache for Kept {
            fn get(&self, key: &str) -> Option<Vec<u8>> {
                self.0.lock().expect("the cache").get(key).cloned()
            }
            fn put(&self, key: &str, value: &[u8]) {
                self.0.lock().expect("the cache").insert(key.to_string(), value.to_vec());
            }
        }
        let files = [SourceFile { path: "m/src/main/java/p/Big.java".to_string(), blob: "b".repeat(40) }];
        let cache = Kept::default();
        let snapshot = JavaAnalyser::default().analyse(&files, &mut Large, &cache).expect("the analysis");
        assert_eq!(snapshot.files["m/src/main/java/p/Big.java"].as_deref(), Some("larger than 4 MiB: not parsed"));
        assert!(snapshot.types.is_empty());
        // The next analysis takes the error from the cache, and reads no blob.
        let again = JavaAnalyser::default();
        again.analyse(&files, &mut Large, &cache).expect("the analysis from the cache");
        assert_eq!(again.parsed.load(Ordering::Relaxed), 0);
    }

    /// A file starts its parse only when the bytes of the files in the parse fit in the budget; a file larger than the
    /// budget runs alone; small files run side by side.
    #[test]
    fn the_budget_lets_a_file_start_only_when_the_bytes_in_the_parse_fit() {
        use std::sync::mpsc;
        use std::time::Duration;
        let budget = Arc::new(Budget::default());
        let first = budget.take(3 << 20);
        let (started, waiting) = mpsc::channel();
        let shared = Arc::clone(&budget);
        let second = std::thread::spawn(move || {
            let _taken = shared.take(3 << 20);
            started.send(()).expect("the test waits");
        });
        assert!(waiting.recv_timeout(Duration::from_millis(300)).is_err(), "the second waits for the first");
        drop(first);
        waiting.recv_timeout(Duration::from_secs(10)).expect("the second starts when the first is done");
        second.join().expect("no panic");
        drop(budget.take(100 << 20));
        let (_a, _b) = (budget.take(1000), budget.take(1000));
    }

    /// Two paths with the same content are one blob: parsed once, counted once.
    #[test]
    fn a_blob_under_two_paths_is_parsed_and_counted_once() {
        struct One;
        impl BlobSource for One {
            fn read_blobs(&mut self, ids: &[&str]) -> Result<HashMap<String, Vec<u8>>, Error> {
                Ok(ids.iter().map(|id| (id.to_string(), b"package p; class A {}".to_vec())).collect())
            }
        }
        let files = ["m/src/main/java/p/A.java", "n/src/main/java/p/A.java"]
            .map(|path| SourceFile { path: path.to_string(), blob: "a".repeat(40) });
        let analyser = JavaAnalyser::default();
        analyser.analyse(&files, &mut One, &larch_core::NoCache).expect("the analysis");
        assert_eq!(analyser.parsed.load(Ordering::Relaxed), 1);
        assert_eq!(analyser.from_cache.load(Ordering::Relaxed), 0);
    }
}
