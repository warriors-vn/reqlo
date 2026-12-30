//! A small load test's numbers: one request sent many times, some at once,
//! summed up as latency percentiles, throughput and errors.

/// One send's outcome.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Sample {
    pub ms: f64,
    /// 0 when no response came back.
    pub status: u16,
    pub error: Option<String>,
}

impl Sample {
    pub fn ok(&self) -> bool {
        self.error.is_none() && (200..400).contains(&self.status)
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Summary {
    pub count: usize,
    pub failed: usize,
    /// Finished sends per second of wall time.
    pub rps: f64,
    pub min: f64,
    pub mean: f64,
    pub p50: f64,
    pub p95: f64,
    pub p99: f64,
    pub max: f64,
    /// `200`, `503`, or the error text, with how often, most common first.
    pub outcomes: Vec<(String, usize)>,
    /// Latency histogram from `min` to `p99`: each bucket's upper bound in ms
    /// and its count. The last bucket also holds the slow tail, up to `max`.
    pub buckets: Vec<(f64, usize)>,
}

/// The value below which `p` (0–100) percent of the sorted values fall,
/// by the nearest-rank method.
pub fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let rank = ((p / 100.0) * sorted.len() as f64).ceil() as usize;
    sorted[rank.clamp(1, sorted.len()) - 1]
}

pub fn summarize(samples: &[Sample], wall_ms: f64, buckets: usize) -> Summary {
    let mut times: Vec<f64> = samples.iter().map(|s| s.ms).collect();
    times.sort_by(f64::total_cmp);
    let count = samples.len();
    let mut outcomes: Vec<(String, usize)> = Vec::new();
    for s in samples {
        let key = match (&s.error, s.status) {
            (Some(e), _) => e.clone(),
            (None, code) => code.to_string(),
        };
        match outcomes.iter_mut().find(|(k, _)| *k == key) {
            Some((_, n)) => *n += 1,
            None => outcomes.push((key, 1)),
        }
    }
    outcomes.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let (min, max) = (times.first().copied().unwrap_or(0.0), times.last().copied().unwrap_or(0.0));
    Summary {
        count,
        failed: samples.iter().filter(|s| !s.ok()).count(),
        rps: if wall_ms > 0.0 { count as f64 * 1000.0 / wall_ms } else { 0.0 },
        min,
        mean: if count > 0 { times.iter().sum::<f64>() / count as f64 } else { 0.0 },
        p50: percentile(&times, 50.0),
        p95: percentile(&times, 95.0),
        p99: percentile(&times, 99.0),
        max,
        outcomes,
        buckets: histogram(&times, min, percentile(&times, 99.0), max, buckets),
    }
}

fn histogram(sorted: &[f64], min: f64, upper: f64, max: f64, buckets: usize) -> Vec<(f64, usize)> {
    if sorted.is_empty() || buckets == 0 {
        return Vec::new();
    }
    let width = ((upper - min) / buckets as f64).max(f64::EPSILON);
    let mut counts = vec![0usize; buckets];
    for t in sorted {
        let ix = (((t - min) / width) as usize).min(buckets - 1);
        counts[ix] += 1;
    }
    let mut out: Vec<(f64, usize)> =
        counts.into_iter().enumerate().map(|(i, n)| (min + width * (i + 1) as f64, n)).collect();
    if let Some(last) = out.last_mut() {
        last.0 = last.0.max(max);
    }
    out
}

/// Reads a positive whole number from a field, within `1..=max`.
pub fn parse_count(text: &str, fallback: usize, max: usize) -> usize {
    text.trim().parse::<usize>().ok().filter(|n| *n > 0).map_or(fallback, |n| n.min(max))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(ms: f64, status: u16) -> Sample {
        Sample { ms, status, error: None }
    }

    #[test]
    fn sums_up_latency_and_outcomes() {
        let mut samples: Vec<Sample> = (1..=100).map(|i| s(i as f64, 200)).collect();
        samples[0].status = 503;
        samples[1] = Sample { ms: 2.0, status: 0, error: Some("refused".into()) };
        let sum = summarize(&samples, 2000.0, 4);
        assert_eq!(sum.count, 100);
        assert_eq!(sum.failed, 2);
        assert_eq!(sum.rps, 50.0);
        assert_eq!((sum.min, sum.p50, sum.p95, sum.p99, sum.max), (1.0, 50.0, 95.0, 99.0, 100.0));
        assert_eq!(sum.outcomes[0], ("200".into(), 98));
        assert_eq!(sum.buckets.iter().map(|b| b.1).sum::<usize>(), 100);
        assert_eq!(sum.buckets.last().unwrap().0, 100.0);
    }

    #[test]
    fn handles_nothing_and_parses_counts() {
        assert_eq!(summarize(&[], 0.0, 10), Summary::default());
        assert_eq!(parse_count(" 50 ", 10, 1000), 50);
        assert_eq!(parse_count("0", 10, 1000), 10);
        assert_eq!(parse_count("99999", 10, 1000), 1000);
    }
}
