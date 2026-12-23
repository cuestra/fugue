//! Bundled Fugue source packages.
//!
//! The source tree under `lib/fugue` is packaged inside this crate so an
//! installed `fugue` binary can resolve the standard packages without a
//! repository checkout. The crate also exposes individual source files for
//! native policy adapters that compile package source in place.

use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EmbeddedFile {
    /// Path relative to `lib/fugue`.
    pub path: &'static str,
    pub contents: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmbeddedPackage {
    /// Directory path relative to `lib/fugue`, such as `venue` or `std/time`.
    pub root: &'static str,
    /// Direct files in this package directory, including `fugue.toml`.
    pub files: Vec<EmbeddedFile>,
}

include!(concat!(env!("OUT_DIR"), "/embedded.rs"));

/// All bundled source files, ordered by path.
pub fn files() -> &'static [EmbeddedFile] {
    FILES
}

/// Look up one bundled source file by its path relative to `lib/fugue`.
pub fn source(path: &str) -> Option<&'static str> {
    FILES
        .iter()
        .find(|file| file.path == path)
        .map(|file| file.contents)
}

/// Look up one bundled source file, panicking if the bundled data is incomplete.
pub fn require(path: &str) -> &'static str {
    source(path).unwrap_or_else(|| panic!("missing bundled Fugue package file `{path}`"))
}

/// Concatenate bundled source files with newline separators.
pub fn concat(paths: &[&str]) -> String {
    paths
        .iter()
        .map(|path| require(path))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Bundled package directories discovered by the host at runtime.
pub fn packages() -> &'static [EmbeddedPackage] {
    static PACKAGES: OnceLock<Vec<EmbeddedPackage>> = OnceLock::new();
    PACKAGES.get_or_init(|| {
        let mut packages = Vec::new();
        for manifest in FILES
            .iter()
            .filter(|file| file.path == "fugue.toml" || file.path.ends_with("/fugue.toml"))
        {
            let root = manifest
                .path
                .strip_suffix("fugue.toml")
                .expect("manifest suffix")
                .trim_end_matches('/');
            let prefix = if root.is_empty() {
                String::new()
            } else {
                format!("{root}/")
            };
            let mut files = FILES
                .iter()
                .filter_map(|file| {
                    let relative = file.path.strip_prefix(&prefix)?;
                    if relative.contains('/') {
                        None
                    } else {
                        Some(EmbeddedFile {
                            path: relative,
                            contents: file.contents,
                        })
                    }
                })
                .collect::<Vec<_>>();
            files.sort_by(|left, right| left.path.cmp(right.path));
            packages.push(EmbeddedPackage { root, files });
        }
        packages.sort_by(|left, right| left.root.cmp(right.root));
        packages
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_packages_include_manifests_and_sources() {
        let names = packages()
            .iter()
            .map(|package| package.root)
            .collect::<Vec<_>>();
        for expected in [
            "check",
            "cue",
            "lighting",
            "presence",
            "rehearsal",
            "script",
            "spatial",
            "std",
            "std/time",
            "timeline",
            "ui",
            "venue",
        ] {
            assert!(names.contains(&expected), "missing package `{expected}`");
        }
        let check = packages()
            .iter()
            .find(|package| package.root == "check")
            .unwrap();
        assert!(check.files.iter().any(|file| file.path == "fugue.toml"));
        assert!(check.files.iter().any(|file| file.path == "context.fugue"));
        assert!(source("venue/validation.fugue").is_some());
        assert!(concat(&["check/context.fugue", "venue/binding.fugue"]).contains('\n'));
    }
}
