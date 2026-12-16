use std::path::{Path, PathBuf};

use git_reckon::cli::DateRange;
use git_reckon::model::{AuthorMode, RepositoryStats, Totals};
use git_reckon::output::{
    Report, humanize, render_csv, render_json, render_pretty, render_pretty_styled, render_text,
    render_tsv,
};
use git_reckon::runner::{Diagnostic, RunOutcome};

fn results() -> Vec<RepositoryStats> {
    vec![
        RepositoryStats {
            repo: PathBuf::from("/work/alpha"),
            author: Some("person@example.com".to_owned()),
            commits: 2,
            files: 3,
            insertions: 12_345,
            deletions: 5,
        },
        RepositoryStats {
            repo: PathBuf::from("/work/zero"),
            author: None,
            commits: 0,
            files: 0,
            insertions: 0,
            deletions: 0,
        },
    ]
}

fn report<'a>(
    range: &'a DateRange,
    author: &'a AuthorMode,
    results: &'a [RepositoryStats],
) -> Report<'a> {
    Report {
        range,
        author_mode: author,
        excluded_repos: &[],
        excluded_extensions: &[],
        results,
        show_all: false,
        months: None,
    }
}

#[test]
fn pretty_output_hides_zero_commits_but_totals_include_every_result() {
    let range = DateRange {
        start: "2024-01-01".to_owned(),
        end: "2024-02-01".to_owned(),
    };
    let results = results();
    let excluded_repos = vec!["archive/*".to_owned()];
    let excluded_extensions = vec![".json".to_owned()];
    let mut report = report(&range, &AuthorMode::PerRepository, &results);
    report.excluded_repos = &excluded_repos;
    report.excluded_extensions = &excluded_extensions;
    let output = render_pretty(&report, Path::new("/work"));

    assert_eq!(
        output,
        "Git activity\n\
╭─────────┬─────────┬───────┬────────────┬───────────┬───────────────╮\n\
│ Project │ Commits │ Files │ Insertions │ Deletions │ Changed lines │\n\
├─────────┼─────────┼───────┼────────────┼───────────┼───────────────┤\n\
│ alpha   │       2 │     3 │    +12.35k │        -5 │        12.35k │\n\
╰─────────┴─────────┴───────┴────────────┴───────────┴───────────────╯\n\
Range  2024-01-01 to 2024-02-01; author=per-repo user.email; excluded=archive/*; excluded extensions=.json\n\
\n\
Summary\n\
\x20\x201 project  ·  2 commits  ·  12.35k changed lines\n\
\x20\x20+12.35k insertions  ·  -5 deletions  ·  3 files\n"
    );
    assert!(!output.contains("zero"));
}

#[test]
fn terminal_pretty_output_adds_color_without_changing_content() {
    let range = DateRange {
        start: "start".to_owned(),
        end: "end".to_owned(),
    };
    let results = results();
    let report = report(&range, &AuthorMode::All, &results);
    let plain = render_pretty_styled(&report, Path::new("/work"), false);
    let colored = render_pretty_styled(&report, Path::new("/work"), true);

    assert!(colored.contains("\x1b[1;36mGit activity\x1b[0m"));
    assert_eq!(strip_ansi(&colored), plain);
}

#[test]
fn pretty_columns_use_terminal_width_for_unicode_names() {
    let range = DateRange {
        start: "start".to_owned(),
        end: "end".to_owned(),
    };
    let mut results = results();
    results[0].repo = PathBuf::from("/work/项目");
    results[1].repo = PathBuf::from("/work/e\u{301}");
    let mut report = report(&range, &AuthorMode::All, &results);
    report.show_all = true;
    let output = render_pretty(&report, Path::new("/work"));
    let table_lines = output.lines().skip(1).take(6).collect::<Vec<_>>();

    let widths = table_lines
        .iter()
        .map(|line| unicode_width::UnicodeWidthStr::width(*line))
        .collect::<Vec<_>>();
    assert!(
        widths.windows(2).all(|pair| pair[0] == pair[1]),
        "{widths:?}"
    );
}

fn strip_ansi(value: &str) -> String {
    let mut output = String::new();
    let mut characters = value.chars();
    while let Some(character) = characters.next() {
        if character == '\x1b' {
            for character in characters.by_ref() {
                if character == 'm' {
                    break;
                }
            }
        } else {
            output.push(character);
        }
    }
    output
}

#[test]
fn pretty_show_all_and_author_modes_are_explicit() {
    let range = DateRange {
        start: "yesterday".to_owned(),
        end: "today".to_owned(),
    };
    let results = results();
    let mut all_report = report(&range, &AuthorMode::All, &results);
    all_report.show_all = true;
    let output = render_pretty(&all_report, Path::new("/work"));
    assert!(output.contains("zero"));
    assert!(output.contains("; all authors"));

    let output = render_pretty(
        &report(&range, &AuthorMode::Pattern("a@b".to_owned()), &results),
        Path::new("/work"),
    );
    assert!(output.contains("; author=a@b"));
}

#[test]
fn csv_uses_absolute_paths_escaping_and_a_synthetic_total() {
    let range = DateRange {
        start: "2024-01-01".to_owned(),
        end: "2024-02-01".to_owned(),
    };
    let mut results = results();
    results[0].repo = PathBuf::from("name,with\"quote");
    let excluded_repos = vec!["archive/*".to_owned()];
    let excluded_extensions = vec![".json".to_owned()];
    let mut report = report(&range, &AuthorMode::All, &results);
    report.excluded_repos = &excluded_repos;
    report.excluded_extensions = &excluded_extensions;
    let output = render_csv(&report, Path::new("/work"));

    // The relative repo is joined onto the root with the platform separator.
    let sep = std::path::MAIN_SEPARATOR;
    assert_eq!(
        output,
        format!(
            "repo,commits,files,insertions,deletions,changed_lines\n\
\"/work{sep}name,with\"\"quote\",2,3,12345,5,12350\n\
TOTAL (1 project with changes),2,3,12345,5,12350\n"
        )
    );
    assert!(!output.starts_with('#'));
}

#[test]
fn tsv_uses_tabs_and_quotes_only_fields_that_need_it() {
    let range = DateRange {
        start: "2024-01-01".to_owned(),
        end: "2024-02-01".to_owned(),
    };
    let mut results = results();
    results[0].repo = PathBuf::from("name\twith\"quote");
    let output = render_tsv(
        &report(&range, &AuthorMode::All, &results),
        Path::new("/work"),
    );

    let sep = std::path::MAIN_SEPARATOR;
    assert_eq!(
        output,
        format!(
            "repo\tcommits\tfiles\tinsertions\tdeletions\tchanged_lines\n\
\"/work{sep}name\twith\"\"quote\"\t2\t3\t12345\t5\t12350\n\
TOTAL (1 project with changes)\t2\t3\t12345\t5\t12350\n"
        )
    );
}

#[test]
fn empty_results_have_headers_without_a_total() {
    let range = DateRange {
        start: "start".to_owned(),
        end: "end".to_owned(),
    };
    let report = report(&range, &AuthorMode::All, &[]);
    assert!(!render_pretty(&report, Path::new("/")).contains("Total"));
    assert!(!render_csv(&report, Path::new("/")).contains("TOTAL"));
    assert!(!render_tsv(&report, Path::new("/")).contains("TOTAL"));
}

#[test]
fn humanization_matches_python_thresholds_and_pluralization_inputs() {
    assert_eq!(humanize(999), "999");
    assert_eq!(humanize(9_999), "9,999");
    assert_eq!(humanize(10_000), "10k");
    assert_eq!(humanize(12_345), "12.35k");
    assert_eq!(humanize(1_000_000), "1M");
    assert_eq!(humanize(1_250_000), "1.25M");
}

#[test]
fn text_output_is_line_safe_and_keeps_totals_for_hidden_rows() {
    let range = DateRange {
        start: "start\tvalue".to_owned(),
        end: "end\nvalue".to_owned(),
    };
    let mut results = results();
    results[0].repo = PathBuf::from("repo\nname");
    let output = render_text(&report(&range, &AuthorMode::All, &results));
    assert_eq!(
        output,
        "RANGE\tstart\\tvalue\tend\\nvalue\n\
RESULT\trepo\\nname\tperson@example.com\t2\t3\t12345\t5\t12350\n\
TOTAL\t1\t2\t3\t12345\t5\t12350\n"
    );
}

#[test]
fn json_has_a_stable_envelope_with_errors_advice_and_derived_totals() {
    let range = DateRange {
        start: "2024-01-01".to_owned(),
        end: "2024-02-01".to_owned(),
    };
    let results = results();
    let outcome = RunOutcome {
        totals: Totals::from_results(&results),
        results,
        errors: vec![Diagnostic {
            repo: PathBuf::from("bad"),
            message: "failed".to_owned(),
        }],
        advice: vec![Diagnostic {
            repo: PathBuf::from("warn"),
            message: "advice".to_owned(),
        }],
        months: None,
    };
    let output = render_json(
        &range,
        &AuthorMode::Pattern("person@example.com".to_owned()),
        &[],
        &[],
        false,
        &outcome,
    )
    .unwrap();
    let value: serde_json::Value = serde_json::from_str(&output).unwrap();

    assert_eq!(value["schema_version"], 1);
    assert_eq!(value["range"]["start"], "2024-01-01");
    assert_eq!(value["author_mode"]["mode"], "pattern");
    assert_eq!(value["author_mode"]["pattern"], "person@example.com");
    assert_eq!(value["results"].as_array().unwrap().len(), 1);
    assert_eq!(value["results"][0]["changed_lines"], 12_350);
    assert_eq!(value["totals"]["active_projects"], 1);
    assert_eq!(value["errors"][0]["repo"], "bad");
    assert_eq!(value["advice"][0]["message"], "advice");
}
