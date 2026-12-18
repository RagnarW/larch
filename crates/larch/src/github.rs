//! Stacks of pull requests on GitHub, through the `gh` command. One `gh pr list` call gives all open pull requests;
//! the stack is found from them without more calls.

use larch_core::Error;
use larch_core::timeline::Pr;
use std::collections::{BTreeSet, HashMap};
use std::process::Command;

/// The fields that discovery reads from `gh pr list --json`.
const FIELDS: &str = "number,title,headRefName,headRefOid,baseRefName,baseRefOid,state,isCrossRepository";

/// The repository name (`owner/name`) in the URL of a GitHub remote: `https://github.com/owner/name.git`,
/// `ssh://git@ssh.github.com:443/owner/name.git`, `git@github.com:owner/name.git`, or a local path that ends in
/// `github.com/owner/name.git` (tests use such a path as a stand-in for GitHub). The host must be `github.com`,
/// `www.github.com` or `ssh.github.com`, in any case.
pub fn slug(url: &str) -> Option<String> {
    let url = url.trim_end_matches('/');
    let url = url.strip_suffix(".git").unwrap_or(url);
    let path = match url.split_once("://") {
        Some(("file", path)) => local(path)?,
        Some((_, rest)) => {
            let (authority, path) = rest.split_once('/')?;
            let host = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
            let host = host.split_once(':').map_or(host, |(host, _port)| host);
            github(host).then_some(path)?
        }
        None => match url.split_once(':') {
            Some((authority, path)) if !authority.contains('/') => {
                let path = path.strip_prefix('/').unwrap_or(path);
                github(authority.rsplit_once('@').map_or(authority, |(_, host)| host)).then_some(path)?
            }
            _ => local(url)?,
        },
    };
    let (owner, name) = path.split_once('/')?;
    (!owner.is_empty() && !name.is_empty() && !name.contains('/')).then(|| format!("{owner}/{name}"))
}

fn github(host: &str) -> bool {
    ["github.com", "www.github.com", "ssh.github.com"].iter().any(|name| host.eq_ignore_ascii_case(name))
}

/// The part after `github.com/` of a local path with a folder named `github.com`.
fn local(path: &str) -> Option<&str> {
    let at = path.rfind("/github.com/").map(|i| i + 1).or_else(|| path.starts_with("github.com/").then_some(0))?;
    Some(&path[at + "github.com/".len()..])
}

/// Runs gh and gives its output, or an error with its message.
fn gh(args: &[&str]) -> Result<Vec<u8>, Error> {
    let output = Command::new("gh").args(args).output().map_err(|e| format!("cannot run gh: {e}"))?;
    if !output.status.success() {
        let what = args.iter().take_while(|a| !a.starts_with('-')).copied().collect::<Vec<_>>().join(" ");
        return Err(format!("gh {what} failed: {}", String::from_utf8_lossy(&output.stderr).trim()).into());
    }
    Ok(output.stdout)
}

/// All open pull requests of `slug`, with their descriptions when `bodies` is set.
pub fn list_open(slug: &str, bodies: bool) -> Result<Vec<Pr>, Error> {
    let fields = if bodies { format!("{FIELDS},body") } else { FIELDS.to_string() };
    let out = gh(&["pr", "list", "-R", slug, "--state", "open", "--limit", "5000", "--json", &fields])?;
    let prs: Vec<Pr> = serde_json::from_slice(&out).map_err(|e| format!("gh pr list printed no list of PRs: {e}"))?;
    for pr in &prs {
        check_oid(pr.number, &pr.head_ref_oid)?;
        check_oid(pr.number, &pr.base_ref_oid)?;
    }
    Ok(prs)
}

/// The commits of a pull request go to git as arguments: each must be a full SHA (SHA-1 or SHA-256), not a name.
fn check_oid(number: u32, oid: &str) -> Result<(), Error> {
    if matches!(oid.len(), 40 | 64) && oid.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Ok(());
    }
    Err(format!("gh gave PR #{number} a commit that is not a SHA: {oid:?}").into())
}

/// The open pull request (not from a fork) whose head branch is `branch`, if there is one.
pub fn open_pr_for_branch(slug: &str, branch: &str) -> Result<Option<u32>, Error> {
    Ok(list_open(slug, false)?
        .into_iter()
        .find(|p| !p.is_cross_repository && p.head_ref_name == branch)
        .map(|p| p.number))
}

/// True when a file named `gh` is in a folder on the PATH.
pub fn installed() -> bool {
    let name = if cfg!(windows) { "gh.exe" } else { "gh" };
    std::env::var_os("PATH").is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(name).is_file()))
}

/// The branches that the stack search never walks through: the default branch and the protected branches of `slug`.
/// The default branch comes from `origin/HEAD` (`local_default`) when the clone has it, else from gh. Neither call
/// goes to `origin` through git, so none asks for a password.
pub fn stop_branches(slug: &str, local_default: Option<String>) -> Result<BTreeSet<String>, Error> {
    let default = match local_default {
        Some(name) => name,
        None => String::from_utf8_lossy(&gh(&["api", "--jq", ".default_branch", &format!("repos/{slug}")])?)
            .trim()
            .to_string(),
    };
    let protected =
        gh(&["api", "--paginate", "--jq", ".[].name", &format!("repos/{slug}/branches?protected=true&per_page=100")])?;
    let mut stops: BTreeSet<String> = String::from_utf8_lossy(&protected)
        .lines()
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(String::from)
        .collect();
    if !default.is_empty() {
        stops.insert(default);
    }
    Ok(stops)
}

/// The stack that holds pull request `start`, bottom first. It walks down while the base branch is the head branch
/// of another open pull request, and up while another open pull request has the head branch as its base. Pull
/// requests from forks are left out: their branch names belong to another repository. A pull request from a fork is
/// a stack of one: no pull request of this repository can have its head as the base. Of two candidates it takes the
/// first in the order of `open`, and adds a warning. The walk never goes through a branch in `stops` (see
/// [`stop_branches`]): a pull request from `main` into a release branch, or a merge of a release branch into `main`,
/// is not part of the stacks on those branches.
pub fn stack(
    open: &[Pr],
    start: u32,
    slug: &str,
    stops: &BTreeSet<String>,
    warnings: &mut Vec<String>,
) -> Result<Vec<Pr>, Error> {
    let first =
        open.iter().find(|p| p.number == start).ok_or_else(|| format!("PR #{start} is not an open PR in {slug}"))?;
    if first.is_cross_repository {
        return Ok(vec![first.clone()]);
    }
    let is_stop = |branch: &str| stops.contains(branch);
    let mut by_head: HashMap<&str, Vec<&Pr>> = HashMap::new();
    let mut by_base: HashMap<&str, Vec<&Pr>> = HashMap::new();
    for pr in open.iter().filter(|p| !p.is_cross_repository) {
        by_head.entry(&pr.head_ref_name).or_default().push(pr);
        by_base.entry(&pr.base_ref_name).or_default().push(pr);
    }
    let mut seen = BTreeSet::from([first.number]);
    let mut below = Vec::new();
    let mut current = first;
    while !is_stop(&current.base_ref_name)
        && let Some(candidates) = by_head.get(current.base_ref_name.as_str())
    {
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
    while !is_stop(&current.head_ref_name)
        && let Some(candidates) = by_base.get(current.head_ref_name.as_str())
    {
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

    fn stops(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    fn numbers(open: &[Pr], start: u32) -> (Vec<u32>, Vec<String>) {
        let mut warnings = Vec::new();
        let stack = stack(open, start, "o/r", &stops(&["main", "release"]), &mut warnings).expect("a stack");
        (stack.iter().map(|p| p.number).collect(), warnings)
    }

    #[test]
    fn commits_must_be_full_shas() {
        assert!(check_oid(1, &"a".repeat(40)).is_ok());
        assert!(check_oid(1, &"0F".repeat(32)).is_ok());
        for bad in ["", "main", "--all", &"a".repeat(39), &"g".repeat(40), &format!("{}\n", "a".repeat(39))] {
            assert!(check_oid(1, bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn slugs_come_from_github_urls() {
        for url in [
            "https://github.com/o/r.git",
            "https://github.com/o/r",
            "https://github.com/o/r/",
            "https://github.com/o/r.git/",
            "https://user@github.com/o/r.git",
            "https://GitHub.com/o/r",
            "https://www.github.com/o/r",
            "ssh://git@github.com/o/r.git",
            "ssh://git@github.com:22/o/r.git",
            "git@github.com:o/r.git",
            "git@github.com:/o/r.git",
            "ssh://git@ssh.github.com:443/o/r.git",
            "github.com:o/r",
            "/tmp/x/github.com/o/r.git",
            "file:///tmp/x/github.com/o/r.git",
        ] {
            assert_eq!(slug(url).as_deref(), Some("o/r"), "{url}");
        }
        for url in [
            "https://example.com/o/r.git",
            "https://notgithub.com/o/r.git",
            "https://github.com.example.com/o/r.git",
            "git@notgithub.com:o/r.git",
            "https://example.com/github.com/o/r.git",
            "/tmp/x/notgithub.com/o/r.git",
            "https://github.com/o",
            "https://github.com//r",
            "https://github.com/o/r/extra",
            "/tmp/x/o/r.git",
        ] {
            assert_eq!(slug(url), None, "{url}");
        }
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
        let err = stack(&[pr(1, "a", "main")], 8, "o/r", &stops(&[]), &mut warnings).expect_err("not open");
        assert_eq!(err.to_string(), "PR #8 is not an open PR in o/r");
        let cycle = [pr(1, "a", "b"), pr(2, "b", "a")];
        let err = stack(&cycle, 1, "o/r", &stops(&[]), &mut warnings).expect_err("a cycle down");
        assert_eq!(err.to_string(), "PR stack has a cycle at #1");
        let cycle = [pr(1, "a", "main"), pr(2, "b", "a"), pr(3, "a", "b")];
        let err = stack(&cycle, 1, "o/r", &stops(&[]), &mut warnings).expect_err("a cycle up");
        assert_eq!(err.to_string(), "PR stack has a cycle at #2");
    }

    #[test]
    fn a_pull_request_from_a_fork_is_a_stack_of_one() {
        // The head branch of the fork has the name `a`, as a branch of this repository has: #2 is not on top of it.
        let mut fork = pr(7, "a", "main");
        fork.is_cross_repository = true;
        let mut warnings = Vec::new();
        let found =
            stack(&[pr(1, "a", "main"), pr(2, "b", "a"), fork], 7, "o/r", &stops(&[]), &mut warnings).expect("a stack");
        assert_eq!(found.iter().map(|p| p.number).collect::<Vec<_>>(), [7]);
        assert!(warnings.is_empty());
    }

    #[test]
    fn the_stack_does_not_go_through_a_stop_branch() {
        // main and release are stop branches. #8 merges main into release, #9 merges release back into main, and #4 is
        // a fix on release.
        let open = [
            pr(8, "main", "release"),
            pr(9, "release", "main"),
            pr(1, "a", "main"),
            pr(2, "b", "a"),
            pr(4, "fix", "release"),
            pr(3, "c", "main"),
        ];
        assert_eq!(numbers(&open, 2), (vec![1, 2], vec![]));
        assert_eq!(numbers(&open, 8), (vec![8], vec![]));
        assert_eq!(numbers(&open, 4), (vec![4], vec![]));
        let mut warnings = Vec::new();
        let without = stack(&open, 4, "o/r", &stops(&["main"]), &mut warnings).expect("a stack");
        assert_eq!(without.iter().map(|p| p.number).collect::<Vec<_>>(), vec![9, 4], "release is not a stop branch");
    }
}
