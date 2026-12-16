# Compatibility contract

`git-reckon` retains the useful statistics behavior of
`combined_range_stats.py`. It does not retain assumptions that belong to one
machine or workarounds for repaired tools.

## Intentional differences

- The process working directory is the default repository root.
- The executable contains no repository paths, include patterns, or exclusions.
- Repository policy comes from CLI arguments or `.git-reckon.toml`.
- There is no `--cutoff` option. That option compensated for an old Maw bug
  which gave current commits an epoch date.
- The Rust CLI adds stable text, JSON, and TSV formats. CSV remains available.
- CSV starts with its field header. It omits the Python script's metadata comment.

## Date selection

- `--month YYYY-MM` defaults to the current local calendar month.
- The month produces an inclusive first-day start and an exclusive first-day
  boundary for the next month.
- `--start` and `--end` independently replace their month-derived boundary.
- Start and end values remain Git date expressions.
- Non-empty expressions use Git's permissive parser without a narrower
  application-specific grammar.
- A value without a clock is completed with `00:00:00`.
- Selection uses commits reachable from `HEAD` through
  `git rev-list --since-as-filter=<start> --before=<end> HEAD`.
- Commits outside the requested range never enter the result.
- Git's inclusive `--before` behavior is adjusted so adjacent ranges cannot
  count an exact end-boundary commit twice.
- `--by month` is a Rust addition. It selects the whole range once, then
  groups commits by committer timestamp into local calendar months, clipped to
  the range. Each month equals a separate `--month` run in the same time zone.

## Author selection

- `--author` supplies the Git author pattern for every repository.
- `--all-authors` disables author filtering.
- Otherwise, each repository uses its effective `git config user.email`.
- A repository without an effective email emits a warning and uses all authors.
- Explicit, conflicting author modes are rejected instead of silently choosing
  one.

## Repository selection

- The runtime root defaults to the process working directory.
- An explicit root may come from the CLI or `.git-reckon.toml`.
- When the root is a Git repository, default discovery selects that repository.
- Otherwise, default discovery selects direct child Git repositories.
- Nested repositories require explicit CLI or configuration include patterns.
- Explicit repository arguments replace default discovery.
- Repository paths, patterns, and exclusions are normalized against the runtime
  root, sorted, and deduplicated before Git commands run.
- A `.git` file or directory identifies a worktree.

## Statistics

- `commits` is the number of selected revision object IDs.
- Git produces file statistics with
  `git show --pretty=tformat: --numstat --stdin`.
- `files` counts valid numstat rows across commits. It is a changed-file
  occurrence count, not a unique-path count.
- Numeric numstat columns contribute to insertions and deletions.
- A binary row contributes one file occurrence and zero changed lines.
- `changed_lines` is insertions plus deletions.
- Combined totals sum all successful repository results.
- An active project has at least one file occurrence.

## Filters, visibility, and failures

- Repository exclusions run before Git processing.
- Extension exclusions are case-insensitive negative Git pathspecs.
- Extension exclusions preserve commit counts and remove matching file and line
  contributions.
- Normal output hides repositories with zero commits. `--show-all` includes
  them.
- Totals include hidden successful repositories.
- One repository failure does not discard successful repository results.
- Diagnostics go to stderr. Any repository failure makes the process exit
  nonzero after it prints partial results.

## Configuration precedence

- Missing `.git-reckon.toml` in the working directory is not an error.
- Legacy `.gitstats.toml` remains a fallback when the renamed file is absent.
- `--config` selects an explicit file. `--no-config` disables loading.
- CLI scalar values override configured scalar values.
- Repeatable CLI include and exclude lists extend configured lists.
- Unknown TOML fields and invalid values are errors.
