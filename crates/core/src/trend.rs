//! How a request's responses have gone over its recent sends: the time
//! each took and whether it failed, from history.

use crate::model::Millis;

/// One send, as history kept it.
#[derive(Debug, Clone, PartialEq)]
pub struct Point {
    pub at: Millis,
    pub ms: f64,
    pub status: Option<u16>,
    pub ok: bool,
}

/// The numbers above the chart.
#[derive(Debug, Clone, PartialEq)]
pub struct Summary {
    pub count: usize,
    pub median_ms: f64,
    pub p95_ms: f64,
    pub failed: usize,
}

/// The value at `q` (0..=1) of sorted `values`, nearest rank.
fn quantile(sorted: &[f64], q: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let rank = (q * sorted.len() as f64).ceil() as usize;
    sorted[rank.clamp(1, sorted.len()) - 1]
}

pub fn summary(points: &[Point]) -> Summary {
    let mut ms: Vec<f64> = points.iter().map(|p| p.ms).collect();
    ms.sort_by(f64::total_cmp);
    Summary {
        count: points.len(),
        median_ms: quantile(&ms, 0.5),
        p95_ms: quantile(&ms, 0.95),
        failed: points.iter().filter(|p| !p.ok).count(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sums_up() {
        let p = |ms: f64, ok: bool| Point { at: 0, ms, status: Some(if ok { 200 } else { 500 }), ok };
        let points: Vec<Point> = (1..=20).map(|i| p(i as f64 * 10.0, i % 5 != 0)).collect();
        let s = summary(&points);
        assert_eq!((s.count, s.failed), (20, 4));
        assert_eq!((s.median_ms, s.p95_ms), (100.0, 190.0));
        assert_eq!(summary(&[]).median_ms, 0.0);
    }
}
