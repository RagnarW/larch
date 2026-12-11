//! Embeds the built UI (`ui/dist`) in the binary, so that `larch serve` works from any folder. Without `ui/dist`, the
//! binary has no UI and `larch serve` says how to build it.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

fn main() {
    let root = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR")).join("../..");
    let dist = root.join("ui/dist");
    let mut files = Vec::new();
    if dist.is_dir() {
        collect(&dist, &dist, &mut files);
        println!("cargo::rerun-if-changed={}", dist.display());
    } else {
        // Run again when the UI is built: npm run build writes ui/dist and changes the ui folder.
        println!("cargo::rerun-if-changed={}", root.join("ui").display());
    }
    files.sort();
    let mut code = String::from("/// The files of the built UI: the path below `ui/dist`, and the bytes.\n");
    code.push_str("pub static FILES: &[(&str, &[u8])] = &[\n");
    for (name, path) in &files {
        writeln!(code, "    ({name:?}, include_bytes!({:?})),", path.display().to_string())
            .expect("a String takes text");
    }
    code.push_str("];\n");
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("cargo sets OUT_DIR")).join("ui.rs");
    // Write only a change, so that the crate does not build again for nothing.
    if std::fs::read_to_string(&out).ok().as_deref() != Some(code.as_str()) {
        std::fs::write(&out, code).expect("the build script writes OUT_DIR/ui.rs");
    }
}

/// The files below `dir`, as (path relative to `base` with `/`, absolute path).
fn collect(base: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) {
    for entry in std::fs::read_dir(dir).expect("ui/dist can be read") {
        let path = entry.expect("ui/dist can be read").path();
        if path.is_dir() {
            collect(base, &path, out);
        } else {
            let name = path.strip_prefix(base).expect("below ui/dist").components();
            let name = name.map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
            out.push((name, path.canonicalize().expect("the file exists")));
        }
    }
}
