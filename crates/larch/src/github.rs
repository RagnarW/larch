//! Stacks of pull requests on GitHub, through the `gh` command. One `gh pr list` call gives all open pull requests;
//! the stack is found from them without more calls.

use larch_core::Error;
use larch_core::timeline::Pr;
use std::collections::{BTreeSet, HashMap};
use std::process::Command;

/// The fields that discovery reads from `gh pr list --json`.
const FIELDS: &str = "number,title,headRefName,headRefOid,baseRefName,baseRefOid,state,isCrossRepository";

/// The repository name (`owner/name`) in a GitHub remote URL: `https://github.com/owner/name.git`,
/// `git@github.com:owner/name.git`, or any URL with `github.com` and two names after it.
pub fn slug(url: &str) -> Option<String> {
    let rest = &url[url.find("github.com")? + "github.com".len()..];
    let rest = rest.strip_prefix([':', '/'])?;
    let rest = rest.trim_end_matches('/');
    let rest = rest.strip_suffix(".git").unwrap_or(rest);
    let mut names = rest.split('/');
    let (owner, name) = (names.next()?, names.next()?);
    (!owner.is_empty() && !name.is_empty() && names.next().is_none()).then(|| format!("{owner}/{name}"))
}

/// All open pull requests of `slug`, with their descriptions when `bodies` is set.
pub fn list_open(slug: &str, bodies: bool) -> Result<Vec<Pr>, Error> {
    let fields = if bodies { format!("{FIELDS},body") } else { FIELDS.to_string() };
    let output = Command::new("gh")
        .args(["pr", "list", "-R", slug, "--state", "open", "--limit", "5000", "--json", &fields])
        .output()
        .map_err(|e| format!("cannot run gh: {e}"))?;
    if !output.status.success() {
        return Err(format!("gh pr list failed: {}", String::from_utf8_lossy(&output.stderr).trim()).into());
    }
    Ok(serde_json::from_slice(&output.stdout).map_err(|e| format!("gh pr list printed no list of PRs: {e}"))?)
}

/// The stack that holds pull request `start`, bottom first. It walks down while the base branch is the head branch
/// of another open pull request, and up while another open pull request has the head branch as its base. Pull
/// requests from forks are left out: their branch names belong to another repository. Of two candidates it takes the
/// first in the order of `open`, and adds a warning.
pub fn stack(open: &[Pr], start: u32, slug: &str, warnings: &mut Vec<String>) -> Result<Vec<Pr>, Error> {
    let first =
        open.iter().find(|p| p.number == start).ok_or_else(|| format!("PR #{start} is not an open PR in {slug}"))?;
    let mut by_head: HashMap<&str, Vec<&Pr>> = HashMap::new();
    let mut by_base: HashMap<&str, Vec<&Pr>> = HashMap::new();
    for pr in open.iter().filter(|p| !p.is_cross_repository) {
        by_head.entry(&pr.head_ref_name).or_default().push(pr);
        by_base.entry(&pr.base_ref_name).or_default().push(pr);
    }
    let mut seen = BTreeSet::from([first.number]);
    let mut below = Vec::new();
    let mut current = first;
    while let Some(candidates) = by_head.get(current.base_ref_name.as_str()) {
        if candidates.len() > 1 {
            warnings.push(format!(
                "More than one open PR has head branch {}; using #{}",
                current.base_ref_name, candidates[0].number
            ));
        }
        current = candidates[0];
        if !seen.insert(current.number) {
            return Err(format!("PR stack has a cycle at #{}", current.number).into());
        }
        below.push(current.clone());
    }
    below.reverse();
    let mut stack = below;
    stack.push(first.clone());
    current = first;
    while let Some(candidates) = by_base.get(current.head_ref_name.as_str()) {
        if candidates.len() > 1 {
            warnings.push(format!(
                "PR #{} has {} PRs stacked on it (siblings); following #{}",
                current.number,
                candidates.len(),
                candidates[0].number
            ));
        }
        current = candidates[0];
        if !seen.insert(current.number) {
            return Err(format!("PR stack has a cycle at #{}", current.number).into());
        }
        stack.push(current.clone());
    }
    Ok(stack)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pr(number: u32, head: &str, base: &str) -> Pr {
        Pr {
            number,
            title: format!("PR {number}"),
            head_ref_name: head.into(),
            head_ref_oid: format!("{number:040}"),
            base_ref_name: base.into(),
            base_ref_oid: String::new(),
            state: "OPEN".into(),
            is_cross_repository: false,
            body: None,
        }
    }

    fn numbers(open: &[Pr], start: u32) -> (Vec<u32>, Vec<String>) {
        let mut warnings = Vec::new();
        let stack = stack(open, start, "o/r", &mut warnings).expect("a stack");
        (stack.iter().map(|p| p.number).collect(), warnings)
    }

    #[test]
    fn slugs_come_from_github_urls() {
        assert_eq!(slug("https://github.com/o/r.git").as_deref(), Some("o/r"));
        assert_eq!(slug("git@github.com:o/r.git").as_deref(), Some("o/r"));
        assert_eq!(slug("https://github.com/o/r/").as_deref(), Some("o/r"));
        assert_eq!(slug("/tmp/x/github.com/o/r.git").as_deref(), Some("o/r"));
        assert_eq!(slug("https://example.com/o/r.git"), None);
        assert_eq!(slug("https://github.com/o"), None);
        assert_eq!(slug("https://github.com/o/r/extra"), None);
    }

    #[test]
    fn the_stack_goes_down_and_up_from_any_pull_request() {
        let open = [pr(3, "c", "b"), pr(9, "x", "main"), pr(1, "a", "main"), pr(2, "b", "a")];
        for start in [1, 2, 3] {
            assert_eq!(numbers(&open, start), (vec![1, 2, 3], vec![]));
        }
        assert_eq!(numbers(&open, 9).0, vec![9]);
    }

    #[test]
    fn of_two_siblings_the_first_listed_is_followed() {
        let open = [pr(1, "a", "main"), pr(5, "c", "a"), pr(4, "s", "a")];
        let (stack, warnings) = numbers(&open, 1);
        assert_eq!(stack, vec![1, 5]);
        assert_eq!(warnings, vec!["PR #1 has 2 PRs stacked on it (siblings); following #5"]);
    }

    #[test]
    fn forks_are_left_out() {
        let mut fork = pr(7, "a", "main");
        fork.is_cross_repository = true;
        let open = [pr(2, "b", "a"), fork, pr(1, "a", "main")];
        assert_eq!(numbers(&open, 2), (vec![1, 2], vec![]));
    }

    #[test]
    fn two_heads_with_one_name_give_a_warning() {
        let open = [pr(2, "b", "a"), pr(1, "a", "main"), pr(6, "a", "dev")];
        let (stack, warnings) = numbers(&open, 2);
        assert_eq!(stack, vec![1, 2]);
        assert_eq!(warnings, vec!["More than one open PR has head branch a; using #1"]);
    }

    #[test]
    fn a_pull_request_that_is_not_open_and_a_cycle_are_errors() {
        let mut warnings = Vec::new();
        let err = stack(&[pr(1, "a", "main")], 8, "o/r", &mut warnings).expect_err("not open");
        assert_eq!(err.to_string(), "PR #8 is not an open PR in o/r");
        let cycle = [pr(1, "a", "b"), pr(2, "b", "a")];
        let err = stack(&cycle, 1, "o/r", &mut warnings).expect_err("a cycle");
        assert_eq!(err.to_string(), "PR stack has a cycle at #1");
    }
}
