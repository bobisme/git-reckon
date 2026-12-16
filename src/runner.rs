use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::{panic, thread};

use serde::Serialize;

use crate::cli::{DateRange, GroupBy};
use crate::config::Settings;
use crate::discovery::{DiscoveryError, Repository, discover_repositories};
use crate::git::{
    Numstat, ResolvedDateRange, configured_author_email, numstat_for_revisions, resolve_date_range,
    select_revisions, select_revisions_resolved, select_timed_revisions_resolved,
};
use crate::model::{AuthorMode, RepositoryStats, Totals};
use crate::period::{MonthBucket, bucket_index, month_buckets};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Diagnostic {
    pub repo: PathBuf,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunOutcome {
    /// Per-repository statistics over the whole range.
    pub results: Vec<RepositoryStats>,
    pub totals: Totals,
    pub errors: Vec<Diagnostic>,
    pub advice: Vec<Diagnostic>,
    /// Per-month statistics when the run was grouped with `--by month`.
    pub months: Option<Vec<MonthOutcome>>,
}

impl RunOutcome {
    pub fn failed(&self) -> bool {
        !self.errors.is_empty()
    }
}

/// One calendar month of a grouped run. `results` holds the same repositories, in
/// the same order, as the run's overall results.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonthOutcome {
    /// `YYYY-MM`.
    pub month: String,
    pub range: DateRange,
    pub results: Vec<RepositoryStats>,
    pub totals: Totals,
}

/// A run-level failure: nothing could be measured.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunError(String);

impl fmt::Display for RunError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for RunError {}

impl From<DiscoveryError> for RunError {
    fn from(error: DiscoveryError) -> Self {
        Self(error.to_string())
    }
}

pub fn collect(settings: &Settings) -> Result<RunOutcome, RunError> {
    let repositories = discover_repositories(
        &settings.root,
        &settings.repositories,
        &settings.includes,
        &settings.excluded_repos,
    )?;
    if repositories.is_empty() {
        return Ok(RunOutcome {
            results: Vec::new(),
            totals: Totals::default(),
            errors: Vec::new(),
            advice: Vec::new(),
            months: settings.group_by.map(|_| Vec::new()),
        });
    }
    let jobs = settings.jobs.map_or_else(default_jobs, |jobs| jobs.get());
    let (range, buckets) = match settings.group_by {
        None => {
            let range = repositories
                .iter()
                .find(|repository| repository.path.join(".git").exists())
                .and_then(|repository| {
                    resolve_date_range(&repository.path, &settings.range.start, &settings.range.end)
                        .ok()
                });
            (range, None)
        }
        Some(GroupBy::Month) => {
            let range = resolve_shared_range(&repositories, &settings.range)?;
            let buckets = month_buckets(
                &settings.range,
                range.start_timestamp(),
                range.end_timestamp(),
            )
            .map_err(|error| RunError(format!("--by month: {error}")))?;
            (Some(range), Some(buckets))
        }
    };
    let selections = map_bounded_ordered(&repositories, jobs, |repository| {
        panic::catch_unwind(panic::AssertUnwindSafe(|| {
            select_one(repository, settings, range.as_ref(), buckets.as_deref())
        }))
        .unwrap_or_else(|_| SelectionOutcome {
            result: Err(Diagnostic {
                repo: repository.path.clone(),
                message: "repository worker panicked".to_owned(),
            }),
            advice: None,
        })
    });

    let mut selected = Vec::with_capacity(selections.len());
    let mut errors = Vec::new();
    let mut advice = Vec::new();
    for outcome in selections {
        if let Some(item) = outcome.advice {
            advice.push(item);
        }
        match outcome.result {
            Ok(selection) => selected.push(selection),
            Err(error) => errors.push(error),
        }
    }

    let chunk_size = if jobs == 1 {
        usize::MAX
    } else {
        NUMSTAT_CHUNK_SIZE
    };
    let tasks = selected
        .iter()
        .enumerate()
        .flat_map(|(repository_index, selection)| {
            selection
                .groups
                .iter()
                .enumerate()
                .flat_map(move |(group_index, revisions)| {
                    revisions
                        .chunks(chunk_size)
                        .map(move |revisions| NumstatTask {
                            repository_index,
                            group_index,
                            repo: &selection.repo,
                            revisions,
                        })
                })
        })
        .collect::<Vec<_>>();
    let task_outcomes = map_bounded_ordered(&tasks, jobs, |task| {
        match panic::catch_unwind(panic::AssertUnwindSafe(|| {
            numstat_for_revisions(task.repo, task.revisions, &settings.excluded_extensions)
        })) {
            Ok(result) => result
                .map(|stats| (task.repository_index, task.group_index, stats))
                .map_err(|error| (task.repository_index, error.to_string())),
            Err(_) => Err((
                task.repository_index,
                format!("numstat worker panicked in {}", task.repo.display()),
            )),
        }
    });

    let mut accumulated = selected
        .iter()
        .map(|selection| Ok(vec![Numstat::default(); selection.groups.len()]))
        .collect::<Vec<Result<Vec<Numstat>, String>>>();
    for outcome in task_outcomes {
        match outcome {
            Ok((index, group, stats)) => {
                if let Ok(groups) = &mut accumulated[index] {
                    match groups[group].checked_add(&selected[index].repo, stats) {
                        Ok(sum) => groups[group] = sum,
                        Err(error) => accumulated[index] = Err(error.to_string()),
                    }
                }
            }
            Err((index, message)) => accumulated[index] = Err(message),
        }
    }

    let group_count = buckets.as_ref().map_or(1, Vec::len);
    let mut results = Vec::with_capacity(selected.len());
    let mut grouped_results = vec![Vec::with_capacity(selected.len()); group_count];
    for (selection, numstats) in selected.into_iter().zip(accumulated) {
        let numstats = match numstats.and_then(|numstats| {
            let total = numstats
                .iter()
                .try_fold(Numstat::default(), |sum, &stats| {
                    sum.checked_add(&selection.repo, stats)
                })
                .map_err(|error| error.to_string())?;
            Ok((numstats, total))
        }) {
            Ok(numstats) => numstats,
            Err(message) => {
                errors.push(Diagnostic {
                    repo: selection.repo,
                    message,
                });
                continue;
            }
        };
        let (per_group, total) = numstats;
        let stats = |numstat: Numstat, commits: usize| RepositoryStats {
            repo: selection.repo.clone(),
            author: selection.author.clone(),
            commits: commits as u64,
            files: numstat.files,
            insertions: numstat.insertions,
            deletions: numstat.deletions,
        };
        for ((group_results, numstat), revisions) in grouped_results
            .iter_mut()
            .zip(per_group)
            .zip(&selection.groups)
        {
            group_results.push(stats(numstat, revisions.len()));
        }
        results.push(stats(total, selection.groups.iter().map(Vec::len).sum()));
    }

    let months = buckets.map(|buckets| {
        buckets
            .into_iter()
            .zip(grouped_results)
            .map(|(bucket, results)| MonthOutcome {
                month: bucket.label,
                range: bucket.range,
                totals: Totals::from_results(&results),
                results,
            })
            .collect()
    });
    let totals = Totals::from_results(&results);
    Ok(RunOutcome {
        results,
        totals,
        errors,
        advice,
        months,
    })
}

/// Resolve the range once for the whole run, using the first repository Git can
/// resolve it in. Grouped runs need shared bucket boundaries, so a range that no
/// repository can resolve is a run-level error.
fn resolve_shared_range(
    repositories: &[Repository],
    range: &DateRange,
) -> Result<ResolvedDateRange, RunError> {
    let mut last_error = None;
    for repository in repositories {
        match resolve_date_range(&repository.path, &range.start, &range.end) {
            Ok(resolved) => return Ok(resolved),
            Err(error) => last_error = Some(error),
        }
    }
    Err(RunError(match last_error {
        Some(error) => format!("cannot resolve the date range: {error}"),
        None => "cannot resolve the date range".to_owned(),
    }))
}

const NUMSTAT_CHUNK_SIZE: usize = 64;

#[derive(Debug)]
struct Selection {
    repo: PathBuf,
    author: Option<String>,
    /// Revisions per bucket; a single group when the run is not grouped.
    groups: Vec<Vec<String>>,
}

#[derive(Debug)]
struct SelectionOutcome {
    result: Result<Selection, Diagnostic>,
    advice: Option<Diagnostic>,
}

#[derive(Debug, Clone, Copy)]
struct NumstatTask<'a> {
    repository_index: usize,
    group_index: usize,
    repo: &'a std::path::Path,
    revisions: &'a [String],
}

fn select_one(
    repository: &Repository,
    settings: &Settings,
    range: Option<&ResolvedDateRange>,
    buckets: Option<&[MonthBucket]>,
) -> SelectionOutcome {
    let (author, advice) = match &settings.author_mode {
        AuthorMode::All => (None, None),
        AuthorMode::Pattern(author) => (Some(author.clone()), None),
        AuthorMode::PerRepository => match configured_author_email(&repository.path) {
            Ok(Some(author)) => (Some(author), None),
            Ok(None) => (
                None,
                Some(Diagnostic {
                    repo: repository.path.clone(),
                    message: "no user.email configured; including all authors".to_owned(),
                }),
            ),
            Err(error) => {
                return SelectionOutcome {
                    result: Err(Diagnostic {
                        repo: repository.path.clone(),
                        message: error.to_string(),
                    }),
                    advice: None,
                };
            }
        },
    };
    let groups = match (range, buckets) {
        (Some(range), Some(buckets)) => {
            select_timed_revisions_resolved(&repository.path, range, author.as_deref()).map(
                |revisions| {
                    let mut groups = vec![Vec::new(); buckets.len()];
                    for (revision, timestamp) in revisions {
                        // rev-list applied the same bounds the buckets partition,
                        // so every revision lands in exactly one bucket.
                        if let Some(index) = bucket_index(buckets, timestamp) {
                            groups[index].push(revision);
                        }
                    }
                    groups
                },
            )
        }
        (Some(range), None) => {
            select_revisions_resolved(&repository.path, range, author.as_deref())
                .map(|revisions| vec![revisions])
        }
        (None, _) => select_revisions(
            &repository.path,
            &settings.range.start,
            &settings.range.end,
            author.as_deref(),
        )
        .map(|revisions| vec![revisions]),
    };
    let result = groups
        .map(|groups| Selection {
            repo: repository.path.clone(),
            author,
            groups,
        })
        .map_err(|error| Diagnostic {
            repo: repository.path.clone(),
            message: error.to_string(),
        });
    SelectionOutcome { result, advice }
}

fn default_jobs() -> usize {
    thread::available_parallelism()
        .map(usize::from)
        .unwrap_or(1)
        .min(8)
}

fn map_bounded_ordered<T, R, F>(items: &[T], jobs: usize, operation: F) -> Vec<R>
where
    T: Sync,
    R: Send,
    F: Fn(&T) -> R + Sync,
{
    if items.is_empty() {
        return Vec::new();
    }
    let worker_count = jobs.max(1).min(items.len());
    if worker_count == 1 {
        return items.iter().map(operation).collect();
    }

    let next = AtomicUsize::new(0);
    let (sender, receiver) = mpsc::sync_channel(worker_count);
    thread::scope(|scope| {
        for _ in 0..worker_count {
            let sender = sender.clone();
            let operation = &operation;
            let next = &next;
            scope.spawn(move || {
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(item) = items.get(index) else {
                        break;
                    };
                    if sender.send((index, operation(item))).is_err() {
                        break;
                    }
                }
            });
        }
        drop(sender);
        let mut ordered = (0..items.len()).map(|_| None).collect::<Vec<_>>();
        for (index, result) in receiver {
            ordered[index] = Some(result);
        }
        ordered
            .into_iter()
            .map(|result| result.expect("every worker sends one result"))
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Barrier;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::map_bounded_ordered;

    #[test]
    fn bounded_map_preserves_order_and_never_exceeds_its_limit() {
        let active = AtomicUsize::new(0);
        let maximum = AtomicUsize::new(0);
        let barrier = Barrier::new(2);
        let results = map_bounded_ordered(&[4, 3, 2, 1], 2, |value| {
            let now = active.fetch_add(1, Ordering::SeqCst) + 1;
            maximum.fetch_max(now, Ordering::SeqCst);
            barrier.wait();
            active.fetch_sub(1, Ordering::SeqCst);
            value * 2
        });
        assert_eq!(results, [8, 6, 4, 2]);
        assert_eq!(maximum.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn bounded_map_supports_serial_and_empty_work() {
        assert_eq!(
            map_bounded_ordered(&[1, 2, 3], 1, |value| value + 1),
            [2, 3, 4]
        );
        assert!(map_bounded_ordered::<i32, i32, _>(&[], 4, |value| *value).is_empty());
    }
}
