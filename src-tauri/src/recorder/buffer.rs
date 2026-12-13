//! The rolling buffer of 1-second segments.

use std::path::PathBuf;

/// One closed segment from an ffmpeg csv segment list.
#[derive(Debug, Clone, PartialEq)]
pub struct Segment {
    pub file: PathBuf,
    /// Seconds since the epoch E.
    pub start: f64,
    /// Seconds since the epoch E.
    pub end: f64,
}

/// Slack for summing float durations: 30 segments of `x.383333..y.383333` must count as 30 s.
const SUM_TOLERANCE: f64 = 1e-6;

/// Parses an ffmpeg `-segment_list_type csv` list (`name,start,end` per line, seconds
/// since E; research section 5). Lines that do not parse are skipped.
///
/// ffmpeg always writes `0.000000` as the start of each run's first line. Such a line
/// (start 0, and 0 is not after the previous end minus 2 s, or there is no previous line)
/// gets `start = end - 1.0`, clamped so it is not before the previous end (or 0), and
/// never after its own end (a wall clock that stepped back).
pub fn parse_segment_list(csv: &str) -> Vec<Segment> {
    let mut out: Vec<Segment> = Vec::new();
    for line in csv.lines() {
        let Some((file, mut start, end)) = parse_line(line) else {
            continue;
        };
        let prev_end = out.last().map(|s| s.end);
        let run_start = start == 0.0 && prev_end.is_none_or(|p| start <= p - 2.0);
        if run_start {
            start = (end - 1.0).max(prev_end.unwrap_or(0.0)).min(end);
        }
        out.push(Segment {
            file: PathBuf::from(file),
            start,
            end,
        });
    }
    out
}

fn parse_line(line: &str) -> Option<(&str, f64, f64)> {
    // Split from the right so a comma in a file name cannot shift the numbers.
    let mut parts = line.trim().rsplitn(3, ',');
    let end: f64 = parts.next()?.trim().parse().ok()?;
    let start: f64 = parts.next()?.trim().parse().ok()?;
    let file = parts.next()?.trim();
    let valid = !file.is_empty() && start.is_finite() && end.is_finite() && end >= start;
    valid.then_some((file, start, end))
}

fn duration(s: &Segment) -> f64 {
    s.end - s.start
}

/// The fewest trailing segments whose durations sum to at least `seconds`; all of them
/// if there is not enough; none for 0.
pub fn select_tail(segments: &[Segment], seconds: u32) -> &[Segment] {
    let want = f64::from(seconds) - SUM_TOLERANCE;
    if want <= 0.0 {
        return &segments[segments.len()..];
    }
    let mut total = 0.0;
    for (i, s) in segments.iter().enumerate().rev() {
        total += duration(s);
        if total >= want {
            return &segments[i..];
        }
    }
    segments
}

/// The segments (sorted by time) with `end > v0` and `start < v1`.
pub fn overlapping(segments: &[Segment], v0: f64, v1: f64) -> &[Segment] {
    let first = segments.iter().position(|s| s.end > v0 && s.start < v1);
    let last = segments.iter().rposition(|s| s.end > v0 && s.start < v1);
    match (first, last) {
        (Some(a), Some(b)) => &segments[a..=b],
        _ => &segments[..0],
    }
}

/// The leading segments not needed to cover the last `keep_seconds` (see [`select_tail`]).
pub fn expired(segments: &[Segment], keep_seconds: u32) -> &[Segment] {
    let kept = select_tail(segments, keep_seconds).len();
    &segments[..segments.len() - kept]
}

/// A concat-protocol input of the segments' file names (no folders), e.g.
/// `concat:v_000001.ts|v_000002.ts`. ffmpeg runs with the buffer folder as working directory.
pub fn concat_input(segments: &[Segment]) -> String {
    let names: Vec<String> = segments.iter().map(file_name).collect();
    format!("concat:{}", names.join("|"))
}

fn file_name(s: &Segment) -> String {
    s.file
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| s.file.to_string_lossy().into_owned())
}

/// One above the highest number in the file names (`v_000007.ts` -> 8); 0 when empty.
pub fn next_start_number(segments: &[Segment]) -> u64 {
    segments
        .iter()
        .filter_map(|s| {
            let stem = s.file.file_stem()?.to_str()?;
            stem.rsplit('_').next()?.parse::<u64>().ok()
        })
        .max()
        .map_or(0, |n| n + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seg(file: &str, start: f64, end: f64) -> Segment {
        Segment {
            file: PathBuf::from(file),
            start,
            end,
        }
    }

    /// `n` one-second segments `v_000001.ts` .. starting at 10 s.
    fn seconds(n: usize) -> Vec<Segment> {
        (0..n)
            .map(|i| {
                seg(
                    &format!("v_{:06}.ts", i + 1),
                    10.0 + i as f64,
                    11.0 + i as f64,
                )
            })
            .collect()
    }

    #[test]
    fn parse_skips_malformed_lines() {
        let csv = "v_000002.ts,2.383333,3.383333\r\n\
                   v_000003.ts,3.383333,4.383333\n\
                   garbage line\n\
                   v_000004.ts,4.383333,5.383333\n";
        let list = parse_segment_list(csv);
        assert_eq!(list.len(), 3);
        assert_eq!(list[0], seg("v_000002.ts", 2.383333, 3.383333));
        assert_eq!(list[2], seg("v_000004.ts", 4.383333, 5.383333));
    }

    #[test]
    fn parse_skips_unparsable_numbers_and_missing_fields() {
        let csv = "v_000001.ts,abc,2.0\nv_000002.ts,2.0\n,2.0,3.0\nv_000003.ts,3.0,4.0\n\n";
        let list = parse_segment_list(csv);
        assert_eq!(list, vec![seg("v_000003.ts", 3.0, 4.0)]);
    }

    #[test]
    fn parse_repairs_the_zero_start_of_the_first_line() {
        let list =
            parse_segment_list("v_000001.ts,0.000000,2.383333\nv_000002.ts,2.383333,3.383333\n");
        assert!((list[0].start - 1.383333).abs() < 1e-9);
        assert_eq!(list[1].start, 2.383333);
    }

    #[test]
    fn parse_repairs_the_zero_start_of_a_later_run() {
        let csv = "v_000001.ts,5.0,6.0\n\
                   v_000002.ts,6.0,6.5\n\
                   v_001000.ts,0.000000,10.25\n\
                   v_001001.ts,10.25,11.25\n";
        let list = parse_segment_list(csv);
        assert_eq!(list.len(), 4);
        assert!((list[2].start - 9.25).abs() < 1e-9);
        assert_eq!(list[2].end, 10.25);
    }

    #[test]
    fn parse_clamps_a_repaired_start_at_the_previous_end() {
        let csv = "v_000001.ts,5.0,6.0\nv_000002.ts,6.0,8.4\nv_001000.ts,0.000000,9.0\n";
        let list = parse_segment_list(csv);
        assert_eq!(list[2].start, 8.4);
    }

    #[test]
    fn parse_never_gives_a_repaired_start_after_its_end() {
        // The wall clock stepped back: the new run's first segment ends before the
        // previous one did.
        let csv = "v_000001.ts,5.0,6.0\nv_000002.ts,6.0,8.4\nv_001000.ts,0.000000,8.0\n";
        let list = parse_segment_list(csv);
        assert_eq!(list.len(), 3);
        assert!(list[2].start <= list[2].end, "{:?}", list[2]);
        assert_eq!(list[2].start, 8.0);
    }

    #[test]
    fn select_tail_takes_the_last_thirty_of_forty() {
        let all = seconds(40);
        let tail = select_tail(&all, 30);
        assert_eq!(tail.len(), 30);
        assert_eq!(tail[0].file, PathBuf::from("v_000011.ts"));
        assert_eq!(tail[29].file, PathBuf::from("v_000040.ts"));
    }

    #[test]
    fn select_tail_returns_all_when_not_enough() {
        let all = seconds(10);
        assert_eq!(select_tail(&all, 30).len(), 10);
    }

    #[test]
    fn select_tail_with_a_short_segment_still_covers_the_request() {
        let mut all = seconds(40);
        // The last segment is a 0.4 s partial one (ffmpeg stopped with `q`).
        all[39].end = all[39].start + 0.4;
        let tail = select_tail(&all, 30);
        let total: f64 = tail.iter().map(|s| s.end - s.start).sum();
        assert!(total >= 30.0 - 1e-9, "total {total}");
        assert_eq!(tail.len(), 31);
    }

    #[test]
    fn select_tail_of_zero_is_empty() {
        assert!(select_tail(&seconds(5), 0).is_empty());
    }

    #[test]
    fn overlapping_keeps_a_straddling_segment_and_drops_one_ending_at_v0() {
        let audio = vec![
            seg("a_000001.ts", 8.0, 9.0),
            seg("a_000002.ts", 9.0, 10.0),
            seg("a_000003.ts", 10.0, 11.003),
            seg("a_000004.ts", 11.003, 12.006),
            seg("a_000005.ts", 12.006, 13.009),
        ];
        let kept = overlapping(&audio, 10.5, 12.006);
        let names: Vec<_> = kept.iter().map(|s| s.file.to_str().unwrap()).collect();
        assert_eq!(names, ["a_000003.ts", "a_000004.ts"]);
        let kept = overlapping(&audio, 10.0, 10.5);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].file, PathBuf::from("a_000003.ts"));
    }

    #[test]
    fn overlapping_outside_the_buffer_is_empty() {
        let audio = seconds(3);
        assert!(overlapping(&audio, 100.0, 110.0).is_empty());
        assert!(overlapping(&audio, 0.0, 10.0).is_empty());
    }

    #[test]
    fn expired_with_keep_35_of_40_is_the_first_5() {
        let all = seconds(40);
        let old = expired(&all, 35);
        assert_eq!(old.len(), 5);
        assert_eq!(old[4].file, PathBuf::from("v_000005.ts"));
        assert!(expired(&all, 50).is_empty());
    }

    #[test]
    fn concat_input_uses_file_names_only() {
        let list = vec![
            seg(r"C:\buf\v_000001.ts", 0.0, 1.0),
            seg(r"C:\buf\v_000002.ts", 1.0, 2.0),
        ];
        assert_eq!(concat_input(&list), "concat:v_000001.ts|v_000002.ts");
    }

    #[test]
    fn next_start_number_is_one_above_the_highest() {
        assert_eq!(next_start_number(&[seg("v_000007.ts", 0.0, 1.0)]), 8);
        assert_eq!(
            next_start_number(&[seg("v_001000.ts", 0.0, 1.0), seg("v_000007.ts", 1.0, 2.0)]),
            1001
        );
        assert_eq!(
            next_start_number(&[seg(r"C:\buf\a_000041.ts", 0.0, 1.0)]),
            42
        );
        assert_eq!(next_start_number(&[]), 0);
    }
}
