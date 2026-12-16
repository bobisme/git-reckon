use std::fmt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::{io::Write, str, thread};

use crate::model::RepositoryStats;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitError {
    repo: PathBuf,
    detail: String,
}

impl GitError {
    fn new(repo: &Path, detail: impl Into<String>) -> Self {
        Self {
            repo: repo.to_path_buf(),
            detail: detail.into(),
        }
    }

    pub fn repo(&self) -> &Path {
        &self.repo
    }
}

impl fmt::Display for GitError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "Git command failed in {}: {}",
            self.repo.display(),
            self.detail
        )
    }
}

impl std::error::Error for GitError {}

pub fn configured_author_email(repo: &Path) -> Result<Option<String>, GitError> {
    let output = git_output(repo, ["config", "--get", "user.email"])?;
    if output.status.success() {
        let email = decode_stdout(repo, output)?.trim().to_owned();
        return Ok((!email.is_empty()).then_some(email));
    }

    if output.status.code() == Some(1) && output.stdout.is_empty() {
        return Ok(None);
    }

    Err(command_failure(
        repo,
        "git config --get user.email",
        &output,
    ))
}

pub fn has_head(repo: &Path) -> Result<bool, GitError> {
    let output = git_output(repo, ["rev-parse", "--verify", "--quiet", "HEAD"])?;
    if output.status.success() {
        return Ok(true);
    }
    if output.status.code() == Some(1) {
        return Ok(false);
    }
    Err(command_failure(
        repo,
        "git rev-parse --verify --quiet HEAD",
        &output,
    ))
}

pub fn select_revisions(
    repo: &Path,
    start: &str,
    end: &str,
    author: Option<&str>,
) -> Result<Vec<String>, GitError> {
    if !has_head(repo)? {
        return Ok(Vec::new());
    }

    let range = resolve_date_range(repo, start, end)?;
    rev_list_resolved(repo, &range, author)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedDateRange {
    start_expression: String,
    start_timestamp: i64,
    inclusive_end: i64,
}

impl ResolvedDateRange {
    /// Inclusive start, Unix seconds.
    pub fn start_timestamp(&self) -> i64 {
        self.start_timestamp
    }

    /// Exclusive end, Unix seconds.
    pub fn end_timestamp(&self) -> i64 {
        self.inclusive_end + 1
    }
}

pub fn resolve_date_range(
    repo: &Path,
    start: &str,
    end: &str,
) -> Result<ResolvedDateRange, GitError> {
    let start_expression = at_midnight(start);
    let start_timestamp = parse_git_date(repo, start)?;
    let end_timestamp = parse_git_date(repo, end)?;
    if start_timestamp >= end_timestamp {
        return Err(GitError::new(
            repo,
            "range start must be earlier than range end",
        ));
    }
    let inclusive_end = end_timestamp
        .checked_sub(1)
        .ok_or_else(|| GitError::new(repo, "range end is outside the supported timestamp range"))?;
    Ok(ResolvedDateRange {
        start_expression,
        start_timestamp,
        inclusive_end,
    })
}

pub fn select_revisions_resolved(
    repo: &Path,
    range: &ResolvedDateRange,
    author: Option<&str>,
) -> Result<Vec<String>, GitError> {
    if !has_head(repo)? {
        return Ok(Vec::new());
    }

    rev_list_resolved(repo, range, author)
}

fn rev_list_resolved(
    repo: &Path,
    range: &ResolvedDateRange,
    author: Option<&str>,
) -> Result<Vec<String>, GitError> {
    let stdout = run_rev_list(repo, range, author, None)?;
    Ok(stdout.lines().map(str::to_owned).collect())
}

/// Like [`select_revisions_resolved`], but pairs each revision with its committer
/// timestamp, the date the range filter applies to.
pub fn select_timed_revisions_resolved(
    repo: &Path,
    range: &ResolvedDateRange,
    author: Option<&str>,
) -> Result<Vec<(String, i64)>, GitError> {
    if !has_head(repo)? {
        return Ok(Vec::new());
    }
    let stdout = run_rev_list(repo, range, author, Some("%ct"))?;
    parse_timed_rev_list(repo, &stdout)
}

fn run_rev_list(
    repo: &Path,
    range: &ResolvedDateRange,
    author: Option<&str>,
    format: Option<&str>,
) -> Result<String, GitError> {
    let mut command = Command::new("git");
    command.arg("rev-list");
    if let Some(author) = author {
        command.arg(format!("--author={author}"));
    }
    if let Some(format) = format {
        command.arg(format!("--format={format}"));
    }
    command
        .arg(format!("--since-as-filter={}", range.start_expression))
        .arg(format!("--before=@{}", range.inclusive_end))
        .arg("HEAD")
        .current_dir(repo);

    let output = command
        .output()
        .map_err(|error| GitError::new(repo, format!("could not execute git rev-list: {error}")))?;
    if !output.status.success() {
        return Err(command_failure(repo, "git rev-list", &output));
    }
    decode_stdout(repo, output)
}

/// Parse `git rev-list --format=%ct`: a `commit <sha>` header line followed by
/// the timestamp line for each revision.
fn parse_timed_rev_list(repo: &Path, output: &str) -> Result<Vec<(String, i64)>, GitError> {
    let mut revisions = Vec::new();
    let mut pending: Option<&str> = None;
    for line in output.lines() {
        if let Some(sha) = line.strip_prefix("commit ") {
            if let Some(previous) = pending.replace(sha) {
                return Err(GitError::new(
                    repo,
                    format!("git rev-list gave no timestamp for {previous}"),
                ));
            }
            continue;
        }
        let sha = pending
            .take()
            .ok_or_else(|| GitError::new(repo, format!("unexpected git rev-list line {line:?}")))?;
        let timestamp = line.trim().parse::<i64>().map_err(|error| {
            GitError::new(
                repo,
                format!("invalid commit timestamp {line:?} for {sha}: {error}"),
            )
        })?;
        revisions.push((sha.to_owned(), timestamp));
    }
    if let Some(sha) = pending {
        return Err(GitError::new(
            repo,
            format!("git rev-list gave no timestamp for {sha}"),
        ));
    }
    Ok(revisions)
}

pub fn collect_repository_stats(
    repo: &Path,
    result_name: PathBuf,
    start: &str,
    end: &str,
    author: Option<&str>,
    excluded_extensions: &[String],
) -> Result<RepositoryStats, GitError> {
    let revisions = select_revisions(repo, start, end, author)?;
    let numstat = numstat_for_revisions(repo, &revisions, excluded_extensions)?;
    Ok(RepositoryStats {
        repo: result_name,
        author: author.map(str::to_owned),
        commits: revisions.len().try_into().map_err(|error| {
            GitError::new(repo, format!("commit count cannot fit in u64: {error}"))
        })?,
        files: numstat.files,
        insertions: numstat.insertions,
        deletions: numstat.deletions,
    })
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Numstat {
    pub files: u64,
    pub insertions: u64,
    pub deletions: u64,
}

impl Numstat {
    pub fn checked_add(self, repo: &Path, other: Self) -> Result<Self, GitError> {
        Ok(Self {
            files: checked_sum(repo, "file", self.files, other.files)?,
            insertions: checked_sum(repo, "insertion", self.insertions, other.insertions)?,
            deletions: checked_sum(repo, "deletion", self.deletions, other.deletions)?,
        })
    }
}

pub fn numstat_for_revisions(
    repo: &Path,
    revisions: &[String],
    excluded_extensions: &[String],
) -> Result<Numstat, GitError> {
    if revisions.is_empty() {
        return Ok(Numstat::default());
    }

    let mut command = Command::new("git");
    command
        .args(["show", "--pretty=tformat:", "--numstat", "--stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .current_dir(repo);
    if !excluded_extensions.is_empty() {
        command.arg("--");
        for extension in excluded_extensions {
            command.arg(format!(":(exclude,icase,glob)**/*{extension}"));
        }
    }
    let mut child = command
        .spawn()
        .map_err(|error| GitError::new(repo, format!("could not execute git show: {error}")))?;
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| GitError::new(repo, "could not open git show input"))?;
    let input = format!("{}\n", revisions.join("\n"));
    let writer = thread::spawn(move || stdin.write_all(input.as_bytes()));
    let output = child
        .wait_with_output()
        .map_err(|error| GitError::new(repo, format!("could not read git show output: {error}")))?;
    let write_result = writer
        .join()
        .map_err(|_| GitError::new(repo, "git show input writer panicked"))?;
    if !output.status.success() {
        return Err(command_failure(repo, "git show --numstat --stdin", &output));
    }
    write_result
        .map_err(|error| GitError::new(repo, format!("could not write git show input: {error}")))?;
    parse_numstat(repo, &output.stdout)
}

fn parse_numstat(repo: &Path, output: &[u8]) -> Result<Numstat, GitError> {
    let output = str::from_utf8(output)
        .map_err(|error| GitError::new(repo, format!("git returned non-UTF-8 numstat: {error}")))?;
    let mut stats = Numstat::default();
    for line in output.lines().filter(|line| !line.trim().is_empty()) {
        let mut fields = line.splitn(3, '\t');
        let Some(insertions) = fields.next() else {
            continue;
        };
        let Some(deletions) = fields.next() else {
            continue;
        };
        if fields.next().is_none() {
            continue;
        }
        stats.files = checked_sum(repo, "file", stats.files, 1)?;
        if let Some(value) = parse_numstat_count(repo, "insertion", insertions)? {
            stats.insertions = checked_sum(repo, "insertion", stats.insertions, value)?;
        }
        if let Some(value) = parse_numstat_count(repo, "deletion", deletions)? {
            stats.deletions = checked_sum(repo, "deletion", stats.deletions, value)?;
        }
    }
    Ok(stats)
}

fn parse_numstat_count(repo: &Path, name: &str, value: &str) -> Result<Option<u64>, GitError> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Ok(None);
    }
    value.parse::<u64>().map(Some).map_err(|error| {
        GitError::new(
            repo,
            format!("{name} numstat value {value:?} cannot fit in u64: {error}"),
        )
    })
}

fn checked_sum(repo: &Path, name: &str, current: u64, value: u64) -> Result<u64, GitError> {
    current
        .checked_add(value)
        .ok_or_else(|| GitError::new(repo, format!("{name} total exceeds u64")))
}

fn parse_git_date(repo: &Path, value: &str) -> Result<i64, GitError> {
    if value.trim().is_empty() {
        return Err(GitError::new(repo, "date expression cannot be empty"));
    }
    let value = at_midnight(value);
    let argument = format!("--since={value}");
    let output = Command::new("git")
        .args(["rev-parse", &argument])
        .current_dir(repo)
        .output()
        .map_err(|error| GitError::new(repo, format!("could not parse date {value:?}: {error}")))?;
    if !output.status.success() {
        return Err(command_failure(repo, "git rev-parse --since", &output));
    }
    let parsed = decode_stdout(repo, output)?;
    let timestamp = parsed
        .trim()
        .strip_prefix("--max-age=")
        .ok_or_else(|| GitError::new(repo, format!("Git could not parse date {value:?}")))?;
    timestamp
        .parse::<u64>()
        .map(|timestamp| timestamp as i64)
        .map_err(|error| {
            GitError::new(
                repo,
                format!("invalid Git timestamp for {value:?}: {error}"),
            )
        })
}

pub fn at_midnight(value: &str) -> String {
    if has_clock(value) {
        value.to_owned()
    } else {
        format!("{value} 00:00:00")
    }
}

fn has_clock(value: &str) -> bool {
    value
        .as_bytes()
        .windows(3)
        .any(|window| window[0].is_ascii_digit() && window[1] == b':' && window[2].is_ascii_digit())
}

fn git_output<const N: usize>(repo: &Path, args: [&str; N]) -> Result<Output, GitError> {
    Command::new("git")
        .args(args)
        .current_dir(repo)
        .output()
        .map_err(|error| GitError::new(repo, format!("could not execute git: {error}")))
}

fn decode_stdout(repo: &Path, output: Output) -> Result<String, GitError> {
    String::from_utf8(output.stdout)
        .map_err(|error| GitError::new(repo, format!("git returned non-UTF-8 output: {error}")))
}

fn command_failure(repo: &Path, command: &str, output: &Output) -> GitError {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let status = output
        .status
        .code()
        .map_or_else(|| "signal".to_owned(), |code| format!("exit {code}"));
    let stderr = stderr.trim();
    if stderr.is_empty() {
        GitError::new(repo, format!("{command} returned {status}"))
    } else {
        GitError::new(repo, format!("{command} returned {status}: {stderr}"))
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{at_midnight, parse_git_date, parse_numstat, parse_timed_rev_list};

    #[test]
    fn pairs_revisions_with_their_timestamps() {
        let parsed = parse_timed_rev_list(
            Path::new("repo"),
            "commit aaa\n1700000000\ncommit bbb\n42\n",
        )
        .unwrap();
        assert_eq!(
            parsed,
            [("aaa".to_owned(), 1_700_000_000), ("bbb".to_owned(), 42)]
        );
        assert!(
            parse_timed_rev_list(Path::new("repo"), "")
                .unwrap()
                .is_empty()
        );
        assert!(parse_timed_rev_list(Path::new("repo"), "commit aaa\ncommit bbb\n1\n").is_err());
        assert!(parse_timed_rev_list(Path::new("repo"), "commit aaa\n").is_err());
        assert!(parse_timed_rev_list(Path::new("repo"), "1\n").is_err());
        assert!(parse_timed_rev_list(Path::new("repo"), "commit aaa\nsoon\n").is_err());
    }

    #[test]
    fn completes_dates_without_a_clock() {
        assert_eq!(at_midnight("2024-02-03"), "2024-02-03 00:00:00");
        assert_eq!(at_midnight("2024-02-03 04:05:06"), "2024-02-03 04:05:06");
        assert_eq!(at_midnight("yesterday 4:30"), "yesterday 4:30");
    }

    #[test]
    fn accepts_git_native_named_dates() {
        assert!(parse_git_date(Path::new("."), "Friday").is_ok());
        assert!(parse_git_date(Path::new("."), "never").is_ok());
    }

    #[test]
    fn rejects_decimal_numstat_values_larger_than_u64() {
        for line in [
            "18446744073709551616\t0\toverflow.txt\n",
            "0\t18446744073709551616\toverflow.txt\n",
        ] {
            let error = parse_numstat(Path::new("repo"), line.as_bytes()).unwrap_err();
            assert!(error.to_string().contains("cannot fit in u64"), "{error}");
        }

        let binary = parse_numstat(Path::new("repo"), b"-\t-\tbinary.dat\n").unwrap();
        assert_eq!(binary.files, 1);
        assert_eq!(binary.insertions, 0);
        assert_eq!(binary.deletions, 0);
    }
}
