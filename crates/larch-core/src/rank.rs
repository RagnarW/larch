//! Ranks the types near a change: personalized PageRank on an undirected, weighted graph of the production types.
//! The rules are in `docs/plan.md` ("Context and related types").

use crate::{Snapshot, kind};
use std::collections::{BTreeMap, HashMap, HashSet};

/// A type and its score.
#[derive(Clone, Debug, PartialEq)]
pub struct Scored {
    pub fqn: String,
    pub score: f64,
}

/// The weight of an edge in the ranking, from its strongest kind.
pub fn weight(bits: u8) -> f64 {
    if bits & (kind::EXTENDS | kind::IMPLEMENTS) != 0 {
        1.0
    } else if bits & kind::FIELD != 0 {
        0.7
    } else if bits & kind::SIGNATURE != 0 {
        0.5
    } else {
        0.3
    }
}

/// The production types of one snapshot as an undirected, weighted graph, in compact arrays. The types are in FQN
/// order and the neighbours of a type in index order, so the sums add up in a fixed order.
pub struct Ranker {
    ids: Vec<String>,
    index: HashMap<String, usize>,
    neighbours: Vec<Vec<usize>>,
    weights: Vec<Vec<f64>>,
    weighted_degree: Vec<f64>,
}

impl Ranker {
    pub fn new(snapshot: &Snapshot) -> Self {
        // BTreeMap: the types in FQN order.
        let ids: Vec<String> = snapshot.types.values().filter(|t| !t.test).map(|t| t.fqn.clone()).collect();
        let index: HashMap<String, usize> = ids.iter().enumerate().map(|(i, f)| (f.clone(), i)).collect();
        let mut adjacency: Vec<BTreeMap<usize, f64>> = vec![BTreeMap::new(); ids.len()];
        for (source, targets) in &snapshot.edges {
            let Some(&s) = index.get(source) else { continue };
            for (target, bits) in targets {
                let Some(&t) = index.get(target) else { continue };
                if t == s {
                    continue;
                }
                let w = weight(*bits);
                for (a, b) in [(s, t), (t, s)] {
                    let entry = adjacency[a].entry(b).or_insert(w);
                    *entry = entry.max(w);
                }
            }
        }
        let neighbours = adjacency.iter().map(|m| m.keys().copied().collect()).collect();
        let weights: Vec<Vec<f64>> = adjacency.iter().map(|m| m.values().copied().collect()).collect();
        let weighted_degree = weights.iter().map(|w| w.iter().fold(0.0, |sum, x| sum + x)).collect();
        Self { ids, index, neighbours, weights, weighted_degree }
    }

    /// Personalized PageRank from the seeds (40 steps, restart 0.15), divided by the square root of the weighted
    /// degree. The `k` best types that are not in `exclude`, by score, then by FQN.
    pub fn ppr(&self, seeds: &HashSet<String>, exclude: &HashSet<String>, k: usize) -> Vec<Scored> {
        const RESTART: f64 = 0.15;
        let n = self.ids.len();
        let seed_index: Vec<usize> = seeds.iter().filter_map(|s| self.index.get(s).copied()).collect();
        if seed_index.is_empty() {
            return Vec::new();
        }
        let mut p0 = vec![0.0; n];
        for &i in &seed_index {
            p0[i] = 1.0 / seed_index.len() as f64;
        }
        let mut p = p0.clone();
        for _ in 0..40 {
            let mut next = vec![0.0; n];
            let mut dangling = 0.0;
            for i in 0..n {
                if p[i] == 0.0 {
                    continue;
                }
                if self.weighted_degree[i] == 0.0 {
                    dangling += p[i];
                    continue;
                }
                let share = (1.0 - RESTART) * p[i] / self.weighted_degree[i];
                for (j, &neighbour) in self.neighbours[i].iter().enumerate() {
                    next[neighbour] += share * self.weights[i][j];
                }
            }
            for i in 0..n {
                next[i] += (RESTART + (1.0 - RESTART) * dangling) * p0[i];
            }
            p = next;
        }
        let score: Vec<f64> =
            (0..n).map(|i| if p[i] < 1e-6 { 0.0 } else { p[i] / self.weighted_degree[i].max(1.0).sqrt() }).collect();
        self.top(&score, exclude, k)
    }

    fn top(&self, score: &[f64], exclude: &HashSet<String>, k: usize) -> Vec<Scored> {
        let mut all: Vec<Scored> = (0..self.ids.len())
            .filter(|&i| score[i] > 0.0 && !exclude.contains(&self.ids[i]))
            .map(|i| Scored { fqn: self.ids[i].clone(), score: score[i] })
            .collect();
        all.sort_by(|a, b| b.score.total_cmp(&a.score).then_with(|| a.fqn.cmp(&b.fqn)));
        all.truncate(k);
        all
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Type;

    fn snapshot(types: &[&str], edges: &[(&str, &str, u8)]) -> Snapshot {
        let mut s = Snapshot::default();
        for fqn in types {
            let t = Type { fqn: fqn.to_string(), kind: "class".into(), ..Type::default() };
            s.types.insert(fqn.to_string(), t);
        }
        for (a, b, bits) in edges {
            s.edges.entry(a.to_string()).or_default().insert(b.to_string(), *bits);
        }
        s
    }

    #[test]
    fn near_types_rank_first() {
        let s = snapshot(&["a.A", "a.B", "a.C", "a.D"], &[("a.A", "a.B", kind::FIELD), ("a.B", "a.C", kind::BODY)]);
        let ranked = Ranker::new(&s).ppr(&HashSet::from(["a.A".to_string()]), &HashSet::new(), 10);
        // a.D has no edges, so it has no score. The type two steps away ranks after the near ones.
        let names: Vec<&str> = ranked.iter().map(|r| r.fqn.as_str()).collect();
        assert_eq!(names.len(), 3);
        assert_eq!(names[2], "a.C");
        assert!(ranked[1].score > ranked[2].score);
    }

    #[test]
    fn excluded_types_and_k() {
        let s = snapshot(&["a.A", "a.B", "a.C"], &[("a.A", "a.B", kind::FIELD), ("a.A", "a.C", kind::FIELD)]);
        let seeds = HashSet::from(["a.A".to_string()]);
        let ranked = Ranker::new(&s).ppr(&seeds, &seeds, 1);
        assert_eq!(ranked.iter().map(|r| r.fqn.as_str()).collect::<Vec<_>>(), ["a.B"]);
    }
}
