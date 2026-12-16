# git-reckon

![git-reckon: Commits and changed lines across many repositories. A hooded reckoner writes tallies of crosses and dashes into a vast ledger while hooded processions carry tablets out of many tunnels toward it, beneath twelve arched windows with only the last one lit.](docs/git-reckon.webp)

`git-reckon` reports commit and changed-line statistics across Git repositories.
It is a standalone Rust CLI. It does not require Python.
Git discovers the executable as a subcommand, so `git-reckon` and `git reckon` are equivalent.

The current directory is the default root. The binary contains no repository policy.
Paths, include rules, and exclusions come from CLI options or `.git-reckon.toml`.

## Example

Here is a fictional month across four repositories. The values match the scale and shape of real output.

```console
$ cd ~/code
$ git reckon --month 2026-08 --all-authors
Git activity
╭───────────────┬─────────┬───────┬────────────┬───────────┬───────────────╮
│ Project       │ Commits │ Files │ Insertions │ Deletions │ Changed lines │
├───────────────┼─────────┼───────┼────────────┼───────────┼───────────────┤
│ atlas-api     │      84 │   412 │    +18.42k │    -3,871 │        22.29k │
│ ember-web     │      63 │   355 │    +12.81k │    -2,944 │        15.75k │
│ quill-cli     │      27 │   148 │     +5,612 │    -1,105 │         6,717 │
│ signal-worker │      19 │    96 │     +3,404 │      -821 │         4,225 │
╰───────────────┴─────────┴───────┴────────────┴───────────┴───────────────╯
Range  2026-08-01 to 2026-09-01; all authors

Summary
  4 projects  ·  193 commits  ·  48.98k changed lines
  +40.24k insertions  ·  -8,741 deletions  ·  1,011 files
```

From a directory of repositories, one command produces the table and combined totals.
The same report is available as JSON, CSV, TSV, or stable line-oriented text.

## Install

Install from crates.io (Rust 1.87 or newer):

```console
cargo install git-reckon
git reckon --help
```

Or install the current checkout:

```console
just install
```

The install recipe removes the former Cargo-installed `gitstats` executable after a successful upgrade.

Run inside one repository:

```console
cd /path/to/project
git reckon
```

Run inside a directory of repositories:

```console
cd /path/to/projects
git reckon --all-authors
```

If the root is a repository, `git-reckon` selects that repository. Otherwise, it scans direct child directories.
Both `.git` files and `.git` directories identify repositories.

## Repository selection

Positional repository paths replace automatic discovery. Relative paths resolve below the selected root.

```console
git reckon --root /path/to/projects api web
git reckon --root /path/to/projects ~/work/external-repo
```

Nested repositories require explicit include globs. Include and exclusion options can repeat.

```console
git reckon --include 'teams/*' --include 'plugins/*' --exclude-repo 'archive/*'
```

Selection is sorted and deduplicated before Git runs. Exclusions match normalized paths and glob patterns.

## Configuration

`git-reckon` loads `.git-reckon.toml` only from the process working directory by default.
It falls back to `.gitstats.toml` to preserve existing local configurations.
Use `--config PATH` for another file. Use `--no-config` to disable configuration.

```toml
root = "."
repositories = []
include = ["teams/*", "plugins/*"]
exclude = ["archive/*"]
exclude_extensions = ["json", ".lock"]

month = "2026-09"
all_authors = true
show_all = false
format = "pretty"
jobs = 8
```

A configured relative root resolves from the configuration file directory.
CLI scalar values override configured scalar values. Repeatable CLI lists extend configured lists.
Unknown fields, invalid types, and conflicting author settings are errors.

Available scalar fields also include `start`, `end`, and `author`.
`author` and `all_authors` cannot both be active in one source.

## Dates and authors

`--month YYYY-MM` defaults to the current local month. It selects a half-open calendar range.
The range starts at the first day. It ends before the first day of the next month.

```console
git reckon --month 2026-09
git reckon --start '2 weeks ago' --end today
```

`--start` and `--end` independently replace month boundaries. Nonempty values use Git's date parser.

`--author PATTERN` applies one Git author pattern. `--all-authors` disables author filtering.
The default reads each repository's effective `user.email` value.
A missing email emits a warning and includes all authors for that repository.

## File filters and visibility

Extension exclusions remove matching file and line counts. They do not remove commits.
Matching is case-insensitive and supports compound suffixes.

```console
git reckon --exclude-extension json --exclude-extension generated.rs
```

Output hides repositories with zero selected commits by default. `--show-all` displays them.
Totals always include every successful repository. An active project has at least one file occurrence.

## Output

`auto` selects a table on a terminal and concise text through a pipe.
Explicit formats are `pretty`, `text`, `json`, `csv`, and `tsv`.

```console
git reckon --format pretty
git reckon --format text | sed -n '1,5p'
git reckon --format json | jq '.totals'
git reckon --format csv > monthly-stats.csv
git reckon --format tsv > monthly-stats.tsv
```

Text output uses escaped, tab-separated records named `RANGE`, `RESULT`, and `TOTAL`.
JSON uses a versioned object envelope. It includes results, totals, filters, errors, and advice.
CSV and TSV start with a standard header row.
They end with a synthetic `TOTAL` row when at least one repository succeeds.
This makes their output ready for parsers without removing a metadata comment first.

`--csv`, `--tsv`, and `--json` are visible aliases for their matching formats.

Repository failures go to stderr. Successful results still go to stdout.
Any repository failure returns status 1. Configuration and discovery errors return status 2.
Empty discovery is a successful report with zero totals.

## Parallel collection

Git work runs concurrently across repositories and large revision sets.
The default uses available parallelism, capped at eight workers.
Use `--jobs 1` for serial execution. Output order and totals remain deterministic for every job count.

## Monthly report workflow

Run the command from the repository collection root:

```console
git reckon --month 2026-09 --all-authors --format csv > stats-2026-09.csv
```

Put local nested paths and exclusions in that root's `.git-reckon.toml`.

### Several months in one run

`--by month` splits the selected range into local calendar months:

```console
git reckon --by month --start 2025-01-01 --end 2026-01-01 --all-authors --json
```

Each repository's history is read once for the whole span. Commits are grouped by committer
date at local midnight on the first of each month, the same bounds `--month` uses, so each
month matches a separate `--month` run. Months with no commits still appear, with zero totals.
A `--start` or `--end` that falls inside a month clips that month to the requested range.

- `pretty` prints one row per month, then the overall summary.
- `json` adds `"by": "month"` and a `months` array of `{ month, range, results, totals }`.
  The top-level `results` and `totals` still cover the whole range.
- `csv` and `tsv` add a leading `month` column. Each month ends with its own `TOTAL` row.
- `text` adds a `MONTH <label> <start> <end>` record per month. `RESULT` and `TOTAL` records
  carry the month as their first field, and a final `TOTAL all …` record covers the range.

`by = "month"` sets the same thing in `.git-reckon.toml`.
The executable needs no machine-specific source directory.

## Migration from `combined_range_stats.py`

The Rust tool retains revision, author, numstat, visibility, and total behavior.
CSV no longer includes the Python script's leading metadata comment.
It removes the fixed `/home/bob/src` root and the built-in nested repository list.
Configure those choices locally when they are still useful.

The Rust tool intentionally rejects `--cutoff`. That option worked around an old Maw timestamp bug.
Normal requested ranges now contain all valid commits, so the workaround must not alter totals.

See [the compatibility contract](docs/compatibility.md) and [parity evidence](docs/parity.md) for details.
