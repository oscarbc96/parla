//! Prometheus text metrics, written by hand. Labels are route templates and
//! status codes only (no ids, no paths with ids): the series count is bounded
//! by the number of routes.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

/// Process-wide counters for places that have no handle on the state.
pub static SLOW_CONSUMER_CUTS: AtomicU64 = AtomicU64::new(0);
pub static DB_BUSY: AtomicU64 = AtomicU64::new(0);
pub static JOB_RUNS: AtomicU64 = AtomicU64::new(0);
pub static JOB_FAILURES: AtomicU64 = AtomicU64::new(0);

/// Records a finished job run.
pub fn job_ran(failed: bool) {
    JOB_RUNS.fetch_add(1, Ordering::Relaxed);
    if failed {
        JOB_FAILURES.fetch_add(1, Ordering::Relaxed);
    }
}

/// Upper bounds of the latency histogram, seconds.
const BUCKETS: [f64; 11] = [
    0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0,
];

#[derive(Default, Clone)]
struct Hist {
    counts: [u64; BUCKETS.len()],
    total: u64,
    sum_us: u64,
}

#[derive(Default)]
struct Series {
    requests: BTreeMap<(String, u16), u64>,
    latency: BTreeMap<String, Hist>,
    security: BTreeMap<String, u64>,
}

#[derive(Default)]
pub struct Metrics {
    series: Mutex<Series>,
    pub events_appended: AtomicU64,
    pub auth_failures: AtomicU64,
}

/// What a scrape adds from live state.
#[derive(Default)]
pub struct Gauges {
    pub open_sockets: usize,
    pub fanout_queue_depth: usize,
    pub blob_bytes: u64,
    pub jobs_pending: u64,
    pub organisations_failing: u64,
    pub previews_attached: u64,
    pub previews_dropped: u64,
    pub draining: bool,
}

fn esc(v: &str) -> String {
    v.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
}

impl Metrics {
    pub fn request(&self, route: &str, status: u16, micros: u64) {
        let mut s = self.series.lock().unwrap_or_else(|p| p.into_inner());
        *s.requests.entry((route.to_owned(), status)).or_default() += 1;
        let h = s.latency.entry(route.to_owned()).or_default();
        h.total += 1;
        h.sum_us += micros;
        let secs = micros as f64 / 1e6;
        if let Some(i) = BUCKETS.iter().position(|b| secs <= *b) {
            h.counts[i] += 1;
        }
    }

    /// A security-log event (`signin_failed`, ...). Failures also count as
    /// authentication failures.
    pub fn security_event(&self, event: &str) {
        let ev: String = event
            .chars()
            .take(48)
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let failed = [
            "fail", "reject", "denied", "throttl", "invalid", "reuse", "bad_",
        ]
        .iter()
        .any(|k| ev.contains(k));
        if failed {
            self.auth_failures.fetch_add(1, Ordering::Relaxed);
        }
        let mut s = self.series.lock().unwrap_or_else(|p| p.into_inner());
        // A fixed event vocabulary in the code keeps this small; cap anyway.
        if s.security.len() < 128 || s.security.contains_key(&ev) {
            *s.security.entry(ev).or_default() += 1;
        }
    }

    pub fn render(&self, g: &Gauges) -> String {
        let mut o = String::new();
        let s = self.series.lock().unwrap_or_else(|p| p.into_inner());
        let _ = writeln!(o, "# HELP parla_build_info Build information.");
        let _ = writeln!(o, "# TYPE parla_build_info gauge");
        let _ = writeln!(
            o,
            "parla_build_info{{version=\"{}\"}} 1",
            env!("CARGO_PKG_VERSION")
        );
        let _ = writeln!(
            o,
            "# HELP parla_http_requests_total Requests by route template and status."
        );
        let _ = writeln!(o, "# TYPE parla_http_requests_total counter");
        for ((route, status), n) in &s.requests {
            let _ = writeln!(
                o,
                "parla_http_requests_total{{route=\"{}\",status=\"{status}\"}} {n}",
                esc(route)
            );
        }
        let _ = writeln!(
            o,
            "# HELP parla_http_request_duration_seconds Request latency by route template."
        );
        let _ = writeln!(o, "# TYPE parla_http_request_duration_seconds histogram");
        for (route, h) in &s.latency {
            let r = esc(route);
            let mut cum = 0;
            for (i, b) in BUCKETS.iter().enumerate() {
                cum += h.counts[i];
                let _ = writeln!(
                    o,
                    "parla_http_request_duration_seconds_bucket{{route=\"{r}\",le=\"{b}\"}} {cum}"
                );
            }
            let _ = writeln!(
                o,
                "parla_http_request_duration_seconds_bucket{{route=\"{r}\",le=\"+Inf\"}} {}",
                h.total
            );
            let _ = writeln!(
                o,
                "parla_http_request_duration_seconds_sum{{route=\"{r}\"}} {}",
                h.sum_us as f64 / 1e6
            );
            let _ = writeln!(
                o,
                "parla_http_request_duration_seconds_count{{route=\"{r}\"}} {}",
                h.total
            );
        }
        let _ = writeln!(
            o,
            "# HELP parla_security_events_total Security log events by name."
        );
        let _ = writeln!(o, "# TYPE parla_security_events_total counter");
        for (e, n) in &s.security {
            let _ = writeln!(o, "parla_security_events_total{{event=\"{}\"}} {n}", esc(e));
        }
        drop(s);
        let mut scalar = |name: &str, kind: &str, help: &str, v: String| {
            let _ = writeln!(o, "# HELP {name} {help}");
            let _ = writeln!(o, "# TYPE {name} {kind}");
            let _ = writeln!(o, "{name} {v}");
        };
        scalar(
            "parla_open_sockets",
            "gauge",
            "Connected event sockets.",
            g.open_sockets.to_string(),
        );
        scalar(
            "parla_fanout_queue_depth",
            "gauge",
            "Frames queued for sockets.",
            g.fanout_queue_depth.to_string(),
        );
        scalar(
            "parla_events_appended_total",
            "counter",
            "Events appended to the log.",
            self.events_appended.load(Ordering::Relaxed).to_string(),
        );
        scalar(
            "parla_slow_consumer_cuts_total",
            "counter",
            "Sockets closed for being slow.",
            SLOW_CONSUMER_CUTS.load(Ordering::Relaxed).to_string(),
        );
        scalar(
            "parla_db_busy_total",
            "counter",
            "Database operations that failed because the database stayed busy.",
            DB_BUSY.load(Ordering::Relaxed).to_string(),
        );
        scalar(
            "parla_blob_bytes",
            "gauge",
            "Bytes of stored files.",
            g.blob_bytes.to_string(),
        );
        scalar(
            "parla_jobs_pending",
            "gauge",
            "Jobs waiting to run.",
            g.jobs_pending.to_string(),
        );
        scalar(
            "parla_organisations_failing",
            "gauge",
            "Organisations whose storage did not answer the last scrape.",
            g.organisations_failing.to_string(),
        );
        scalar(
            "parla_job_runs_total",
            "counter",
            "Jobs run.",
            JOB_RUNS.load(Ordering::Relaxed).to_string(),
        );
        scalar(
            "parla_job_failures_total",
            "counter",
            "Job runs that failed.",
            JOB_FAILURES.load(Ordering::Relaxed).to_string(),
        );
        scalar(
            "parla_auth_failures_total",
            "counter",
            "Failed authentication and sign-in events.",
            self.auth_failures.load(Ordering::Relaxed).to_string(),
        );
        scalar(
            "parla_link_previews_attached_total",
            "counter",
            "Link-preview cards attached.",
            g.previews_attached.to_string(),
        );
        scalar(
            "parla_link_preview_queue_dropped_total",
            "counter",
            "Messages whose link previews were skipped because the queue was full.",
            g.previews_dropped.to_string(),
        );
        scalar(
            "parla_draining",
            "gauge",
            "1 while the server drains for shutdown.",
            u8::from(g.draining).to_string(),
        );
        o
    }
}
