//! The source of a timeline, from a path or a link (step 6b of the plan): a local working tree, a pull request on
//! GitHub, or a branch on GitHub.
//!
//! The input can come from an agent, and the text of a pull request can tell the agent what to open. So [`parse`]
//! takes only a few forms, and the types after it cannot hold a bad value: a [`Slug`] or a [`RefName`] is safe as an
//! argument of git (after `--`) and as a part of a folder name. `parse` uses no network and no file system. No other
//! code reads the input: all code after `parse` takes a [`Source`].

use larch_core::Error;
use std::fmt;
use std::path::PathBuf;

/// At most this many bytes of input.
pub const MAX_INPUT: usize = 2048;

/// At most this many bytes in the owner of a repository, and in its name.
const MAX_OWNER: usize = 39;
const MAX_REPO: usize = 100;

/// At most this many bytes in a branch name.
const MAX_REF: usize = 255;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// A path as the user gave it: it is made canonical later, with the file system.
    Local {
        path: PathBuf,
    },
    Pr {
        slug: Slug,
        number: u32,
    },
    Branch {
        slug: Slug,
        branch: RefName,
    },
    /// A `/tree/` link. Its branch can hold `/`, and a path in the branch can follow it, so only `git ls-remote` can
    /// tell where the branch ends: the step after `parse` makes it a [`Source::Branch`].
    Tree {
        slug: Slug,
        rest: String,
    },
}

/// The owner and the name of a repository on GitHub, by the rules of GitHub. The owner is 1 to 39 of `[A-Za-z0-9_-]`
/// (no `.`). The name is 1 to 100 of `[A-Za-z0-9._-]`, not `.` or `..`, and does not end with `.git`. Neither starts
/// with `-`. So each is safe as one part of a folder name and of a URL. Two slugs that differ only in case are the
/// same, as on GitHub: a folder name must use the lower case.
#[derive(Clone, Debug)]
pub struct Slug {
    owner: String,
    repo: String,
}

/// A branch name that git takes: the rules of `git check-ref-format --branch`, and it does not start with `-`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefName(String);

impl Slug {
    pub fn new(owner: &str, repo: &str) -> Result<Slug, Error> {
        let owner_good = !owner.is_empty()
            && owner.len() <= MAX_OWNER
            && !owner.starts_with('-')
            && owner.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b));
        if !owner_good {
            return Err(format!("not a GitHub owner: {}", shown(owner)).into());
        }
        let repo_good = !repo.is_empty()
            && repo.len() <= MAX_REPO
            && repo != "."
            && repo != ".."
            && !repo.starts_with('-')
            && !repo.to_ascii_lowercase().ends_with(".git")
            && repo.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
        if !repo_good {
            return Err(format!("not a GitHub repository name: {}", shown(repo)).into());
        }
        Ok(Slug { owner: owner.to_string(), repo: repo.to_string() })
    }

    pub fn owner(&self) -> &str {
        &self.owner
    }

    pub fn repo(&self) -> &str {
        &self.repo
    }
}

impl PartialEq for Slug {
    fn eq(&self, other: &Slug) -> bool {
        self.owner.eq_ignore_ascii_case(&other.owner) && self.repo.eq_ignore_ascii_case(&other.repo)
    }
}

impl Eq for Slug {}

impl fmt::Display for Slug {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}/{}", self.owner, self.repo)
    }
}

impl RefName {
    pub fn new(name: &str) -> Result<RefName, Error> {
        match ref_problem(name) {
            None => Ok(RefName(name.to_string())),
            Some(problem) => Err(format!("not a branch name ({problem}): {}", shown(name)).into()),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for RefName {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Why `name` is no branch name, as `git check-ref-format --branch` sees it; `None` when it is one.
fn ref_problem(name: &str) -> Option<&'static str> {
    if name.is_empty() {
        return Some("empty");
    }
    if name.len() > MAX_REF {
        return Some("too long");
    }
    if name.starts_with('-') {
        return Some("starts with -");
    }
    if name == "@" || name == "HEAD" {
        return Some("a name that git keeps");
    }
    if name.bytes().any(|b| b < 0x20 || b == 0x7f || b" ~^:?*[\\".contains(&b)) {
        return Some("a character that git does not take");
    }
    // Git takes these, Larch does not: white space that a trim drops (so the name would not print back), and
    // characters that hide or turn text around (so a name on the page or in the terminal can look like another).
    if name.chars().any(|c| c.is_whitespace() || c.is_control() || hiding(c)) {
        return Some("white space, a control character, or a character that hides text");
    }
    if name.contains("..") || name.contains("@{") || name.contains("//") {
        return Some("`..`, `@{` or `//`");
    }
    if name.starts_with('/') || name.ends_with('/') || name.ends_with('.') {
        return Some("starts or ends with / or ends with .");
    }
    if name.split('/').any(|part| part.starts_with('.') || part.ends_with(".lock")) {
        return Some("a part starts with . or ends with .lock");
    }
    None
}

/// True for a character that changes the direction of text or is not shown: a name with one can look like another.
fn hiding(c: char) -> bool {
    matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}' | '\u{ad}')
}

/// The input in a message: quoted, and cut when it is long. Control characters are shown escaped.
fn shown(s: &str) -> String {
    let cut: String = s.chars().take(80).collect();
    format!("{:?}{}", cut, if cut.len() < s.len() { "…" } else { "" })
}

/// The source that `input` names, or why it names none.
///
/// - A path starts with `/`, `~/`, `./` or `../`, or is `.`, `..` or `~`. So a folder that looks like a link needs
///   `./`.
/// - `https://github.com/{owner}/{repo}/pull/{N}`, with `/files`, `/commits` or `/` after it, and also without
///   `https://`. The host is `github.com` or `www.github.com`, in any case: no user, no port, no other host.
/// - `https://github.com/{owner}/{repo}/tree/{rest}`.
/// - `{owner}/{repo}@{branch}`, taken as it is (not decoded).
///
/// The path of a link is percent-decoded once; a `%` after that is refused, so a second level of encoding cannot hide
/// a `/` or a `..`. A query and a fragment are dropped.
pub fn parse(input: &str) -> Result<Source, Error> {
    if input.len() > MAX_INPUT {
        return Err(format!("the input is longer than {MAX_INPUT} bytes").into());
    }
    if input.contains('\0') {
        return Err("the input holds a NUL".into());
    }
    let input = input.trim();
    if is_path(input) {
        return Ok(Source::Local { path: PathBuf::from(input) });
    }
    if input.starts_with('~') {
        return Err(format!("a path must start with ~/ (not another user's ~): {}", shown(input)).into());
    }
    if let Some((scheme, rest)) = input.split_once("://") {
        if !scheme.eq_ignore_ascii_case("https") {
            return Err(format!("only https links to GitHub are taken, not {}", shown(scheme)).into());
        }
        return link(rest);
    }
    let lower = input.to_ascii_lowercase();
    if lower.starts_with("github.com/") || lower.starts_with("www.github.com/") {
        return link(input);
    }
    if let Some((slug, branch)) = input.split_once('@')
        && let Some((owner, repo)) = slug.split_once('/')
    {
        return Ok(Source::Branch { slug: Slug::new(owner, repo)?, branch: RefName::new(branch)? });
    }
    Err(format!(
        "not a path or a GitHub link: {} (a path starts with /, ~/, ./ or ../; a link is \
         https://github.com/OWNER/REPO/pull/N, .../tree/BRANCH, or OWNER/REPO@BRANCH)",
        shown(input)
    )
    .into())
}

fn is_path(input: &str) -> bool {
    ["/", "~/", "./", "../"].iter().any(|start| input.starts_with(start)) || [".", "..", "~"].contains(&input)
}

/// A link after `https://`: the host, then the path.
fn link(rest: &str) -> Result<Source, Error> {
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let host = &rest[..end];
    if !(host.eq_ignore_ascii_case("github.com") || host.eq_ignore_ascii_case("www.github.com")) {
        return Err(format!("not a link to github.com: the host is {}", shown(host)).into());
    }
    let path = &rest[end..];
    let path = &path[..path.find(['?', '#']).unwrap_or(path.len())];
    let path = path.strip_prefix('/').unwrap_or(path);
    let path = path.strip_suffix('/').unwrap_or(path);
    // Split first, then decode each part: an escaped `/` cannot change which part is which.
    let parts = path.split('/').map(decode).collect::<Result<Vec<String>, Error>>()?;
    let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
    let slug = match parts[..] {
        [owner, repo, ..] => Slug::new(owner, repo)?,
        _ => return Err(format!("a link to GitHub needs OWNER/REPO: {}", shown(path)).into()),
    };
    match parts[2..] {
        // Only the number counts: the pages of a pull request (`/files`, `/commits/SHA`, ...) name the same one.
        ["pull", number] | ["pull", number, "files" | "commits" | "checks" | "changes", ..] => {
            let number = number
                .parse::<u32>()
                .ok()
                .filter(|&n| n > 0 && number.bytes().all(|b| b.is_ascii_digit()))
                .ok_or_else(|| format!("not a pull request number: {}", shown(number)))?;
            Ok(Source::Pr { slug, number })
        }
        // The branch and the path after it follow the rules of a branch name, so the type holds no bad value.
        ["tree", ref branch @ ..] if !branch.is_empty() => {
            let rest = branch.join("/");
            match ref_problem(&rest) {
                None => Ok(Source::Tree { slug, rest }),
                Some(problem) => {
                    Err(format!("not a branch (and a path) in a /tree/ link ({problem}): {}", shown(&rest)).into())
                }
            }
        }
        _ => Err(format!(
            "a link to GitHub must name a pull request (/pull/N) or a branch (/tree/BRANCH): {}",
            shown(path)
        )
        .into()),
    }
}

/// One part of the path of a link, percent-decoded once. An escaped `/` stays in its part: the owner, the name, `pull`
/// and the number refuse it, and a `/tree/` link joins its parts with `/` anyway. A `%` after the decode, a bad escape,
/// and bytes that are not UTF-8 are errors.
fn decode(path: &str) -> Result<String, Error> {
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = bytes.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok());
            let byte = hex.and_then(|h| u8::from_str_radix(h, 16).ok()).ok_or("a bad % escape in the link")?;
            out.push(byte);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    let decoded = String::from_utf8(out).map_err(|_| "the link is not UTF-8 after its % escapes")?;
    if decoded.contains('%') {
        return Err("the link holds % after one decode (an escape of an escape)".into());
    }
    Ok(decoded)
}

/// The form that [`parse`] takes back: `parse(&source.to_string())` gives the same source.
impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Source::Local { path } => write!(f, "{}", path.display()),
            Source::Pr { slug, number } => write!(f, "https://github.com/{slug}/pull/{number}"),
            Source::Branch { slug, branch } => write!(f, "{slug}@{branch}"),
            Source::Tree { slug, rest } => {
                // A `#` came from an escape: as such it would start a fragment. (A `?` is no part of a branch name.)
                let rest = rest.replace('#', "%23");
                write!(f, "https://github.com/{slug}/tree/{rest}")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slug(owner: &str, repo: &str) -> Slug {
        Slug::new(owner, repo).expect("a slug")
    }

    fn pr(owner: &str, repo: &str, number: u32) -> Source {
        Source::Pr { slug: slug(owner, repo), number }
    }

    fn branch(owner: &str, repo: &str, name: &str) -> Source {
        Source::Branch { slug: slug(owner, repo), branch: RefName::new(name).expect("a branch") }
    }

    fn tree(owner: &str, repo: &str, rest: &str) -> Source {
        Source::Tree { slug: slug(owner, repo), rest: rest.to_string() }
    }

    fn local(path: &str) -> Source {
        Source::Local { path: PathBuf::from(path) }
    }

    #[test]
    fn the_good_forms_give_their_source() {
        let cases = [
            ("https://github.com/o/r/pull/12", pr("o", "r", 12)),
            ("https://github.com/o/r/pull/12/", pr("o", "r", 12)),
            ("https://github.com/o/r/pull/12/files", pr("o", "r", 12)),
            ("https://github.com/o/r/pull/12/commits?w=1#top", pr("o", "r", 12)),
            ("https://github.com/o/r/pull/12/checks", pr("o", "r", 12)),
            ("https://github.com/o/r/pull/12/changes", pr("o", "r", 12)),
            ("https://github.com/o/r/pull/12/commits/0123abc", pr("o", "r", 12)),
            ("https://github.com/o/r/pull/12/files/a..b#diff-1", pr("o", "r", 12)),
            ("HTTPS://GitHub.COM/o/r/pull/12", pr("o", "r", 12)),
            ("https://www.github.com/o/r/pull/12", pr("o", "r", 12)),
            ("github.com/o/r/pull/12", pr("o", "r", 12)),
            ("  github.com/o/r/pull/12\n", pr("o", "r", 12)),
            ("https://github.com/neo4j/neo4j/pull/4294967295", pr("neo4j", "neo4j", u32::MAX)),
            ("https://github.com/o/.github/pull/1", pr("o", ".github", 1)),
            ("https://github.com/my-org/my_repo.rs/pull/1", pr("my-org", "my_repo.rs", 1)),
            ("https://github.com/emu_user/r/pull/1", pr("emu_user", "r", 1)),
            ("https://github.com/o/r/tree/main", tree("o", "r", "main")),
            ("https://github.com/o/r/tree/feat/a/src/x", tree("o", "r", "feat/a/src/x")),
            ("https://github.com/o/r/tree/feat%2Fa", tree("o", "r", "feat/a")),
            ("https://github.com/o/r/tree/caf%C3%A9", tree("o", "r", "café")),
            ("o/r@main", branch("o", "r", "main")),
            ("o/.github@feat/a-b_c", branch("o", ".github", "feat/a-b_c")),
            ("o/r@a@b", branch("o", "r", "a@b")),
            ("o/r@release/5.x", branch("o", "r", "release/5.x")),
            ("/Users/me/code/repo", local("/Users/me/code/repo")),
            ("~/code/repo", local("~/code/repo")),
            ("~", local("~")),
            ("./github.com/o/r", local("./github.com/o/r")),
            ("../neo4j-dev", local("../neo4j-dev")),
            (".", local(".")),
            ("..", local("..")),
        ];
        for (input, want) in cases {
            assert_eq!(parse(input).unwrap_or_else(|e| panic!("{input}: {e}")), want, "{input}");
        }
    }

    #[test]
    fn hostile_inputs_are_refused_with_a_reason() {
        let long = format!("https://github.com/o/r/tree/{}", "a".repeat(MAX_INPUT));
        let cases = [
            ("https://github.com.evil.com/o/r/pull/1", "not a link to github.com"),
            ("https://github.com@evil.com/o/r/pull/1", "not a link to github.com"),
            ("https://x@github.com/o/r/pull/1", "not a link to github.com"),
            ("https://github.com:8443/o/r/pull/1", "not a link to github.com"),
            ("https://github.com./o/r/pull/1", "not a link to github.com"),
            ("https://gіthub.com/o/r/pull/1", "not a link to github.com"), // a Cyrillic і
            ("https://evil.com/github.com/o/r/pull/1", "not a link to github.com"),
            ("http://github.com/o/r/pull/1", "only https"),
            ("file:///etc/passwd", "only https"),
            ("ssh://git@github.com/o/r", "only https"),
            ("ext::sh -c x", "not a path or a GitHub link"),
            ("git@github.com:o/r.git", "not a path or a GitHub link"),
            ("github.com@evil.com/o/r/pull/1", "not a path or a GitHub link"),
            ("https://github.com/o/r/pull/0", "not a pull request number"),
            ("https://github.com/o/r/pull/99999999999", "not a pull request number"),
            ("https://github.com/o/r/pull/+1", "not a pull request number"),
            ("https://github.com/o/r/pull/1%252f..", "% after one decode"),
            ("https://github.com/o/r/pull/1%2", "bad % escape"),
            ("https://github.com/o/r/pull/%FF", "not UTF-8"),
            ("https://github.com/o/r/issues/1", "must name a pull request"),
            ("https://github.com/o/r", "must name a pull request"),
            ("https://github.com/o", "needs OWNER/REPO"),
            ("https://github.com/../r/pull/1", "not a GitHub owner"),
            ("https://github.com/.git/r/pull/1", "not a GitHub owner"),
            ("https://github.com/o.x/r/pull/1", "not a GitHub owner"),
            ("https://github.com/o/r.git/pull/1", "not a GitHub repository name"),
            ("https://github.com/o/.GIT/pull/1", "not a GitHub repository name"),
            ("https://github.com/o%2Fx/r/pull/1", "not a GitHub owner"),
            ("github.com/o/r%2Fpull%2F1", "not a GitHub repository name"),
            ("https://github.com/o/r/pull%2F1", "must name a pull request"),
            ("https://github.com/o/r/tree/--upload-pack=x", "starts with -"),
            ("https://github.com/o/r/tree/-x", "starts with -"),
            ("https://github.com/o/r/tree/..", "`..`"),
            ("https://github.com/o/r/tree/a/../../x", "`..`"),
            ("https://github.com/o/r/tree/a%5Cb", "a character that git does not take"),
            ("https://github.com/o/r/tree/HEAD", "a name that git keeps"),
            ("https://github.com/o/r/tree/a%40%7Bb", "`@{`"),
            ("https://github.com/o/r/tree/a%C2%A0", "white space"),
            ("https://github.com/o/r/tree/a%E3%80%80", "white space"),
            ("https://github.com/o/r/tree/a%C2%85", "white space"),
            ("https://github.com/o/r/tree/a%E2%80%AEb", "hides text"),
            ("o/r@a\u{200b}b", "hides text"),
            ("o/r@a.lock", ".lock"),
            ("https://github.com/-o/r/pull/1", "not a GitHub owner"),
            ("https://github.com/o/r%20x/pull/1", "not a GitHub repository name"),
            ("https://github.com/o/r/tree/", "must name a pull request"),
            ("https://github.com/o/r/tree/a//b", "`//`"),
            ("o/r@--upload-pack=x", "starts with -"),
            ("o/r@a..b", "`..`"),
            ("~root/.ssh", "another user's"),
            ("a\0b", "NUL"),
            (&long, "longer than"),
        ];
        for (input, want) in cases {
            match parse(input) {
                Ok(source) => panic!("{input:?} gave {source:?}"),
                Err(e) => assert!(e.to_string().contains(want), "{input:?}: {e} (wanted {want:?})"),
            }
        }
    }

    #[test]
    fn a_branch_name_follows_the_rules_of_git() {
        for good in ["main", "feat/a", "a.b", "a-b_c", "v1.2.3", "a@b", "café", "a+b", "a#b", "a%b"] {
            assert!(RefName::new(good).is_ok(), "{good}");
        }
        for bad in [
            "",
            "-x",
            "@",
            "HEAD",
            "a b",
            "a\u{a0}",
            "a\u{3000}",
            "a\u{85}",
            "a\u{202e}b",
            "a\u{feff}",
            "a~1",
            "a^",
            "a:b",
            "a?",
            "a*",
            "a[b",
            "a\\b",
            "a\tb",
            "a..b",
            "a@{1}",
            "a//b",
            "/a",
            "a/",
            "a.",
            ".a",
            "a/.b",
            "a.lock",
            "a/b.lock/c",
            "a\u{7f}",
        ] {
            assert!(RefName::new(bad).is_err(), "{bad:?}");
        }
        assert!(RefName::new(&"a".repeat(MAX_REF)).is_ok());
        assert!(RefName::new(&"a".repeat(MAX_REF + 1)).is_err());
    }

    #[test]
    fn two_slugs_that_differ_in_case_are_one() {
        assert_eq!(slug("Neo4j", "Neo4j"), slug("neo4j", "neo4j"));
        assert_eq!(parse("github.com/NEO4J/neo4j/pull/1").expect("a link"), pr("neo4j", "Neo4J", 1));
        assert!(Slug::new(&"a".repeat(MAX_OWNER), "r").is_ok());
        assert!(Slug::new(&"a".repeat(MAX_OWNER + 1), "r").is_err());
        assert!(Slug::new("o", &"a".repeat(MAX_REPO)).is_ok());
        assert!(Slug::new("o", &"a".repeat(MAX_REPO + 1)).is_err());
    }

    #[test]
    fn a_source_printed_back_gives_the_same_source() {
        for input in [
            "https://github.com/o/r/pull/12/files",
            "github.com/o/r/pull/12",
            "https://github.com/o/r/tree/feat/a/src/x",
            "https://github.com/o/r/tree/a%23b",
            "o/r@feat/a#b",
            "./x y",
            "~/code",
        ] {
            let source = parse(input).expect(input);
            assert_eq!(parse(&source.to_string()).expect("the printed form"), source, "{input} → {source}");
        }
    }

    /// Random inputs from pieces of links and paths: `parse` never panics, and what it takes, printed back, gives the
    /// same source. A small generator, so the test needs no crate and gives the same inputs each time.
    #[test]
    fn random_inputs_never_panic_and_print_back() {
        const PIECES: [&str; 43] = [
            "https://",
            "http://",
            "github.com",
            "GITHUB.com",
            "www.github.com",
            "evil.com",
            "@",
            ":",
            "/",
            "//",
            "o",
            "r",
            ".github",
            "-",
            "..",
            ".",
            "pull",
            "tree",
            "files",
            "1",
            "0",
            "4294967296",
            "%",
            "%2F",
            "%25",
            "%23",
            "%3F",
            "%C3%A9",
            "%FF",
            "?q",
            "#f",
            "~",
            " ",
            "é",
            "%C2%A0",
            "\u{a0}",
            "\u{3000}",
            "%E2%80%AE",
            "@{",
            ".lock",
            "checks",
            "commits",
            ".git",
        ];
        let mut seed: u64 = 0x2545_f491_4f6c_dd1d;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let mut taken = 0;
        for _ in 0..50_000 {
            let count = 1 + next() % 12;
            let input: String = (0..count).map(|_| PIECES[(next() % PIECES.len() as u64) as usize]).collect();
            if let Ok(source) = parse(&input) {
                taken += 1;
                let printed = source.to_string();
                assert_eq!(parse(&printed).ok().as_ref(), Some(&source), "{input:?} → {printed:?}");
            }
        }
        assert!(taken > 100, "the generator makes too few good inputs: {taken}");
    }
}
