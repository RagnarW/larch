//! Which files are Java sources, and their module and test flag.

/// The module name of a source folder at the root of the repository.
pub const ROOT_MODULE: &str = ".";

/// The module and the test flag of a Java source file, or `None` when the path is not
/// `[MODULE/]src/(main|test|integration)/java/....java`. When the path has more than one such source folder, the
/// last one counts.
pub fn source_path(path: &str) -> Option<(String, bool)> {
    if !path.ends_with(".java") {
        return None;
    }
    let starts = path.match_indices("src/").map(|(i, _)| i).filter(|&i| i == 0 || path.as_bytes()[i - 1] == b'/');
    for start in starts.collect::<Vec<_>>().into_iter().rev() {
        let rest = &path[start + "src/".len()..];
        let Some((folder, file)) = rest.split_once("/java/") else { continue };
        if !matches!(folder, "main" | "test" | "integration") || file.len() <= ".java".len() {
            continue;
        }
        let module = if start == 0 { ROOT_MODULE.to_string() } else { path[..start - 1].to_string() };
        return Some((module, folder != "main"));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::source_path;

    fn sp(path: &str) -> Option<(String, bool)> {
        source_path(path)
    }

    #[test]
    fn module_and_test_flag() {
        assert_eq!(sp("m/src/main/java/p/A.java"), Some(("m".into(), false)));
        assert_eq!(sp("a/b/src/test/java/p/A.java"), Some(("a/b".into(), true)));
        assert_eq!(sp("a/src/integration/java/A.java"), Some(("a".into(), true)));
        assert_eq!(sp("src/main/java/p/A.java"), Some((".".into(), false)));
    }

    #[test]
    fn other_files_are_not_sources() {
        assert_eq!(sp("m/src/jmh/java/p/A.java"), None);
        assert_eq!(sp("m/src/main/resources/A.java"), None);
        assert_eq!(sp("m/src/main/java/p/A.kt"), None);
        assert_eq!(sp("m/source/main/java/A.java"), None);
        assert_eq!(sp("m/src/main/java/.java"), None);
        assert_eq!(sp("msrc/main/java/A.java"), None);
    }

    #[test]
    fn the_last_source_folder_counts() {
        assert_eq!(sp("a/src/main/java/x/src/test/java/Y.java"), Some(("a/src/main/java/x".into(), true)));
    }
}
