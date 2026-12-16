//! Split a resolved date range into local-time calendar months for `--by month`.

use chrono::{Datelike, Local, LocalResult, NaiveDate, TimeZone};

use crate::cli::DateRange;

/// The most months one run may span (100 years).
pub const MAX_MONTHS: usize = 1200;

/// One calendar month of a grouped run, clipped to the requested range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonthBucket {
    /// `YYYY-MM`.
    pub label: String,
    /// The bucket's bounds as date expressions: the requested start or end at the
    /// edges of the range, `YYYY-MM-01` inside it.
    pub range: DateRange,
    /// Inclusive start, Unix seconds.
    pub start: i64,
    /// Exclusive end, Unix seconds.
    pub end: i64,
}

/// Split `[start, end)` into the local calendar months it touches.
///
/// Month boundaries are local midnight on the first of each month, matching the
/// bounds `--month YYYY-MM` resolves to. The first and last buckets are clipped to
/// the requested range, so the buckets partition it exactly.
pub fn month_buckets(range: &DateRange, start: i64, end: i64) -> Result<Vec<MonthBucket>, String> {
    if start >= end {
        return Err("range start must be earlier than range end".to_owned());
    }
    let (mut year, mut month) = local_year_month(start)?;
    let last = local_year_month(end - 1)?;
    let mut buckets = Vec::new();
    loop {
        if buckets.len() == MAX_MONTHS {
            return Err(format!(
                "--by month supports at most {MAX_MONTHS} months; narrow --start/--end"
            ));
        }
        let (next_year, next_month) = next_month(year, month);
        let month_start = month_start_timestamp(year, month)?;
        let month_end = month_start_timestamp(next_year, next_month)?;
        let bucket_start = start.max(month_start);
        let bucket_end = end.min(month_end);
        if bucket_start < bucket_end {
            buckets.push(MonthBucket {
                label: format!("{year:04}-{month:02}"),
                range: DateRange {
                    start: if month_start <= start {
                        range.start.clone()
                    } else {
                        format!("{year:04}-{month:02}-01")
                    },
                    end: if month_end >= end {
                        range.end.clone()
                    } else {
                        format!("{next_year:04}-{next_month:02}-01")
                    },
                },
                start: bucket_start,
                end: bucket_end,
            });
        }
        if (year, month) == last {
            return Ok(buckets);
        }
        (year, month) = (next_year, next_month);
    }
}

/// Index of the bucket containing `timestamp`, if any.
pub fn bucket_index(buckets: &[MonthBucket], timestamp: i64) -> Option<usize> {
    let index = buckets.partition_point(|bucket| bucket.end <= timestamp);
    buckets
        .get(index)
        .filter(|bucket| bucket.start <= timestamp)
        .map(|_| index)
}

fn next_month(year: i32, month: u32) -> (i32, u32) {
    if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    }
}

fn local_year_month(timestamp: i64) -> Result<(i32, u32), String> {
    let date = Local
        .timestamp_opt(timestamp, 0)
        .single()
        .ok_or_else(|| format!("timestamp {timestamp} is outside the supported range"))?
        .date_naive();
    Ok((date.year(), date.month()))
}

fn month_start_timestamp(year: i32, month: u32) -> Result<i64, String> {
    let date = NaiveDate::from_ymd_opt(year, month, 1)
        .ok_or_else(|| format!("{year:04}-{month:02} is outside the supported range"))?;
    // Midnight can fall in a daylight-saving gap; use the first valid local time
    // after it, as mktime-style parsers do.
    for hour in 0..24 {
        let naive = date.and_hms_opt(hour, 0, 0).expect("valid hour");
        match Local.from_local_datetime(&naive) {
            LocalResult::Single(time) => return Ok(time.timestamp()),
            LocalResult::Ambiguous(earliest, _) => return Ok(earliest.timestamp()),
            LocalResult::None => {}
        }
    }
    Err(format!("{year:04}-{month:02}-01 has no valid local time"))
}

#[cfg(test)]
mod tests {
    use super::{bucket_index, month_buckets, month_start_timestamp};
    use crate::cli::DateRange;

    fn range(start: &str, end: &str) -> DateRange {
        DateRange {
            start: start.to_owned(),
            end: end.to_owned(),
        }
    }

    #[test]
    fn whole_months_use_first_of_month_bounds() {
        let start = month_start_timestamp(2024, 11).unwrap();
        let end = month_start_timestamp(2025, 2).unwrap();
        let buckets = month_buckets(&range("2024-11-01", "2025-02-01"), start, end).unwrap();
        let labels = buckets.iter().map(|b| b.label.as_str()).collect::<Vec<_>>();
        assert_eq!(labels, ["2024-11", "2024-12", "2025-01"]);
        assert_eq!(buckets[0].range, range("2024-11-01", "2024-12-01"));
        assert_eq!(buckets[1].range, range("2024-12-01", "2025-01-01"));
        assert_eq!(buckets[2].range, range("2025-01-01", "2025-02-01"));
        assert_eq!(buckets[0].start, start);
        assert_eq!(buckets[2].end, end);
        for pair in buckets.windows(2) {
            assert_eq!(pair[0].end, pair[1].start);
        }
    }

    #[test]
    fn partial_edges_keep_the_requested_expressions() {
        let start = month_start_timestamp(2024, 1).unwrap() + 14 * 86_400;
        let end = month_start_timestamp(2024, 3).unwrap() + 86_400;
        let buckets = month_buckets(&range("jan 15", "mar 2"), start, end).unwrap();
        let labels = buckets.iter().map(|b| b.label.as_str()).collect::<Vec<_>>();
        assert_eq!(labels, ["2024-01", "2024-02", "2024-03"]);
        assert_eq!(buckets[0].range, range("jan 15", "2024-02-01"));
        assert_eq!(buckets[2].range, range("2024-03-01", "mar 2"));
        assert_eq!(buckets[0].start, start);
        assert_eq!(buckets[2].end, end);
    }

    #[test]
    fn locates_timestamps_in_half_open_buckets() {
        let start = month_start_timestamp(2024, 1).unwrap();
        let end = month_start_timestamp(2024, 3).unwrap();
        let buckets = month_buckets(&range("2024-01-01", "2024-03-01"), start, end).unwrap();
        assert_eq!(bucket_index(&buckets, start - 1), None);
        assert_eq!(bucket_index(&buckets, start), Some(0));
        assert_eq!(bucket_index(&buckets, buckets[1].start - 1), Some(0));
        assert_eq!(bucket_index(&buckets, buckets[1].start), Some(1));
        assert_eq!(bucket_index(&buckets, end - 1), Some(1));
        assert_eq!(bucket_index(&buckets, end), None);
    }

    #[test]
    fn rejects_empty_and_oversized_spans() {
        let start = month_start_timestamp(2024, 1).unwrap();
        assert!(month_buckets(&range("a", "b"), start, start).is_err());
        let far = month_start_timestamp(2200, 1).unwrap();
        let error = month_buckets(&range("a", "b"), start, far).unwrap_err();
        assert!(error.contains("at most"), "{error}");
    }
}
