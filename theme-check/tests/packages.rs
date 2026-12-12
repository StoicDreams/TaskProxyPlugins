//! Every theme package in the repository's `themes/` folder, checked as Task Proxy reads it.

use std::path::{Path, PathBuf};
use taskproxy_theme_check::{Package, check, clashing_names};

/// Each package folder's name and its `package.json`, by name.
fn package_files() -> Vec<(String, PathBuf)> {
    let themes = Path::new(env!("CARGO_MANIFEST_DIR")).join("../themes");
    let mut found: Vec<(String, PathBuf)> = std::fs::read_dir(&themes)
        .unwrap_or_else(|e| panic!("{}: {e}", themes.display()))
        .filter_map(Result::ok)
        .filter(|e| e.path().is_dir())
        .map(|e| {
            (
                e.file_name().to_string_lossy().into_owned(),
                e.path().join("package.json"),
            )
        })
        .collect();
    found.sort();
    found
}

/// Every package, read and checked, with everything wrong with any of them.
fn read_all() -> (Vec<Package>, Vec<String>) {
    let mut packages = Vec::new();
    let mut bad = Vec::new();
    for (folder, file) in package_files() {
        match std::fs::read_to_string(&file) {
            Ok(json) => match check(&folder, &json) {
                Ok(p) => packages.push(p),
                Err(problems) => bad.extend(problems),
            },
            Err(e) => bad.push(format!("{folder}: no package.json: {e}")),
        }
    }
    (packages, bad)
}

#[test]
fn every_theme_package_is_well_formed_and_reads_well() {
    let (packages, bad) = read_all();
    assert_eq!(bad, Vec::<String>::new());
    assert!(!packages.is_empty(), "no packages in themes/");
}

#[test]
fn theme_names_are_unique_across_packages() {
    let (packages, _) = read_all();
    assert_eq!(clashing_names(&packages), Vec::<String>::new());
}
