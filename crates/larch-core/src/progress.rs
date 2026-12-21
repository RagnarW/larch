//! The progress of a long build, for a page that waits for it: the steps so far, and the counts of the step now.
//! One thread writes it, others read it; each part is its own atomic or lock, so a reader may see a count of the step
//! before, for a moment.

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Default)]
pub struct Progress {
    steps: Mutex<Vec<String>>,
    done: AtomicUsize,
    total: AtomicUsize,
}

/// What a reader sees: the steps (the last is the one now), and how far the step now is, when it counts.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Seen {
    pub steps: Vec<String>,
    pub done: usize,
    pub total: usize,
}

impl Progress {
    /// A new build: no steps yet. Each build starts with it, so the list does not grow from build to build.
    pub fn restart(&self) {
        self.total.store(0, Ordering::Relaxed);
        self.done.store(0, Ordering::Relaxed);
        self.steps.lock().expect("the steps are not poisoned").clear();
    }

    /// A new step: the ones before are done. Its count starts at zero, with no total.
    pub fn begin(&self, step: impl Into<String>) {
        self.total.store(0, Ordering::Relaxed);
        self.done.store(0, Ordering::Relaxed);
        self.steps.lock().expect("the steps are not poisoned").push(step.into());
    }

    /// The step now counts to `total`.
    pub fn count_to(&self, total: usize) {
        self.total.store(total, Ordering::Relaxed);
    }

    pub fn add(&self, n: usize) {
        self.done.fetch_add(n, Ordering::Relaxed);
    }

    pub fn seen(&self) -> Seen {
        Seen {
            steps: self.steps.lock().expect("the steps are not poisoned").clone(),
            done: self.done.load(Ordering::Relaxed),
            total: self.total.load(Ordering::Relaxed),
        }
    }
}

/// A count as the page shows it: 21,000.
pub fn count(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_step_starts_its_count_again() {
        let p = Progress::default();
        assert_eq!(p.seen(), Seen { steps: vec![], done: 0, total: 0 });
        p.begin("Finding the stack");
        p.begin("Parsing 3 Java files");
        p.count_to(3);
        p.add(2);
        assert_eq!(
            p.seen(),
            Seen { steps: vec!["Finding the stack".into(), "Parsing 3 Java files".into()], done: 2, total: 3 }
        );
        p.begin("Building the timeline");
        assert_eq!((p.seen().done, p.seen().total, p.seen().steps.len()), (0, 0, 3));
        p.restart();
        assert_eq!(p.seen(), Seen { steps: vec![], done: 0, total: 0 });
    }

    #[test]
    fn a_count_has_a_comma_for_each_thousand() {
        assert_eq!([0, 999, 1000, 21000, 1234567].map(count), ["0", "999", "1,000", "21,000", "1,234,567"]);
    }
}
