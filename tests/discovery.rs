use std::fs;
use std::path::{Path, PathBuf};

use git_reckon::discovery::discover_repositories;

fn repository(path: &Path, git_file: bool) {
    fs::create_dir_all(path).unwrap();
    if git_file {
        fs::write(path.join(".git"), "gitdir: elsewhere\n").unwrap();
    } else {
        fs::create_dir(path.join(".git")).unwrap();
    }
}

fn displays(root: &Path, repos: &[PathBuf], includes: &[&str], excludes: &[&str]) -> Vec<String> {
    discover_repositories(
        root,
        repos,
        &includes
            .iter()
            .map(|value| (*value).to_owned())
            .collect::<Vec<_>>(),
        &excludes
            .iter()
            .map(|value| (*value).to_owned())
            .collect::<Vec<_>>(),
    )
    .unwrap()
    .into_iter()
    .map(|repo| repo.display)
    .collect()
}

#[test]
fn discovers_root_or_direct_children_with_git_files_and_directories() {
    let parent = tempfile::tempdir().unwrap();
    let root_repo = parent.path().join("root");
    repository(&root_repo, false);
    repository(&root_repo.join("nested"), false);
    assert_eq!(displays(&root_repo, &[], &[], &[]), ["."]);

    let root = parent.path().join("collection");
    fs::create_dir(&root).unwrap();
    repository(&root.join("zeta"), false);
    repository(&root.join("alpha"), true);
    repository(&root.join("plain/nested"), false);
    assert_eq!(displays(&root, &[], &[], &[]), ["alpha", "zeta"]);
}

#[test]
fn includes_nested_repositories_and_ignores_missing_or_non_repo_matches() {
    let temp = tempfile::tempdir().unwrap();
    repository(&temp.path().join("groups/one"), false);
    fs::create_dir_all(temp.path().join("groups/plain")).unwrap();

    assert_eq!(
        displays(temp.path(), &[], &["groups/*", "missing/*"], &[]),
        ["groups/one"]
    );
}

#[test]
fn explicit_repositories_replace_defaults_and_absolute_paths_can_be_external() {
    let root = tempfile::tempdir().unwrap();
    let external = tempfile::tempdir().unwrap();
    repository(&root.path().join("default"), false);
    repository(&root.path().join("chosen"), false);
    repository(&external.path().join("outside"), false);
    let outside = external.path().join("outside");

    let found = displays(
        root.path(),
        &[PathBuf::from("chosen"), outside.clone()],
        &[],
        &[],
    );
    assert_eq!(found[0], "chosen");
    assert_eq!(found[1], outside.to_string_lossy());
}

#[test]
fn sorting_deduplication_and_repeatable_glob_exclusions_are_stable() {
    let temp = tempfile::tempdir().unwrap();
    repository(&temp.path().join("a"), false);
    repository(&temp.path().join("b"), false);
    repository(&temp.path().join("groups/c"), false);
    repository(&temp.path().join("groups/d"), false);

    assert_eq!(
        displays(
            temp.path(),
            &[PathBuf::from("b"), PathBuf::from("a"), PathBuf::from("b")],
            &["groups/*", "a"],
            &["b", "groups/d"],
        ),
        ["a", "groups/c"]
    );
}

#[test]
fn absolute_exclusions_normalize_against_the_root() {
    let temp = tempfile::tempdir().unwrap();
    repository(&temp.path().join("one"), false);
    let excluded = temp.path().join("one").to_string_lossy().into_owned();
    assert!(displays(temp.path(), &[], &[], &[&excluded]).is_empty());
}

#[test]
fn relative_external_and_symlink_selectors_exclude_the_same_repository() {
    let parent = tempfile::tempdir().unwrap();
    let root = parent.path().join("root");
    let outside = parent.path().join("outside");
    fs::create_dir(&root).unwrap();
    repository(&outside, false);

    assert!(displays(&root, &[PathBuf::from("../outside")], &[], &["../outside"]).is_empty());

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();
        assert!(displays(&root, &[PathBuf::from("link")], &[], &["link"]).is_empty());

        let nested = parent.path().join("nested");
        repository(&nested.join("repo"), false);
        std::os::unix::fs::symlink(&nested, root.join("nested-link")).unwrap();
        let found = displays(&root, &[], &["nested-link/*"], &["nested-link/*"]);
        assert!(
            !found
                .iter()
                .any(|display| display.ends_with("/nested/repo")),
            "{found:?}"
        );
    }
}

#[test]
fn expands_tilde_for_explicit_repositories() {
    let Some(home) = std::env::var_os("HOME") else {
        return;
    };
    let home = PathBuf::from(home);
    let temp = tempfile::Builder::new()
        .prefix("git-reckon-")
        .tempdir_in(&home)
        .unwrap();
    repository(&temp.path().join("repo"), false);
    let relative = temp.path().strip_prefix(&home).unwrap().join("repo");
    let tilde = PathBuf::from("~").join(relative);

    let found = discover_repositories(Path::new("/"), &[tilde], &[], &[]).unwrap();
    assert_eq!(
        found[0].path,
        dunce::canonicalize(temp.path().join("repo")).unwrap()
    );
}

#[test]
fn retains_an_explicit_missing_path_for_per_repository_diagnostics() {
    let temp = tempfile::tempdir().unwrap();
    let found = discover_repositories(temp.path(), &[PathBuf::from("missing")], &[], &[]).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].display, "missing");
}
