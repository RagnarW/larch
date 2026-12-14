//! Flows: hand-written descriptions of how something works, step by step, with the classes that do each step (the
//! anchors). The format is in `docs/flows.md`. A flow file is read, never written.
//!
//! [`Flow::problems`] is the check of `larch flow check`. [`section`] gives the `flows` section of the timeline: for
//! each step, its anchors at the kept positions, the commits on the files of its primary anchors, and the selections
//! that touch it.

use crate::timeline::History;
use crate::{Error, Snapshot, Type};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::rc::Rc;

/// At most this many steps: split a larger concept into two flows.
pub const MAX_STEPS: usize = 15;
pub const MAX_LANES: usize = 5;
const LANE_KINDS: [&str; 3] = ["thread", "role", "layer"];
const STEP_KINDS: [&str; 2] = ["step", "decision"];
const WHEN: [&str; 2] = ["startup", "per-run"];
const ROLES: [&str; 2] = ["primary", "secondary"];
const HANDOFF_KINDS: [&str; 7] = ["direct", "timer", "commit", "network", "listener", "dispatch", "shared-state"];
/// The default history window: this many months before its end.
pub const WINDOW_MONTHS: u32 = 6;

/// A missing field and a field that is `null` both give the default value: an empty text or list, 0, false.
fn or_default<'de, D: Deserializer<'de>, T: Default + Deserialize<'de>>(d: D) -> Result<T, D::Error> {
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

/// One flow, as in its file. The timeline carries it as it is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Flow {
    #[serde(default, deserialize_with = "or_default")]
    pub id: String,
    #[serde(default, deserialize_with = "or_default")]
    pub title: String,
    /// The commit at which the flow was last checked against the code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked_at: Option<String>,
    #[serde(default, deserialize_with = "or_default")]
    pub paths: Vec<FlowPath>,
    #[serde(default, deserialize_with = "or_default")]
    pub lanes: Vec<Lane>,
    #[serde(default, deserialize_with = "or_default")]
    pub steps: Vec<Step>,
    #[serde(default, deserialize_with = "or_default")]
    pub handoffs: Vec<Handoff>,
}

/// A path through the flow. The default path is drawn; another path swaps in the variants of its steps.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FlowPath {
    #[serde(default, deserialize_with = "or_default")]
    pub id: String,
    #[serde(default, deserialize_with = "or_default")]
    pub label: String,
    #[serde(default, rename = "default", deserialize_with = "or_default")]
    pub is_default: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Lane {
    #[serde(default, deserialize_with = "or_default")]
    pub id: String,
    #[serde(default, deserialize_with = "or_default")]
    pub name: String,
    #[serde(default, deserialize_with = "or_default")]
    pub kind: String,
}

/// `when` is set on decisions only. `variants` is keyed by path id.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Step {
    #[serde(default, deserialize_with = "or_default")]
    pub id: String,
    #[serde(default, deserialize_with = "or_default")]
    pub number: i64,
    #[serde(default, deserialize_with = "or_default")]
    pub title: String,
    #[serde(default, deserialize_with = "or_default")]
    pub lane: String,
    #[serde(default, deserialize_with = "or_default")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<String>,
    #[serde(default, deserialize_with = "or_default")]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchors: Option<Vec<Anchor>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variants: Option<BTreeMap<String, Variant>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Anchor {
    #[serde(default, deserialize_with = "or_default")]
    pub fqn: String,
    #[serde(default, deserialize_with = "or_default")]
    pub role: String,
}

/// The step on another path. The title and the description replace those of the step when they are there.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Variant {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchors: Option<Vec<Anchor>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Handoff {
    #[serde(default, deserialize_with = "or_default")]
    pub from: String,
    #[serde(default, deserialize_with = "or_default")]
    pub to: String,
    #[serde(default, deserialize_with = "or_default")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub carries: Option<String>,
}

impl Step {
    /// All anchors of the step: its own, then those of its variants.
    pub fn all_anchors(&self) -> Vec<&Anchor> {
        let own = self.anchors.iter().flatten();
        let variants = self.variants.iter().flat_map(|v| v.values()).flat_map(|v| v.anchors.iter().flatten());
        own.chain(variants).collect()
    }

    fn name(&self) -> String {
        format!("step {} ({})", self.number, self.id)
    }
}

impl Flow {
    /// The problems of the flow, each naming its step or hand-off. `resolves`: true for an FQN that is a type at the
    /// commit that the anchors must resolve at.
    pub fn problems(&self, resolves: &dyn Fn(&str) -> bool) -> Vec<String> {
        let mut problems = Vec::new();
        if self.steps.len() > MAX_STEPS {
            let first = &self.steps[MAX_STEPS];
            problems.push(format!(
                "{} steps, more than {MAX_STEPS}: step {} ({}) and after",
                self.steps.len(),
                first.number,
                first.id
            ));
        }
        if self.lanes.len() > MAX_LANES {
            problems.push(format!(
                "{} lanes, more than {MAX_LANES}: lane {} and after",
                self.lanes.len(),
                self.lanes[MAX_LANES].id
            ));
        }
        for lane in &self.lanes {
            if !LANE_KINDS.contains(&lane.kind.as_str()) {
                problems.push(format!("lane {}: unknown kind '{}'", lane.id, lane.kind));
            }
        }
        let lanes: HashSet<&str> = self.lanes.iter().map(|l| l.id.as_str()).collect();
        let paths: HashSet<&str> = self.paths.iter().map(|p| p.id.as_str()).collect();
        let mut steps: HashSet<&str> = HashSet::new();
        for step in &self.steps {
            let name = step.name();
            if !steps.insert(&step.id) {
                problems.push(format!("{name}: duplicate id"));
            }
            if !lanes.contains(step.lane.as_str()) {
                problems.push(format!("{name}: unknown lane '{}'", step.lane));
            }
            if !STEP_KINDS.contains(&step.kind.as_str()) {
                problems.push(format!("{name}: unknown kind '{}'", step.kind));
            } else if match (step.kind.as_str(), &step.when) {
                ("decision", when) => !when.as_deref().is_some_and(|w| WHEN.contains(&w)),
                (_, when) => when.is_some(),
            } {
                problems.push(format!("{name}: 'when' must be startup or per-run on a decision, and absent on a step"));
            }
            for path in step.variants.iter().flat_map(|v| v.keys()) {
                if !paths.contains(path.as_str()) {
                    problems.push(format!("{name}: variant of unknown path '{path}'"));
                }
            }
            for anchor in step.all_anchors() {
                if !ROLES.contains(&anchor.role.as_str()) {
                    problems.push(format!("{name}: anchor {} has unknown role '{}'", anchor.fqn, anchor.role));
                }
                if !resolves(&anchor.fqn) {
                    problems.push(format!("{name}: anchor {} does not resolve", anchor.fqn));
                }
            }
        }
        for h in &self.handoffs {
            let name = format!("hand-off {} -> {}", h.from, h.to);
            for end in [&h.from, &h.to] {
                if !steps.contains(end.as_str()) {
                    problems.push(format!("{name}: unknown step '{end}'"));
                }
            }
            if !HANDOFF_KINDS.contains(&h.kind.as_str()) {
                problems.push(format!("{name}: unknown kind '{}'", h.kind));
            }
        }
        problems
    }

    /// The count of all anchors, also those of variants.
    pub fn anchor_count(&self) -> usize {
        self.steps.iter().map(|s| s.all_anchors().len()).sum()
    }
}

// ---------------------------------------------------------------- the flows section

/// The history window: the commits up to and with commit `until`, committed at or after `since` (an ISO time).
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Window {
    pub since: String,
    pub until: String,
}

/// The flow files, as the caller read them: the file name, and the flow or the reason that it cannot be read.
pub struct FlowFiles {
    pub files: Vec<(String, Result<Flow, String>)>,
    /// The history window. None: the [`WINDOW_MONTHS`] months before the base of the timeline.
    pub window: Option<Window>,
}

/// A commit of the history of a step. `new`: the commit added a file of a primary anchor of the step.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Commit {
    pub sha: String,
    pub date: String,
    pub subject: String,
    pub new: bool,
}

/// A commit from the log of some files: its short SHA (10 characters), its date (`YYYY-MM-DD`), its subject, and the
/// files that it changed with true for a file that it added.
#[derive(Clone, Debug, PartialEq)]
pub struct Logged {
    pub sha: String,
    pub date: String,
    pub subject: String,
    pub files: BTreeMap<String, bool>,
}

/// The anchors of a step at one kept position: FQN → type id. An anchor that does not resolve there has no key.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Resolved {
    pub pos: usize,
    pub anchors: BTreeMap<String, usize>,
}

/// The data of one step. `history`: the commits on the files of its primary anchors in the window, newest first.
/// `drift`: how many of them come after `checkedAt`; none when `checkedAt` is not a commit of the repository.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct StepInfo {
    pub id: String,
    pub anchors: Vec<Resolved>,
    pub history: Vec<Commit>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub drift: Option<usize>,
}

/// One flow in the `flows` section. `touched`: selection id → the ids of the steps whose anchors the selection
/// touches, in flow order. A selection that touches no step has no key.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Entry {
    pub flow: Flow,
    pub steps: Vec<StepInfo>,
    pub touched: BTreeMap<String, Vec<String>>,
}

/// The `flows` section: one entry for each flow that could be read, in the order of `files`; a warning for each
/// other. `kept`: the graphs of the kept positions. `touched`: selection id → the FQNs that it touches. `type_id`
/// gives the id of a type in the timeline.
pub fn section(
    history: &mut dyn History,
    files: &[(String, Result<Flow, String>)],
    window: &Window,
    kept: &BTreeMap<usize, Rc<Snapshot>>,
    touched: &BTreeMap<String, HashSet<String>>,
    type_id: &mut dyn FnMut(&Type) -> usize,
    warnings: &mut Vec<String>,
) -> Result<Vec<Entry>, Error> {
    let mut entries = Vec::new();
    for (name, flow) in files {
        match flow {
            Ok(flow) => entries.push(entry(history, flow, window, kept, touched, type_id)?),
            Err(e) => warnings.push(format!("The flow file {name} cannot be read: {e}")),
        }
    }
    Ok(entries)
}

fn entry(
    history: &mut dyn History,
    flow: &Flow,
    window: &Window,
    kept: &BTreeMap<usize, Rc<Snapshot>>,
    touched: &BTreeMap<String, HashSet<String>>,
    type_id: &mut dyn FnMut(&Type) -> usize,
) -> Result<Entry, Error> {
    // The file of each primary anchor, at the first kept position where it resolves.
    let step_files: Vec<BTreeSet<String>> = flow
        .steps
        .iter()
        .map(|step| {
            step.all_anchors()
                .into_iter()
                .filter(|a| a.role == "primary")
                .filter_map(|a| kept.values().find_map(|g| g.types.get(&a.fqn)).map(|t| t.path.clone()))
                .collect()
        })
        .collect();
    let all_files: BTreeSet<String> = step_files.iter().flatten().cloned().collect();
    let log = |history: &mut dyn History, range: &[String]| {
        if all_files.is_empty() { Ok(Vec::new()) } else { history.log(&all_files, range) }
    };
    let commits = log(history, &[format!("--since={}", window.since), window.until.clone()])?;
    let drifted = match &flow.checked_at {
        Some(checked) if history.has_commit(checked) => Some(log(history, &[format!("{checked}..{}", window.until)])?),
        _ => None,
    };
    let mut steps = Vec::new();
    for (step, mine) in flow.steps.iter().zip(&step_files) {
        let mut fqns: Vec<&str> = Vec::new();
        for a in step.all_anchors() {
            if !fqns.contains(&a.fqn.as_str()) {
                fqns.push(&a.fqn);
            }
        }
        let anchors = kept
            .iter()
            .map(|(&pos, g)| Resolved {
                pos,
                anchors: fqns.iter().filter_map(|f| g.types.get(*f).map(|t| (f.to_string(), type_id(t)))).collect(),
            })
            .collect();
        let touches = |l: &Logged| l.files.keys().any(|f| mine.contains(f));
        let history = commits
            .iter()
            .filter(|l| touches(l))
            .map(|l| Commit {
                sha: l.sha.clone(),
                date: l.date.clone(),
                subject: l.subject.clone(),
                new: mine.iter().any(|f| l.files.get(f) == Some(&true)),
            })
            .collect();
        let drift = drifted.as_ref().map(|d| d.iter().filter(|l| touches(l)).count());
        steps.push(StepInfo { id: step.id.clone(), anchors, history, drift });
    }
    let mut hits = BTreeMap::new();
    for (selection, fqns) in touched {
        let hit: Vec<String> = flow
            .steps
            .iter()
            .filter(|s| s.all_anchors().iter().any(|a| fqns.contains(&a.fqn)))
            .map(|s| s.id.clone())
            .collect();
        if !hit.is_empty() {
            hits.insert(selection.clone(), hit);
        }
    }
    Ok(Entry { flow: flow.clone(), steps, touched: hits })
}

/// The output of `git log --format=%x01%H%x09%cs%x09%s --name-status` as commits.
pub fn parse_log(out: &str) -> Vec<Logged> {
    let mut commits = Vec::new();
    for chunk in out.split('\u{1}') {
        let mut lines = chunk.lines();
        let Some(head) = lines.next() else { continue };
        let mut parts = head.splitn(3, '\t');
        let (Some(sha), Some(date), Some(subject)) = (parts.next(), parts.next(), parts.next()) else { continue };
        let mut files = BTreeMap::new();
        for line in lines {
            let parts: Vec<&str> = line.split('\t').collect();
            if parts.len() >= 2 {
                files.insert(parts[parts.len() - 1].to_string(), parts[0].starts_with('A'));
            }
        }
        commits.push(Logged {
            sha: sha.chars().take(10).collect(),
            date: date.to_string(),
            subject: subject.to_string(),
            files,
        });
    }
    commits
}

/// The ISO time `months` months before `iso` (`YYYY-MM-DDThh:mm:ss` and an offset). A day past the end of the month
/// becomes its last day: six months before 31 August is 28 or 29 February.
pub fn months_before(iso: &str, months: u32) -> Result<String, Error> {
    let bad = || format!("not an ISO time: {iso}");
    let number = |range: std::ops::Range<usize>| iso.get(range).and_then(|s| s.parse::<i64>().ok()).ok_or_else(bad);
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let total = year * 12 + (month - 1) - i64::from(months);
    let (year, month) = (total.div_euclid(12), total.rem_euclid(12) + 1);
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let last = match month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    Ok(format!("{year:04}-{month:02}-{:02}{}", day.min(last), &iso[10..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flow(json: &str) -> Flow {
        serde_json::from_str(json).expect("a flow")
    }

    const GOOD: &str = r#"{
        "id": "f", "title": "F", "checkedAt": "abc",
        "paths": [{"id": "main", "label": "Main", "default": true}, {"id": "other", "label": "Other"}],
        "lanes": [{"id": "app", "name": "App", "kind": "layer"}],
        "steps": [
            {"id": "a", "number": 1, "title": "A", "lane": "app", "kind": "step", "description": "d",
             "anchors": [{"fqn": "p.A", "role": "primary"}],
             "variants": {"other": {"anchors": [{"fqn": "p.B", "role": "secondary"}]}}},
            {"id": "b", "number": 2, "title": "B?", "lane": "app", "kind": "decision", "when": "startup",
             "description": "d", "anchors": [{"fqn": "p.B", "role": "primary"}]}
        ],
        "handoffs": [{"from": "a", "to": "b", "kind": "direct", "carries": "x"}]
    }"#;

    #[test]
    fn a_good_flow_has_no_problems_and_keeps_its_fields() {
        let f = flow(GOOD);
        assert_eq!(f.problems(&|fqn| fqn.starts_with("p.")), Vec::<String>::new());
        assert_eq!(f.anchor_count(), 3);
        let json = serde_json::to_value(&f).expect("JSON");
        assert_eq!(json["paths"][1]["default"], false);
        assert_eq!(json["steps"][1]["when"], "startup");
        assert!(json["steps"][0].get("when").is_none(), "no when on a step");
        assert!(json["steps"][1].get("variants").is_none());
    }

    #[test]
    fn null_reads_as_the_default_value() {
        let f = flow(
            r#"{"id": "f", "title": null, "paths": null, "lanes": [], "handoffs": null,
                "steps": [{"id": "a", "number": null, "description": null, "anchors": [{"fqn": "p.A", "role": null}]}]}"#,
        );
        assert_eq!((f.title.as_str(), f.paths.len(), f.steps[0].number), ("", 0, 0));
        assert_eq!(f.steps[0].all_anchors()[0].role, "");
    }

    #[test]
    fn each_problem_names_its_step_or_hand_off() {
        let mut f = flow(GOOD);
        f.lanes[0].kind = "floor".into();
        f.steps[0].lane = "db".into();
        f.steps[0].when = Some("startup".into());
        f.steps[1].id = "a".into();
        f.steps[1].when = None;
        f.steps[0].anchors.as_mut().expect("anchors")[0].role = "main".into();
        f.steps[0]
            .variants
            .as_mut()
            .expect("variants")
            .insert("gone".into(), Variant { title: None, description: None, anchors: None });
        f.handoffs[0].kind = "teleport".into();
        f.handoffs[0].to = "c".into();
        assert_eq!(
            f.problems(&|fqn| fqn == "p.B"),
            [
                "lane app: unknown kind 'floor'",
                "step 1 (a): unknown lane 'db'",
                "step 1 (a): 'when' must be startup or per-run on a decision, and absent on a step",
                "step 1 (a): variant of unknown path 'gone'",
                "step 1 (a): anchor p.A has unknown role 'main'",
                "step 1 (a): anchor p.A does not resolve",
                "step 2 (a): duplicate id",
                "step 2 (a): 'when' must be startup or per-run on a decision, and absent on a step",
                "hand-off a -> c: unknown step 'c'",
                "hand-off a -> c: unknown kind 'teleport'",
            ]
        );
    }

    #[test]
    fn the_size_limits_name_the_first_step_and_lane_after_them() {
        let mut f = flow(GOOD);
        let step = f.steps[0].clone();
        f.steps = (1..=17).map(|n| Step { id: format!("s{n}"), number: n, ..step.clone() }).collect();
        f.lanes = (0..7).map(|n| Lane { id: format!("l{n}"), name: "L".into(), kind: "layer".into() }).collect();
        let problems = f.problems(&|_| true);
        assert_eq!(problems[0], "17 steps, more than 15: step 16 (s16) and after");
        assert_eq!(problems[1], "7 lanes, more than 5: lane l5 and after");
    }

    #[test]
    fn the_log_is_parsed_with_added_files_and_renames() {
        let out = "\u{1}0123456789abcdef\t2026-01-02\tAdd a: b\n\nA\tsrc/A.java\nR100\told/B.java\tsrc/B.java\n\
                   \u{1}fedcba9876543210\t2026-01-01\tBase\n\nM\tsrc/A.java\n";
        let log = parse_log(out);
        assert_eq!(log.len(), 2);
        assert_eq!(
            (log[0].sha.as_str(), log[0].date.as_str(), log[0].subject.as_str()),
            ("0123456789", "2026-01-02", "Add a: b")
        );
        assert_eq!(log[0].files, BTreeMap::from([("src/A.java".into(), true), ("src/B.java".into(), false)]));
        assert_eq!(log[1].files, BTreeMap::from([("src/A.java".into(), false)]));
    }

    #[test]
    fn six_months_back_keeps_the_time_and_ends_in_the_month() {
        assert_eq!(months_before("2026-01-15T10:20:30+02:00", 6).expect("a time"), "2025-07-15T10:20:30+02:00");
        assert_eq!(months_before("2026-08-31T00:00:00Z", 6).expect("a time"), "2026-02-28T00:00:00Z");
        assert_eq!(months_before("2024-08-31T00:00:00Z", 6).expect("a time"), "2024-02-29T00:00:00Z");
        assert!(months_before("yesterday", 6).is_err());
    }
}
