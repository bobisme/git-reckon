use std::fmt;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};

use chrono::{Datelike, Local, NaiveDate};
use clap::{Parser, ValueEnum};
use serde::{Deserialize, Serialize};

use crate::model::AuthorMode;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OutputFormat {
    #[default]
    Auto,
    Text,
    Pretty,
    Json,
    Csv,
    Tsv,
}

/// A period to split the selected range into.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GroupBy {
    /// Local-time calendar months.
    Month,
}

impl GroupBy {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Month => "month",
        }
    }
}

#[derive(Debug, Clone, Parser)]
#[command(
    name = "git-reckon",
    version,
    about = "Compute Git statistics for repositories in a date range",
    long_about = "Compute commit and changed-line statistics for Git repositories. The current working directory is the default root. Repository policy may come from CLI arguments or .git-reckon.toml."
)]
pub struct Cli {
    /// Repository paths. These replace automatic discovery.
    pub repos: Vec<PathBuf>,

    /// Root for repository paths and automatic discovery.
    #[arg(long)]
    pub root: Option<PathBuf>,

    /// Load configuration from this TOML file.
    #[arg(long, value_name = "PATH", conflicts_with = "no_config")]
    pub config: Option<PathBuf>,

    /// Do not load .git-reckon.toml.
    #[arg(long, conflicts_with = "config")]
    pub no_config: bool,

    /// Include a repository path or glob. May be repeated.
    #[arg(long = "include", value_name = "PATH_OR_GLOB")]
    pub includes: Vec<String>,

    /// Exclude a repository path or glob. May be repeated.
    #[arg(
        long = "exclude-repo",
        visible_alias = "exclude",
        value_name = "PATH_OR_GLOB"
    )]
    pub excluded_repos: Vec<String>,

    /// Exclude an extension from file and line totals. May be repeated.
    #[arg(long = "exclude-extension", value_name = "EXT")]
    pub excluded_extensions: Vec<String>,

    /// Month in YYYY-MM form. Defaults to the current month.
    #[arg(long)]
    pub month: Option<String>,

    /// Range start as a Git date expression. Overrides the month start.
    #[arg(long)]
    pub start: Option<String>,

    /// Range end as a Git date expression. Overrides the month end.
    #[arg(long)]
    pub end: Option<String>,

    /// Split the range into periods, e.g. `--by month --start 2025-01-01 --end 2026-01-01`.
    #[arg(long, value_enum, value_name = "PERIOD")]
    pub by: Option<GroupBy>,

    /// Filter every repository with this Git author pattern.
    #[arg(long, conflicts_with = "all_authors")]
    pub author: Option<String>,

    /// Disable author filtering.
    #[arg(long, conflicts_with = "author")]
    pub all_authors: bool,

    /// Include repositories with zero selected commits.
    #[arg(long)]
    pub show_all: bool,

    /// Select the output format.
    #[arg(long, value_enum, conflicts_with_all = ["csv", "tsv", "json"])]
    pub format: Option<OutputFormat>,

    /// Print Python-compatible CSV output.
    #[arg(long, conflicts_with_all = ["format", "tsv", "json"])]
    pub csv: bool,

    /// Print tab-separated output.
    #[arg(long, conflicts_with_all = ["format", "csv", "json"])]
    pub tsv: bool,

    /// Print JSON output.
    #[arg(long, conflicts_with_all = ["format", "csv", "tsv"])]
    pub json: bool,

    /// Maximum repositories to process concurrently.
    #[arg(long)]
    pub jobs: Option<NonZeroUsize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DateRange {
    pub start: String,
    pub end: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedCli {
    pub root: PathBuf,
    pub range: DateRange,
    pub author_mode: AuthorMode,
    pub excluded_extensions: Vec<String>,
    pub output_format: OutputFormat,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliError(String);

impl fmt::Display for CliError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for CliError {}

impl Cli {
    pub fn validate(&self, current_dir: &Path, today: NaiveDate) -> Result<ValidatedCli, CliError> {
        let root = self.root.as_ref().map_or_else(
            || current_dir.to_path_buf(),
            |root| absolutize(current_dir, root),
        );
        let range = resolve_date_range(
            self.month.as_deref(),
            self.start.as_deref(),
            self.end.as_deref(),
            today,
        )?;
        let author_mode = match (&self.author, self.all_authors) {
            (Some(author), false) if author.trim().is_empty() => {
                return Err(CliError(
                    "--author requires a non-empty Git author pattern".to_owned(),
                ));
            }
            (Some(author), false) => AuthorMode::Pattern(author.clone()),
            (None, true) => AuthorMode::All,
            (None, false) => AuthorMode::PerRepository,
            (Some(_), true) => {
                return Err(CliError(
                    "--author cannot be used with --all-authors".to_owned(),
                ));
            }
        };
        let excluded_extensions = self
            .excluded_extensions
            .iter()
            .map(|extension| normalize_extension(extension))
            .collect::<Result<_, _>>()?;
        let output_format = if self.json {
            OutputFormat::Json
        } else if self.csv {
            OutputFormat::Csv
        } else if self.tsv {
            OutputFormat::Tsv
        } else {
            self.format.unwrap_or_default()
        };

        Ok(ValidatedCli {
            root,
            range,
            author_mode,
            excluded_extensions,
            output_format,
        })
    }

    pub fn validate_now(&self, current_dir: &Path) -> Result<ValidatedCli, CliError> {
        self.validate(current_dir, Local::now().date_naive())
    }
}

pub fn resolve_date_range(
    month: Option<&str>,
    start: Option<&str>,
    end: Option<&str>,
    today: NaiveDate,
) -> Result<DateRange, CliError> {
    let default_month = format!("{:04}-{:02}", today.year(), today.month());
    let (month_start, month_end) = month_bounds(month.unwrap_or(&default_month))?;
    Ok(DateRange {
        start: start.unwrap_or(&month_start).to_owned(),
        end: end.unwrap_or(&month_end).to_owned(),
    })
}

pub fn normalize_extension(extension: &str) -> Result<String, CliError> {
    let extension = extension
        .trim()
        .trim_start_matches('.')
        .to_ascii_lowercase();
    if extension.is_empty()
        || !extension
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'+' | b'-'))
    {
        return Err(CliError(format!(
            "invalid extension {extension:?}; use a value such as json or .rs"
        )));
    }
    Ok(format!(".{extension}"))
}

fn month_bounds(month: &str) -> Result<(String, String), CliError> {
    let Some((year, month_number)) = month.split_once('-') else {
        return Err(invalid_month(month));
    };
    if year.len() != 4 || month_number.len() != 2 {
        return Err(invalid_month(month));
    }
    let year: i32 = year.parse().map_err(|_| invalid_month(month))?;
    let month_number: u32 = month_number.parse().map_err(|_| invalid_month(month))?;
    NaiveDate::from_ymd_opt(year, month_number, 1).ok_or_else(|| invalid_month(month))?;
    let (next_year, next_month) = if month_number == 12 {
        (year + 1, 1)
    } else {
        (year, month_number + 1)
    };
    Ok((
        format!("{year:04}-{month_number:02}-01"),
        format!("{next_year:04}-{next_month:02}-01"),
    ))
}

fn invalid_month(month: &str) -> CliError {
    CliError(format!(
        "invalid month {month:?}; expected YYYY-MM with a real calendar month"
    ))
}

fn absolutize(base: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        base.join(path)
    }
}
