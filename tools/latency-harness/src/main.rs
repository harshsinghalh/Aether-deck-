#![forbid(unsafe_code, unsafe_op_in_unsafe_fn)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Offline evaluator for pre-aligned monotonic device traces. No payloads or secrets.
use std::{
    env,
    io::{self, BufRead, Read},
    process::ExitCode,
};

const KINDS: [&str; 7] = ["lan", "usb", "touch", "av", "pacing", "idle", "failover"];
const MAX_SAMPLES: usize = 2_000_000;
const MAX_LINE: u64 = 256;
type Checked<T> = Result<T, &'static str>;

/// Nearest rank, one-based, with no interpolation between observations.
fn percentile(sorted: &[u64], p: usize) -> Checked<u64> {
    if !(1..=100).contains(&p) {
        return Err("percentile must be in 1..=100");
    }
    let rank = sorted
        .len()
        .checked_mul(p)
        .ok_or("sample count overflow")?
        .div_ceil(100);
    sorted
        .get(rank.checked_sub(1).ok_or("no samples")?)
        .copied()
        .ok_or("missing rank")
}

#[derive(Default)]
struct Series {
    first: u64,
    previous: Option<u64>,
    previous_end: Option<u64>,
    values: Vec<u64>,
}

impl Series {
    fn add(&mut self, time: u64, value: u64) -> Checked<()> {
        if self.values.len() == MAX_SAMPLES {
            return Err("sample limit exceeded");
        }
        if let Some(last) = self.previous {
            if time <= last {
                return Err("timestamps must strictly increase within each series");
            }
        } else {
            self.first = time;
        }
        self.previous = Some(time);
        self.values.push(value);
        Ok(())
    }

    fn interval(&mut self, start: u64, end: u64) -> Checked<()> {
        if self.previous_end.is_some_and(|last| end < last) {
            return Err("completion time went backwards");
        }
        self.add(
            start,
            end.checked_sub(start)
                .ok_or("negative interval, check clock alignment")?,
        )?;
        self.previous_end = Some(end);
        Ok(())
    }

    fn duration(&self) -> Checked<u64> {
        Ok(self.previous.ok_or("missing observations")? - self.first)
    }

    fn video(&mut self, limit: u64) -> Checked<Report> {
        if self.values.len() < 120 {
            return Err("need 120 video samples");
        }
        // The capture timestamps must support a 120 Hz run, regardless of the mode label.
        let elapsed = u128::from(self.duration()?) * 120;
        let expected = (self.values.len() as u128 - 1) * 1_000_000;
        if elapsed.abs_diff(expected) > expected / 100 {
            return Err("mean capture cadence outside 120 Hz +/-1%");
        }
        self.latency(95, limit)
    }
    fn latency(&mut self, p: usize, limit: u64) -> Checked<Report> {
        if self.values.len() < 100 {
            return Err("need 100 samples for timing distribution");
        }
        let mut jitter: Vec<_> = self
            .values
            .windows(2)
            .map(|pair| pair[0].abs_diff(pair[1]))
            .collect();
        jitter.sort_unstable();
        self.values.sort_unstable();
        let observed = percentile(&self.values, p)?;
        let note = format!(
            "n={} p{p}_us={observed} p95_change_us={} max_us={}",
            self.values.len(),
            percentile(&jitter, 95)?,
            percentile(&self.values, 100)?
        );
        Ok((observed <= limit, note))
    }
}

type Report = (bool, String);

#[derive(Default)]
struct Run {
    lan: Series,
    usb: Series,
    touch: Series,
    av: Series,
    pacing: Series,
    idle: Series,
    failover: Series,
    recomposed: bool,
    peak_cpu_ppm: u64,
    directions: u8,
    reset: bool,
}

impl Run {
    fn push(&mut self, key: &str, fields: &[u64]) -> Checked<()> {
        match (key, fields) {
            ("lan", [start, end, 1920, 1080, 120]) => self.lan.interval(*start, *end),
            ("usb", [start, end, 1920, 1080, 120]) => self.usb.interval(*start, *end),
            ("touch", [start, end, 10]) => self.touch.interval(*start, *end),
            ("av", [time, audio, video]) => {
                if self
                    .av
                    .previous
                    .is_some_and(|last| time.saturating_sub(last) > 1_000_000)
                {
                    return Err("A/V observation gap over one second");
                }
                self.av.add(*time, audio.abs_diff(*video))
            }
            ("pacing", [time, ns, layer1, layer2, 120]) if *ns > 0 => {
                self.recomposed |= *layer1 != 0 || *layer2 != 0;
                self.pacing.add(*time, *ns)
            }
            ("idle", [time, bytes, ppm]) if *bytes > 0 && *ppm <= 1_000_000 => {
                self.peak_cpu_ppm = self.peak_cpu_ppm.max(*ppm);
                self.idle.add(*time, *bytes)
            }
            ("failover", [start, end, direction @ 0..=1, resets]) => {
                if self.failover.previous_end.is_some_and(|last| *start < last) {
                    return Err("overlapping switch attempts");
                }
                self.directions |= 1 << direction;
                self.reset |= *resets != 0;
                self.failover.interval(*start, *end)
            }
            _ => Err("unknown metric, wrong column count or invalid test conditions"),
        }
    }

    fn report(&mut self, key: &str) -> Checked<Report> {
        match key {
            "lan" => self.lan.video(18_000),
            "usb" => self.usb.video(10_000),
            "touch" => self.touch.latency(99, 3_000),
            "av" => {
                let span = self.av.duration()?;
                if span < 7_200_000_000 {
                    return Err("A/V observations must span two hours");
                }
                let peak = self.av.values.iter().max().ok_or("missing A/V data")?;
                Ok((
                    *peak <= 4_000,
                    format!("span_us={span} peak_absolute_drift_us={peak}"),
                ))
            }
            "pacing" => {
                if self.pacing.values.len() < 100 {
                    return Err("need 100 frame timings for p99");
                }
                self.pacing.values.sort_unstable();
                let ns = percentile(&self.pacing.values, 99)?;
                Ok((
                    ns < 8_300_000 && !self.recomposed,
                    format!(
                        "n={} p99_ns={ns} recomposed={}",
                        self.pacing.values.len(),
                        self.recomposed
                    ),
                ))
            }
            "idle" => {
                let bytes = self
                    .idle
                    .values
                    .iter()
                    .max()
                    .ok_or("missing working set observations")?;
                let cpu = self.peak_cpu_ppm;
                Ok((
                    *bytes < 25_000_000 && cpu < 5_000,
                    format!("peak_bytes={bytes} peak_cpu_ppm={cpu}"),
                ))
            }
            "failover" => {
                if self.directions != 3 {
                    return Err("measure both switch directions");
                }
                let duration = self.failover.values.iter().max().ok_or("no switches")?;
                Ok((
                    *duration <= 400_000 && !self.reset,
                    format!(
                        "max_interruption_us={duration} session_reset={}",
                        self.reset
                    ),
                ))
            }
            _ => Err("unknown trace type"),
        }
    }
}

fn read_trace(mut input: impl BufRead, gate: &str) -> Result<Run, String> {
    let mut run = Run::default();
    let mut row = String::new();
    for line_no in 1_u64.. {
        row.clear();
        let count = input
            .by_ref()
            .take(MAX_LINE + 1)
            .read_line(&mut row)
            .map_err(|_| format!("line {line_no} could not be read"))?;
        if count == 0 {
            break;
        }
        if count as u64 > MAX_LINE {
            return Err(format!("line {line_no} too long"));
        }
        let mut parts = row.split_ascii_whitespace();
        let Some(key) = parts.next() else { continue };
        if gate != "all" && key != gate {
            return Err(format!("line {line_no} outside selected gate"));
        }
        let mut fields = [0; 5];
        let mut n = 0;
        for field in parts {
            let Some(slot) = fields.get_mut(n) else {
                return Err(format!("line {line_no} has extra fields"));
            };
            *slot = field
                .parse()
                .map_err(|_| format!("line {line_no} requires unsigned integer fields"))?;
            n += 1;
        }
        run.push(key, &fields[..n])
            .map_err(|reason| format!("line {line_no} {reason}"))?;
    }
    Ok(run)
}

fn main() -> ExitCode {
    let mut args = env::args().skip(1);
    let selected = args.next().unwrap_or_default();
    let gate = selected.as_str();
    if (gate != "all" && !KINDS.contains(&gate)) || args.next().is_some() {
        eprintln!(
            "Usage  latency-harness all|{} < aligned.trace",
            KINDS.join("|")
        );
        return ExitCode::from(2);
    }
    let mut run = match read_trace(io::stdin().lock(), gate) {
        Ok(run) => run,
        Err(reason) => {
            eprintln!("Invalid trace  {reason}");
            return ExitCode::from(2);
        }
    };
    let mut status = 0;
    for key in KINDS.into_iter().filter(|k| gate == "all" || *k == gate) {
        match run.report(key) {
            Ok((true, note)) => println!("PASS {key} {note}"),
            Ok((false, note)) => {
                println!("FAIL {key} {note}");
                status = status.max(1)
            }
            Err(reason) => {
                eprintln!("INCOMPLETE {key} {reason}");
                status = 2
            }
        }
    }
    ExitCode::from(status)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearest_rank_keeps_boundary_tails() -> Checked<()> {
        let data: Vec<_> = (1..=101).collect();
        assert_eq!(percentile(&data, 95)?, 96);
        assert_eq!(percentile(&data, 99)?, 100);
        assert_eq!(percentile(&data[..100], 99)?, 99);
        assert!(percentile(&[], 99).is_err());
        assert!(percentile(&data, 0).is_err());
        Ok(())
    }

    #[test]
    fn missing_or_invalid_measurements_never_pass() {
        for kind in KINDS {
            assert!(Run::default().report(kind).is_err())
        }
        for raw in [
            "lan 10 9 1920 1080 120",
            "lan 0 90 1920 1080 60",
            "usb 0 1 1920 1080",
            "lan 1 4 0 1080 120",
            "touch 10 12 9",
            "touch 1 2 10\ntouch 1 2 10",
            "idle 3 1 0 0",
            "av 1 2 3\nav 1000002 2 3",
            "pacing 1 0 0 0 120",
            "failover 2 5 0 0\nfailover 4 6 1 0",
            "unknown 0",
        ] {
            assert!(read_trace(raw.as_bytes(), "all").is_err());
        }
        assert!(read_trace(" ".repeat(257).as_bytes(), "all").is_err());
        assert!(read_trace(&b"idle 1 2 0"[..], "usb").is_err());
    }

    #[test]
    fn threshold_and_percentile_are_inclusive() -> Checked<()> {
        for (key, budget) in [("lan", 18_000), ("usb", 10_000)] {
            for excess_count in [6, 7] {
                let mut run = Run::default();
                for i in 0..120 {
                    let t = i * 1_000_000 / 120;
                    let delay = budget + u64::from(i >= 120 - excess_count);
                    run.push(key, &[t, t + delay, 1920, 1080, 120])?;
                }
                assert_eq!(run.report(key)?.0, excess_count == 6);
            }
        }
        let mut run = Run::default();
        for t in 0..100 {
            run.push("touch", &[t, t + 3000 + u64::from(t >= 98), 10])?;
            run.push("pacing", &[t, 8_300_000, 0, 0, 120])?;
            run.push("lan", &[t, t + 1, 1920, 1080, 120])?;
        }
        assert!(!run.report("touch")?.0);
        assert!(!run.report("pacing")?.0);
        assert!(run.report("lan").is_err());
        Ok(())
    }

    #[test]
    fn long_run_absolute_drift_and_continuity() -> Checked<()> {
        let mut run = Run::default();
        for t in 0..7200 {
            run.push("av", &[t * 1_000_000, t, t + 4000])?;
        }
        assert!(run.report("av").is_err());
        run.push("av", &[7_200_000_000, 4000, 0])?;
        assert!(run.report("av")?.0);
        run.push("av", &[7_200_000_001, 4001, 0])?;
        assert!(!run.report("av")?.0);
        run.push("failover", &[0, 400_000, 0, 0])?;
        assert!(run.report("failover").is_err());
        run.push("failover", &[400_000, 800_000, 1, 0])?;
        assert!(run.report("failover")?.0);
        run.push("failover", &[800_000, 800_001, 0, 1])?;
        assert!(!run.report("failover")?.0);
        run.push("idle", &[0, 24_999_999, 4999])?;
        assert!(run.report("idle")?.0);
        run.push("idle", &[1, 25_000_000, 4999])?;
        assert!(!run.report("idle")?.0);
        Ok(())
    }
}
