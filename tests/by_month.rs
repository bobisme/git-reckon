mod support;

use std::path::Path;
use std::process::{Command, Output};

use serde_json::Value;
use support::GitFixture;

fn fixture(commits: &[(&str, &str, &str)]) -> GitFixture {
    let fixture = GitFixture::new();
    for (path, contents, timestamp) in commits {
        fixture.commit_file(
            path,
            contents.as_bytes(),
            timestamp,
            "Fixture User",
            "fixture@example.com",
            "fixture commit",
        );
    }
    fixture
}

fn run(tz: &str, repos: &[&Path], args: &[&str]) -> Output {
    let output = Command::new(env!("CARGO_BIN_EXE_git-reckon"))
        .args(["--no-config", "--all-authors"])
        .args(args)
        .args(repos)
        .env("TZ", tz)
        .output()
        .unwrap();
    assert!(
        output.status.code().is_some_and(|code| code <= 1),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

fn json(tz: &str, repos: &[&Path], args: &[&str]) -> Value {
    let output = run(tz, repos, &[args, &["--json"]].concat());
    serde_json::from_slice(&output.stdout).unwrap()
}

fn quarter_fixture() -> GitFixture {
    fixture(&[
        ("before.txt", "x\n", "2023-12-31T23:59:59+00:00"),
        ("a.txt", "1\n2\n", "2024-01-10T12:00:00+00:00"),
        ("b.txt", "1\n", "2024-01-20T12:00:00+00:00"),
        ("c.txt", "1\n2\n3\n", "2024-03-01T00:00:00+00:00"),
        ("after.txt", "x\n", "2024-04-01T00:00:00+00:00"),
    ])
}

#[test]
fn json_lists_every_month_including_empty_ones() {
    let fixture = quarter_fixture();
    let value = json(
        "UTC",
        &[fixture.path()],
        &[
            "--by",
            "month",
            "--start",
            "2024-01-01",
            "--end",
            "2024-04-01",
        ],
    );

    assert_eq!(value["schema_version"], 1);
    assert_eq!(value["by"], "month");
    let months = value["months"].as_array().unwrap();
    let labels = months
        .iter()
        .map(|m| m["month"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(labels, ["2024-01", "2024-02", "2024-03"]);
    let commits = months
        .iter()
        .map(|m| m["totals"]["commits"].as_u64().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(commits, [2, 0, 1]);
    assert_eq!(months[0]["totals"]["insertions"], 3);
    assert_eq!(months[1]["results"].as_array().unwrap().len(), 0);
    assert_eq!(months[1]["totals"]["changed_lines"], 0);
    assert_eq!(months[1]["range"]["start"], "2024-02-01");
    assert_eq!(months[1]["range"]["end"], "2024-03-01");
    assert_eq!(months[2]["totals"]["insertions"], 3);

    // The top level still covers the whole range.
    assert_eq!(value["totals"]["commits"], 3);
    assert_eq!(value["totals"]["insertions"], 6);
    assert_eq!(value["results"][0]["commits"], 3);
}

#[test]
fn months_match_separate_month_runs_in_the_local_time_zone() {
    // 02:00 UTC on Feb 1 is still January in New York.
    let fixture = fixture(&[
        ("a.txt", "1\n", "2024-01-31T12:00:00+00:00"),
        ("b.txt", "1\n2\n", "2024-02-01T02:00:00+00:00"),
        ("c.txt", "1\n2\n3\n", "2024-02-01T06:00:00+00:00"),
        ("d.txt", "1\n2\n3\n4\n", "2024-03-01T04:59:59+00:00"),
        ("e.txt", "1\n2\n3\n4\n5\n", "2024-03-01T05:00:00+00:00"),
    ]);
    for tz in ["UTC", "America/New_York", "Asia/Kolkata"] {
        let grouped = json(
            tz,
            &[fixture.path()],
            &[
                "--by",
                "month",
                "--start",
                "2024-01-01",
                "--end",
                "2024-04-01",
            ],
        );
        let months = grouped["months"].as_array().unwrap();
        assert_eq!(months.len(), 3, "{tz}");
        for month in months {
            let label = month["month"].as_str().unwrap();
            let single = json(tz, &[fixture.path()], &["--month", label]);
            assert_eq!(month["totals"], single["totals"], "{tz} {label}");
            assert_eq!(month["results"], single["results"], "{tz} {label}");
        }
    }
    let new_york = json(
        "America/New_York",
        &[fixture.path()],
        &[
            "--by",
            "month",
            "--start",
            "2024-01-01",
            "--end",
            "2024-04-01",
        ],
    );
    let commits = new_york["months"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["totals"]["commits"].as_u64().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(commits, [2, 2, 1]);
}

#[test]
fn partial_edge_months_are_clipped_to_the_requested_range() {
    let fixture = quarter_fixture();
    let value = json(
        "UTC",
        &[fixture.path()],
        &[
            "--by",
            "month",
            "--start",
            "2024-01-15",
            "--end",
            "2024-03-02",
        ],
    );
    let months = value["months"].as_array().unwrap();
    assert_eq!(months[0]["range"]["start"], "2024-01-15");
    assert_eq!(months[0]["range"]["end"], "2024-02-01");
    assert_eq!(months[0]["totals"]["commits"], 1);
    assert_eq!(months[2]["range"]["start"], "2024-03-01");
    assert_eq!(months[2]["range"]["end"], "2024-03-02");
    assert_eq!(value["totals"]["commits"], 2);
}

#[test]
fn csv_adds_a_month_column_and_a_total_row_per_month() {
    let fixture = quarter_fixture();
    let output = run(
        "UTC",
        &[fixture.path()],
        &[
            "--by",
            "month",
            "--start",
            "2024-01-01",
            "--end",
            "2024-03-01",
            "--csv",
        ],
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let repo = dunce::canonicalize(fixture.path()).unwrap();
    let repo = repo.to_string_lossy();
    assert_eq!(
        stdout,
        format!(
            "month,repo,commits,files,insertions,deletions,changed_lines\n\
2024-01,{repo},2,2,3,0,3\n\
2024-01,TOTAL (1 project with changes),2,2,3,0,3\n\
2024-02,TOTAL (0 projects with changes),0,0,0,0,0\n"
        )
    );
}

#[test]
fn text_labels_result_and_total_lines_with_their_month() {
    let fixture = quarter_fixture();
    let output = run(
        "UTC",
        &[fixture.path()],
        &[
            "--by",
            "month",
            "--start",
            "2024-01-01",
            "--end",
            "2024-03-01",
            "--format",
            "text",
        ],
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let lines = stdout.lines().collect::<Vec<_>>();
    assert_eq!(lines[0], "RANGE\t2024-01-01\t2024-03-01");
    assert_eq!(lines[1], "MONTH\t2024-01\t2024-01-01\t2024-02-01");
    assert!(lines[2].starts_with("RESULT\t2024-01\t"), "{}", lines[2]);
    assert_eq!(lines[3], "TOTAL\t2024-01\t1\t2\t2\t3\t0\t3");
    assert_eq!(lines[4], "MONTH\t2024-02\t2024-02-01\t2024-03-01");
    assert_eq!(lines[5], "TOTAL\t2024-02\t0\t0\t0\t0\t0\t0");
    assert_eq!(lines[6], "TOTAL\tall\t1\t2\t2\t3\t0\t3");
    assert_eq!(lines.len(), 7);
}

#[test]
fn pretty_shows_one_row_per_month() {
    let fixture = quarter_fixture();
    let output = run(
        "UTC",
        &[fixture.path()],
        &[
            "--by",
            "month",
            "--start",
            "2024-01-01",
            "--end",
            "2024-04-01",
            "--format",
            "pretty",
        ],
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.starts_with("Git activity by month\n"), "{stdout}");
    for month in ["2024-01", "2024-02", "2024-03"] {
        assert!(stdout.contains(&format!("│ {month} │")), "{stdout}");
    }
    assert!(
        stdout.contains("Range  2024-01-01 to 2024-04-01 by month"),
        "{stdout}"
    );
    assert!(stdout.contains("3 commits"), "{stdout}");
}

#[test]
fn a_failing_repository_is_dropped_from_every_month() {
    let fixture = quarter_fixture();
    let missing = fixture.path().with_file_name("missing");
    let output = run(
        "UTC",
        &[&missing, fixture.path()],
        &[
            "--by",
            "month",
            "--start",
            "2024-01-01",
            "--end",
            "2024-04-01",
            "--json",
        ],
    );
    assert_eq!(output.status.code(), Some(1));
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["errors"].as_array().unwrap().len(), 1);
    assert_eq!(value["months"][0]["results"].as_array().unwrap().len(), 1);
    assert_eq!(value["totals"]["commits"], 3);
}

#[test]
fn an_unresolvable_range_is_a_usage_error() {
    let fixture = quarter_fixture();
    let output = Command::new(env!("CARGO_BIN_EXE_git-reckon"))
        .args(["--no-config", "--all-authors", "--by", "month"])
        .args(["--start", "2024-03-01", "--end", "2024-01-01"])
        .arg(fixture.path())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("range start must be earlier"), "{stderr}");
}

#[test]
fn config_can_set_by_month() {
    let fixture = quarter_fixture();
    let config = fixture.path().with_file_name("reckon.toml");
    std::fs::write(
        &config,
        "by = \"month\"\nstart = \"2024-01-01\"\nend = \"2024-03-01\"\n",
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_git-reckon"))
        .args([
            "--config",
            config.to_str().unwrap(),
            "--all-authors",
            "--json",
        ])
        .arg(fixture.path())
        .env("TZ", "UTC")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["months"].as_array().unwrap().len(), 2);
}
