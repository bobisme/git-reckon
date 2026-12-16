use std::io::{self, IsTerminal, Write};
use std::process::ExitCode;

use clap::Parser;
use git_reckon::cli::{Cli, OutputFormat};
use git_reckon::config::load_settings;
use git_reckon::output::{
    Report, render_csv, render_json, render_pretty_styled, render_text, render_tsv,
};
use git_reckon::runner::{Diagnostic, collect};

fn main() -> ExitCode {
    let cli = Cli::parse();
    let current_dir = match std::env::current_dir() {
        Ok(path) => path,
        Err(error) => {
            eprintln!("error: cannot determine the current directory: {error}");
            return ExitCode::from(2);
        }
    };
    let settings = match load_settings(&cli, &current_dir, chrono::Local::now().date_naive()) {
        Ok(settings) => settings,
        Err(error) => {
            eprintln!("error: {error}");
            return ExitCode::from(2);
        }
    };
    let outcome = match collect(&settings) {
        Ok(outcome) => outcome,
        Err(error) => {
            eprintln!("error: {error}");
            return ExitCode::from(2);
        }
    };
    for diagnostic in &outcome.advice {
        eprintln!(
            "WARN|{}|{}",
            diagnostic_repo(diagnostic),
            diagnostic_message(diagnostic)
        );
    }
    for diagnostic in &outcome.errors {
        eprintln!(
            "ERROR|{}|{}",
            diagnostic_repo(diagnostic),
            diagnostic_message(diagnostic)
        );
    }

    let report = Report {
        range: &settings.range,
        author_mode: &settings.author_mode,
        excluded_repos: &settings.excluded_repos,
        excluded_extensions: &settings.excluded_extensions,
        results: &outcome.results,
        show_all: settings.show_all,
        months: outcome.months.as_deref(),
    };
    let format = match settings.output_format {
        OutputFormat::Auto if io::stdout().is_terminal() => OutputFormat::Pretty,
        OutputFormat::Auto => OutputFormat::Text,
        format => format,
    };
    let rendered = match format {
        OutputFormat::Pretty => {
            render_pretty_styled(&report, &current_dir, io::stdout().is_terminal())
        }
        OutputFormat::Csv => render_csv(&report, &current_dir),
        OutputFormat::Tsv => render_tsv(&report, &current_dir),
        OutputFormat::Text => render_text(&report),
        OutputFormat::Json => match render_json(
            &settings.range,
            &settings.author_mode,
            &settings.excluded_repos,
            &settings.excluded_extensions,
            settings.show_all,
            &outcome,
        ) {
            Ok(rendered) => rendered,
            Err(error) => {
                eprintln!("error: cannot serialize JSON output: {error}");
                return ExitCode::from(2);
            }
        },
        OutputFormat::Auto => unreachable!("automatic output was resolved"),
    };
    if let Err(error) = io::stdout().lock().write_all(rendered.as_bytes()) {
        if error.kind() == io::ErrorKind::BrokenPipe {
            return if outcome.failed() {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            };
        }
        eprintln!("error: cannot write output: {error}");
        return ExitCode::from(2);
    }
    if outcome.failed() {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn diagnostic_repo(diagnostic: &Diagnostic) -> String {
    diagnostic
        .repo
        .to_string_lossy()
        .replace(['|', '\n', '\r'], "?")
}

fn diagnostic_message(diagnostic: &Diagnostic) -> String {
    diagnostic.message.replace(['|', '\n', '\r'], " ")
}
