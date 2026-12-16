use std::fmt;
use std::fs;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};

use chrono::NaiveDate;
use glob::Pattern;
use serde::Deserialize;

use crate::cli::{Cli, DateRange, GroupBy, OutputFormat, normalize_extension, resolve_date_range};
use crate::model::AuthorMode;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub config_path: Option<PathBuf>,
    pub root: PathBuf,
    pub repositories: Vec<PathBuf>,
    pub includes: Vec<String>,
    pub excluded_repos: Vec<String>,
    pub excluded_extensions: Vec<String>,
    pub range: DateRange,
    pub group_by: Option<GroupBy>,
    pub author_mode: AuthorMode,
    pub show_all: bool,
    pub output_format: OutputFormat,
    pub jobs: Option<NonZeroUsize>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ConfigFile {
    root: Option<PathBuf>,
    repositories: Vec<PathBuf>,
    include: Vec<String>,
    exclude: Vec<String>,
    exclude_extensions: Vec<String>,
    month: Option<String>,
    start: Option<String>,
    end: Option<String>,
    by: Option<GroupBy>,
    author: Option<String>,
    all_authors: bool,
    show_all: bool,
    format: Option<OutputFormat>,
    jobs: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError(String);

impl fmt::Display for ConfigError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for ConfigError {}

pub fn load_settings(
    cli: &Cli,
    current_dir: &Path,
    today: NaiveDate,
) -> Result<Settings, ConfigError> {
    let (config_path, config) = load_config(cli, current_dir)?;
    validate_config_file(&config, today)
        .map_err(|error| with_config_path(config_path.as_deref(), error))?;
    validate_cli(cli, current_dir, today)?;
    let config_dir = config_path
        .as_deref()
        .and_then(Path::parent)
        .unwrap_or(current_dir);
    let root = if let Some(root) = &cli.root {
        absolutize(current_dir, root)
    } else if let Some(root) = &config.root {
        absolutize(config_dir, root)
    } else {
        current_dir.to_path_buf()
    };
    let author_mode = resolve_author_mode(cli, &config)?;

    let repositories = if cli.repos.is_empty() {
        config.repositories
    } else {
        cli.repos.clone()
    };
    let includes = merge_lists(config.include, &cli.includes);
    let excluded_repos = merge_lists(config.exclude, &cli.excluded_repos);

    let raw_extensions = merge_lists(config.exclude_extensions, &cli.excluded_extensions);
    let excluded_extensions = raw_extensions
        .iter()
        .map(|extension| {
            normalize_extension(extension)
                .map_err(|error| ConfigError(format!("field exclude_extensions: {error}")))
        })
        .collect::<Result<_, _>>()?;

    let range = resolve_date_range(
        cli.month.as_deref().or(config.month.as_deref()),
        cli.start.as_deref().or(config.start.as_deref()),
        cli.end.as_deref().or(config.end.as_deref()),
        today,
    )
    .map_err(|error| ConfigError(format!("date fields: {error}")))?;
    let output_format = if cli.json {
        OutputFormat::Json
    } else if cli.csv {
        OutputFormat::Csv
    } else if cli.tsv {
        OutputFormat::Tsv
    } else {
        cli.format.or(config.format).unwrap_or_default()
    };
    let jobs = match cli.jobs {
        Some(jobs) => Some(jobs),
        None => config
            .jobs
            .map(|jobs| {
                NonZeroUsize::new(jobs)
                    .ok_or_else(|| {
                        ConfigError("configuration field jobs must be greater than zero".to_owned())
                    })
                    .map_err(|error| with_config_path(config_path.as_deref(), error))
            })
            .transpose()?,
    };

    Ok(Settings {
        config_path,
        root,
        repositories,
        includes,
        excluded_repos,
        excluded_extensions,
        range,
        group_by: cli.by.or(config.by),
        author_mode,
        show_all: cli.show_all || config.show_all,
        output_format,
        jobs,
    })
}

fn load_config(
    cli: &Cli,
    current_dir: &Path,
) -> Result<(Option<PathBuf>, ConfigFile), ConfigError> {
    if cli.no_config {
        return Ok((None, ConfigFile::default()));
    }
    let (path, required) = match &cli.config {
        Some(path) => (absolutize(current_dir, path), true),
        None => {
            let primary = current_dir.join(".git-reckon.toml");
            if primary.exists() {
                (primary, false)
            } else {
                (current_dir.join(".gitstats.toml"), false)
            }
        }
    };
    if !path.exists() && !required {
        return Ok((None, ConfigFile::default()));
    }
    let contents = fs::read_to_string(&path).map_err(|error| {
        ConfigError(format!(
            "cannot read configuration {}: {error}",
            path.display()
        ))
    })?;
    let config = toml::from_str(&contents).map_err(|error| {
        ConfigError(format!("invalid configuration {}: {error}", path.display()))
    })?;
    Ok((Some(path), config))
}

fn resolve_author_mode(cli: &Cli, config: &ConfigFile) -> Result<AuthorMode, ConfigError> {
    if let Some(author) = &cli.author {
        return nonempty_author(author).map(AuthorMode::Pattern);
    }
    if cli.all_authors {
        return Ok(AuthorMode::All);
    }
    match (&config.author, config.all_authors) {
        (Some(_), true) => Err(ConfigError(
            "configuration fields author and all_authors cannot be used together".to_owned(),
        )),
        (Some(author), false) => nonempty_author(author).map(AuthorMode::Pattern),
        (None, true) => Ok(AuthorMode::All),
        (None, false) => Ok(AuthorMode::PerRepository),
    }
}

fn validate_config_file(config: &ConfigFile, today: NaiveDate) -> Result<(), ConfigError> {
    validate_patterns("field include", &config.include)?;
    validate_patterns("field exclude", &config.exclude)?;
    for extension in &config.exclude_extensions {
        normalize_extension(extension)
            .map_err(|error| ConfigError(format!("field exclude_extensions: {error}")))?;
    }
    if let Some(month) = config.month.as_deref() {
        resolve_date_range(Some(month), None, None, today)
            .map_err(|error| ConfigError(format!("field month: {error}")))?;
    }
    for (field, value) in [("start", &config.start), ("end", &config.end)] {
        if value
            .as_deref()
            .is_some_and(|value| value.trim().is_empty())
        {
            return Err(ConfigError(format!("field {field} cannot be empty")));
        }
    }
    match (&config.author, config.all_authors) {
        (Some(_), true) => {
            return Err(ConfigError(
                "fields author and all_authors cannot be used together".to_owned(),
            ));
        }
        (Some(author), false) => {
            nonempty_author(author)
                .map_err(|error| ConfigError(format!("field author: {error}")))?;
        }
        _ => {}
    }
    if config.jobs == Some(0) {
        return Err(ConfigError(
            "field jobs must be greater than zero".to_owned(),
        ));
    }
    Ok(())
}

fn validate_cli(cli: &Cli, current_dir: &Path, today: NaiveDate) -> Result<(), ConfigError> {
    cli.validate(current_dir, today)
        .map_err(|error| ConfigError(format!("CLI: {error}")))?;
    validate_patterns("CLI --include", &cli.includes)?;
    validate_patterns("CLI --exclude-repo", &cli.excluded_repos)
}

fn nonempty_author(author: &str) -> Result<String, ConfigError> {
    if author.trim().is_empty() {
        Err(ConfigError(
            "author must be a non-empty Git pattern".to_owned(),
        ))
    } else {
        Ok(author.to_owned())
    }
}

fn merge_lists(mut configured: Vec<String>, command_line: &[String]) -> Vec<String> {
    configured.extend(command_line.iter().cloned());
    configured
}

fn validate_patterns(field: &str, patterns: &[String]) -> Result<(), ConfigError> {
    for pattern in patterns {
        Pattern::new(pattern).map_err(|error| {
            ConfigError(format!("invalid {field} pattern {pattern:?}: {error}"))
        })?;
    }
    Ok(())
}

fn with_config_path(path: Option<&Path>, error: ConfigError) -> ConfigError {
    match path {
        Some(path) => ConfigError(format!("invalid configuration {}: {error}", path.display())),
        None => error,
    }
}

fn absolutize(base: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        base.join(path)
    }
}
