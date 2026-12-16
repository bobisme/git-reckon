use std::collections::BTreeMap;
use std::env;
use std::fmt;
use std::fs;
use std::path::{Component, Path, PathBuf};

use glob::{MatchOptions, Pattern, glob_with};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repository {
    pub path: PathBuf,
    pub display: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveryError(String);

impl fmt::Display for DiscoveryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for DiscoveryError {}

pub fn discover_repositories(
    root: &Path,
    repositories: &[PathBuf],
    includes: &[String],
    exclusions: &[String],
) -> Result<Vec<Repository>, DiscoveryError> {
    let root = absolute(root)?;
    let mut candidates = Vec::new();

    if repositories.is_empty() {
        discover_defaults(&root, &mut candidates)?;
    } else {
        for repository in repositories {
            let path = resolve_path(&root, repository)?;
            candidates.push(path);
        }
    }

    for include in includes {
        candidates.extend(expand_include(&root, include)?);
    }

    let exclusion_patterns = exclusions
        .iter()
        .map(|value| {
            selector_identities(&root, value)?
                .into_iter()
                .map(|normalized| {
                    Pattern::new(&normalized).map_err(|error| {
                        DiscoveryError(format!("invalid repository exclusion {value:?}: {error}"))
                    })
                })
                .collect::<Result<Vec<_>, _>>()
        })
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();

    let mut unique = BTreeMap::new();
    for candidate in candidates {
        let lexical_display = display_path(&root, &lexical_normalize(&candidate));
        let path = canonical_or_lexical(&candidate)?;
        let display = display_path(&root, &path);
        if exclusion_patterns.iter().any(|pattern| {
            pattern.matches_path_with(Path::new(&display), match_options())
                || pattern.matches_path_with(Path::new(&lexical_display), match_options())
        }) {
            continue;
        }
        let outside_root = path.strip_prefix(&root).is_err();
        unique
            .entry((outside_root, display.clone()))
            .or_insert(Repository { path, display });
    }

    Ok(unique.into_values().collect())
}

fn discover_defaults(root: &Path, candidates: &mut Vec<PathBuf>) -> Result<(), DiscoveryError> {
    if is_repository(root) {
        candidates.push(root.to_path_buf());
        return Ok(());
    }
    let entries = fs::read_dir(root).map_err(|error| {
        DiscoveryError(format!(
            "cannot scan repository root {}: {error}",
            root.display()
        ))
    })?;
    for entry in entries {
        let entry = entry.map_err(|error| {
            DiscoveryError(format!(
                "cannot read an entry below {}: {error}",
                root.display()
            ))
        })?;
        let path = entry.path();
        if path.is_dir() && is_repository(&path) {
            candidates.push(path);
        }
    }
    Ok(())
}

fn expand_include(root: &Path, include: &str) -> Result<Vec<PathBuf>, DiscoveryError> {
    let expanded = expand_tilde(Path::new(include))?;
    let pattern = if expanded.is_absolute() {
        expanded.to_string_lossy().into_owned()
    } else {
        format!(
            "{}/{}",
            Pattern::escape(&root.to_string_lossy()),
            expanded.to_string_lossy()
        )
    };
    let matches = glob_with(&pattern, match_options()).map_err(|error| {
        DiscoveryError(format!("invalid repository include {include:?}: {error}"))
    })?;
    let mut found = Vec::new();
    for result in matches {
        let path = result.map_err(|error| {
            DiscoveryError(format!("cannot evaluate include {include:?}: {error}"))
        })?;
        if path.is_dir() && is_repository(&path) {
            found.push(path);
        }
    }
    Ok(found)
}

fn is_repository(path: &Path) -> bool {
    path.is_dir() && path.join(".git").exists()
}

fn resolve_path(root: &Path, value: &Path) -> Result<PathBuf, DiscoveryError> {
    let expanded = expand_tilde(value)?;
    Ok(if expanded.is_absolute() {
        expanded
    } else {
        root.join(expanded)
    })
}

fn normalize_selector(root: &Path, value: &str) -> Result<String, DiscoveryError> {
    let path = expand_tilde(Path::new(value))?;
    if path.is_absolute() {
        let normalized = lexical_normalize(&path);
        Ok(normalized
            .strip_prefix(root)
            .map_or_else(|_| normalized.to_string_lossy().into_owned(), path_text))
    } else {
        Ok(path_text(&lexical_normalize(&path)))
    }
}

fn selector_identities(root: &Path, value: &str) -> Result<Vec<String>, DiscoveryError> {
    let lexical = normalize_selector(root, value)?;
    let resolved = resolve_path(root, Path::new(value))?;
    let canonical = display_path(root, &canonical_or_lexical(&resolved)?);
    if canonical == lexical {
        Ok(vec![lexical])
    } else {
        Ok(vec![lexical, canonical])
    }
}

fn absolute(path: &Path) -> Result<PathBuf, DiscoveryError> {
    let expanded = expand_tilde(path)?;
    let path = if expanded.is_absolute() {
        expanded
    } else {
        env::current_dir()
            .map_err(|error| DiscoveryError(format!("cannot read current directory: {error}")))?
            .join(expanded)
    };
    canonical_or_lexical(&path)
}

fn canonical_or_lexical(path: &Path) -> Result<PathBuf, DiscoveryError> {
    // dunce: on Windows, std's canonicalize returns a `\\?\` verbatim path
    // that never strip_prefix-matches the plain root, so every repository was
    // shown by its full verbatim path. dunce returns the plain form when safe.
    match dunce::canonicalize(path) {
        Ok(path) => Ok(path),
        Err(_) => Ok(lexical_normalize(path)),
    }
}

fn lexical_normalize(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir if normalized.file_name().is_some() => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

fn expand_tilde(path: &Path) -> Result<PathBuf, DiscoveryError> {
    let mut components = path.components();
    if !matches!(components.next(), Some(Component::Normal(first)) if first == "~") {
        return Ok(path.to_path_buf());
    }
    // Windows usually has no HOME; fall back to the platform home (the profile).
    let home = env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .or_else(|| env::home_dir().map(PathBuf::into_os_string))
        .ok_or_else(|| DiscoveryError("cannot expand '~': no home directory found".to_owned()))?;
    Ok(PathBuf::from(home).join(components.as_path()))
}

fn display_path(root: &Path, path: &Path) -> String {
    path.strip_prefix(root).map_or_else(
        |_| path.to_string_lossy().into_owned(),
        |relative| {
            if relative.as_os_str().is_empty() {
                ".".to_owned()
            } else {
                path_text(relative)
            }
        },
    )
}

fn path_text(path: &Path) -> String {
    path.to_string_lossy()
        .replace(std::path::MAIN_SEPARATOR, "/")
}

fn match_options() -> MatchOptions {
    MatchOptions {
        case_sensitive: true,
        require_literal_separator: true,
        require_literal_leading_dot: false,
    }
}
