//! The model of Larch that does not depend on the language: types, edges, edge kinds and change events.
//!
//! This crate does no I/O. Git access and the cache come in through [`BlobSource`] and [`Cache`], so the same code
//! can run natively and as WebAssembly.

pub mod changes;
pub mod flow;
pub mod progress;
pub mod proposal;
pub mod rank;
pub mod timeline;

pub use changes::{Change, ChangeKind, Member, Shape};

use serde::Serialize;
use std::collections::{BTreeMap, HashMap};

/// An error with a message for the user.
pub type Error = Box<dyn std::error::Error + Send + Sync>;

/// The edge kinds, as bits. An edge from one type to another can have several kinds.
pub mod kind {
    pub const EXTENDS: u8 = 1;
    pub const IMPLEMENTS: u8 = 2;
    pub const FIELD: u8 = 4;
    pub const SIGNATURE: u8 = 8;
    pub const BODY: u8 = 16;
    /// The source constructs the target (`new Target(...)`).
    pub const CREATES: u8 = 32;

    /// The names of the kinds, in bit order.
    pub const NAMES: [&str; 6] = ["extends", "implements", "field", "signature", "body", "creates"];

    /// The names of the kinds in `bits`, in bit order.
    pub fn names(bits: u8) -> Vec<&'static str> {
        NAMES.iter().enumerate().filter(|(i, _)| bits & (1 << i) != 0).map(|(_, n)| *n).collect()
    }
}

/// A top-level type at one commit.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Type {
    pub fqn: String,
    /// `class`, `abstract class`, `interface`, `enum`, `record` or `annotation` for Java.
    pub kind: String,
    pub path: String,
    pub module: String,
    pub test: bool,
    /// What a change of the type is compared on. Not part of the JSON.
    #[serde(skip)]
    pub shape: Shape,
}

/// A file of a commit: its path and the ID of its content.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceFile {
    pub path: String,
    pub blob: String,
}

/// What an analyser gives for one commit.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    /// The types, by FQN.
    pub types: BTreeMap<String, Type>,
    /// Source FQN → target FQN → edge kinds (bits of [`kind`]).
    pub edges: BTreeMap<String, BTreeMap<String, u8>>,
    /// Each file that the analyser read, by path: `None`, or a short text when the file does not parse.
    pub files: BTreeMap<String, Option<String>>,
}

/// The largest source file that an analyser parses, in bytes. A parse takes about 100 to 150 times the size of the file
/// in memory, on each core: a generated or hostile file of 100 MB would take gigabytes.
pub const MAX_BLOB: usize = 4 << 20;

/// Reads the content of files by blob ID.
pub trait BlobSource {
    /// The content of each blob in `ids`. A blob larger than [`MAX_BLOB`] can come cut after `MAX_BLOB + 1` bytes: no
    /// analyser parses it, so its whole content need not be in memory.
    fn read_blobs(&mut self, ids: &[&str]) -> Result<HashMap<String, Vec<u8>>, Error>;
}

/// A store for facts, keyed by a text that holds the blob ID and the analyser version. It can lose entries at any
/// time.
pub trait Cache: Sync {
    fn get(&self, key: &str) -> Option<Vec<u8>>;
    fn put(&self, key: &str, value: &[u8]);
}

/// A cache that keeps nothing.
pub struct NoCache;

impl Cache for NoCache {
    fn get(&self, _key: &str) -> Option<Vec<u8>> {
        None
    }

    fn put(&self, _key: &str, _value: &[u8]) {}
}

/// Finds the types and the edges between them in the files of one commit.
pub trait Analyser {
    /// `files` holds all files of the commit. The analyser picks the ones that it reads.
    fn analyse(&self, files: &[SourceFile], blobs: &mut dyn BlobSource, cache: &dyn Cache) -> Result<Snapshot, Error>;
}

#[cfg(test)]
mod tests {
    use super::kind;

    #[test]
    fn kind_names_are_in_bit_order() {
        assert_eq!(kind::names(kind::BODY | kind::EXTENDS | kind::CREATES), ["extends", "body", "creates"]);
        assert!(kind::names(0).is_empty());
    }
}
