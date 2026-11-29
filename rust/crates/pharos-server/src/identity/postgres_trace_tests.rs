//! Synthetic TRACE regression: capture only boolean matches, never field text.
use super::PgIdentityStore;
use better_auth::seaorm::sea_orm::{ConnectOptions, Database};
use std::{
    fmt,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};
use tracing::{
    Event, Subscriber,
    field::{Field, Visit},
    instrument::WithSubscriber,
    span::{Attributes, Id, Record},
};
use tracing_subscriber::{
    Layer,
    filter::LevelFilter,
    layer::{Context, SubscriberExt},
};

// These strings are synthetic markers, not credentials or a usable endpoint.
const MARKER: &str = "synthetic_trace_secret_4e3b2a1f";
const URL: &str = "postgres://synthetic:synthetic_trace_secret_4e3b2a1f@127.0.0.1:0/synthetic";

#[derive(Default)]
struct Findings {
    marker: AtomicBool,
    url: AtomicBool,
    span_marker: AtomicBool,
    record_marker: AtomicBool,
    event_marker: AtomicBool,
    new_spans: AtomicUsize,
    records: AtomicUsize,
    events: AtomicUsize,
    needles: Vec<String>,
    secret_found: AtomicBool,
}
struct Detector(Arc<Findings>);
#[derive(Clone, Copy)]
enum TracePath {
    Span,
    Record,
    Event,
}
struct FieldVisitor<'a>(&'a Findings, TracePath);
impl Visit for FieldVisitor<'_> {
    fn record_debug(&mut self, _: &Field, value: &dyn fmt::Debug) {
        // Transient representation is never retained, logged, or returned.
        let text = format!("{value:?}");
        if self
            .0
            .needles
            .iter()
            .any(|needle| !needle.is_empty() && text.contains(needle))
        {
            self.0.secret_found.store(true, Ordering::Relaxed);
        }
        if text.contains(MARKER) {
            self.0.marker.store(true, Ordering::Relaxed);
            match self.1 {
                TracePath::Span => &self.0.span_marker,
                TracePath::Record => &self.0.record_marker,
                TracePath::Event => &self.0.event_marker,
            }
            .store(true, Ordering::Relaxed);
        }
        if text.contains(URL) {
            self.0.url.store(true, Ordering::Relaxed);
        }
    }
}
impl<S: Subscriber> Layer<S> for Detector {
    fn on_new_span(&self, attrs: &Attributes<'_>, _: &Id, _: Context<'_, S>) {
        self.0.new_spans.fetch_add(1, Ordering::Relaxed);
        attrs.record(&mut FieldVisitor(&self.0, TracePath::Span));
    }
    fn on_record(&self, _: &Id, values: &Record<'_>, _: Context<'_, S>) {
        self.0.records.fetch_add(1, Ordering::Relaxed);
        values.record(&mut FieldVisitor(&self.0, TracePath::Record));
    }
    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        self.0.events.fetch_add(1, Ordering::Relaxed);
        event.record(&mut FieldVisitor(&self.0, TracePath::Event));
    }
}
fn subscriber(findings: Arc<Findings>) -> impl Subscriber + Send + Sync {
    tracing_subscriber::registry()
        .with(Detector(findings))
        .with(LevelFilter::TRACE)
}

/// A per-future subscriber that retains only match flags and span counts;
/// actual needles are private in-memory values and never formatted or emitted.
pub(crate) struct SecretGuard(Arc<Findings>);
impl SecretGuard {
    pub(crate) fn new(needles: Vec<String>) -> Self {
        Self(Arc::new(Findings {
            needles,
            ..Findings::default()
        }))
    }
    pub(crate) fn subscriber(&self) -> impl Subscriber + Send + Sync {
        subscriber(self.0.clone())
    }
    pub(crate) fn safe_and_observed(&self) -> bool {
        !self.0.secret_found.load(Ordering::Relaxed) && self.0.new_spans.load(Ordering::Relaxed) > 0
    }
}

#[tokio::test]
async fn trace_detector_finds_synthetic_span_record_and_event() {
    let found = Arc::new(Findings::default());
    async {
        let span = tracing::trace_span!(
            "synthetic_detector",
            initial = URL,
            later = tracing::field::Empty
        );
        span.record("later", MARKER);
        tracing::trace!(synthetic = MARKER, "synthetic detector event");
    }
    .with_subscriber(subscriber(found.clone()))
    .await;
    assert!(
        found.url.load(Ordering::Relaxed) && found.marker.load(Ordering::Relaxed),
        "detector failed to find synthetic markers"
    );
    assert!(
        found.span_marker.load(Ordering::Relaxed),
        "synthetic span marker missed"
    );
    assert!(
        found.record_marker.load(Ordering::Relaxed),
        "synthetic record marker missed"
    );
    assert!(
        found.event_marker.load(Ordering::Relaxed),
        "synthetic event marker missed"
    );
    assert!(
        found.new_spans.load(Ordering::Relaxed) > 0
            && found.records.load(Ordering::Relaxed) > 0
            && found.events.load(Ordering::Relaxed) > 0,
        "detector did not observe all tracing paths"
    );
}

#[tokio::test]
async fn dynamic_secret_guard_detects_secrets_and_requires_observation() {
    let unobserved = SecretGuard::new(vec![MARKER.to_owned()]);
    assert!(
        !unobserved.safe_and_observed(),
        "guard accepted no observations"
    );

    let span_secret = SecretGuard::new(vec![MARKER.to_owned()]);
    async {
        let _span = tracing::trace_span!("dynamic_fixture_span", value = MARKER);
    }
    .with_subscriber(span_secret.subscriber())
    .await;
    assert!(
        !span_secret.safe_and_observed(),
        "guard missed dynamic span secret"
    );

    let event_secret = SecretGuard::new(vec![MARKER.to_owned()]);
    async {
        let _span = tracing::trace_span!("dynamic_fixture_parent");
        tracing::trace!(value = MARKER, "dynamic fixture event");
    }
    .with_subscriber(event_secret.subscriber())
    .await;
    assert!(
        !event_secret.safe_and_observed(),
        "guard missed dynamic event secret"
    );

    let clean = SecretGuard::new(vec![MARKER.to_owned()]);
    async {
        let _span = tracing::trace_span!("clean_fixture_span", value = "harmless");
    }
    .with_subscriber(clean.subscriber())
    .await;
    assert!(
        clean.safe_and_observed(),
        "guard rejected clean observed trace"
    );
}

#[tokio::test]
async fn legacy_connector_trace_exposes_synthetic_url() {
    let found = Arc::new(Findings::default());
    async {
        let mut options = ConnectOptions::new(URL.to_owned());
        options
            .max_connections(1)
            .min_connections(1)
            .sqlx_logging(false)
            .record_stmt_in_spans(false)
            .connect_timeout(Duration::from_secs(2))
            .acquire_timeout(Duration::from_secs(2));
        let _ = Database::connect(options).await;
    }
    .with_subscriber(subscriber(found.clone()))
    .await;
    assert!(
        found.url.load(Ordering::Relaxed) && found.marker.load(Ordering::Relaxed),
        "legacy connector did not expose synthetic marker under TRACE"
    );
}

#[tokio::test]
async fn pg_identity_open_does_not_leak_synthetic_url_under_trace() {
    let found = Arc::new(Findings::default());
    async {
        let _ = PgIdentityStore::open(URL).await;
    }
    .with_subscriber(subscriber(found.clone()))
    .await;
    assert!(
        !found.url.load(Ordering::Relaxed) && !found.marker.load(Ordering::Relaxed),
        "PostgreSQL identity connection leaked synthetic marker under TRACE"
    );
}

#[test]
fn ambient_pg_name_policy_rejects_only_sqlx_inputs() {
    use super::postgres_store::has_forbidden_pg_env;
    assert!(has_forbidden_pg_env(|name| name == "PGHOSTADDR"));
    assert!(has_forbidden_pg_env(|name| name == "PGOPTIONS"));
    assert!(has_forbidden_pg_env(|name| name == "PGSSLMODE"));
    assert!(!has_forbidden_pg_env(|name| name == "PG_UNRELATED"));
    assert!(!has_forbidden_pg_env(|_| false));
}

#[tokio::test]
async fn pg_identity_rejects_untrusted_url_queries_without_trace_leaks() {
    use super::postgres_store::checked_pg_options;
    let cases = [
        "postgres://synthetic:synthetic_trace_secret_4e3b2a1f@127.0.0.1:0/synthetic?unknown=synthetic_trace_secret_4e3b2a1f",
        "postgres://synthetic:synthetic_trace_secret_4e3b2a1f@127.0.0.1:0/synthetic?%75nknown=synthetic_trace_secret_4e3b2a1f",
        "postgres://synthetic:synthetic_trace_secret_4e3b2a1f@127.0.0.1:0/synthetic?sslmode=require&sslmode=disable",
        "postgres://synthetic:synthetic_trace_secret_4e3b2a1f@127.0.0.1:0/synthetic?sslmode=require&%73slmode=disable",
        "postgres://synthetic:synthetic_trace_secret_4e3b2a1f@127.0.0.1:0/synthetic?sslmode=synthetic_trace_secret_4e3b2a1f",
        "postgres://synthetic:synthetic_trace_secret_4e3b2a1f@127.0.0.1:0/synthetic?user=override",
        "postgres://synthetic:synthetic_trace_secret_4e3b2a1f@127.0.0.1:0/synthetic?password=override",
        "postgres://synthetic:synthetic_trace_secret_4e3b2a1f@127.0.0.1:0/synthetic?host=override",
        "postgres://synthetic:synthetic_trace_secret_4e3b2a1f@127.0.0.1:0/synthetic?options=-c%20role=x",
        "postgres://synthetic:synthetic_trace_secret_4e3b2a1f@127.0.0.1:0/synthetic#fragment",
        "postgres://synthetic:synthetic_trace_secret_4e3b2a1f@[/malformed",
        "postgres://synthetic@127.0.0.1:0/synthetic?sslmode=disable",
    ];
    for url in cases {
        let found = Arc::new(Findings::default());
        let rejected = async {
            let policy_rejected = checked_pg_options(url).is_err();
            let open_rejected = PgIdentityStore::open(url).await.is_err();
            policy_rejected && open_rejected
        }
        .with_subscriber(subscriber(found.clone()))
        .await;
        assert!(rejected, "untrusted URL was not rejected");
        assert!(
            !found.marker.load(Ordering::Relaxed) && !found.url.load(Ordering::Relaxed),
            "URL rejection leaked synthetic marker"
        );
    }
}

#[tokio::test]
async fn pg_identity_known_tls_options_fail_safely_without_trace_leaks() {
    for query in [
        "sslmode=disable",
        "sslmode=verify-full",
        "sslrootcert=/synthetic_trace_secret_4e3b2a1f",
        "sslcert=/synthetic_trace_secret_4e3b2a1f",
        "sslkey=/synthetic_trace_secret_4e3b2a1f",
    ] {
        let url = format!("{URL}?{query}");
        assert!(
            super::postgres_store::checked_pg_options(&url).is_ok(),
            "known TLS option rejected"
        );
        let found = Arc::new(Findings::default());
        async {
            let _ = PgIdentityStore::open(&url).await;
        }
        .with_subscriber(subscriber(found.clone()))
        .await;
        assert!(
            !found.marker.load(Ordering::Relaxed) && !found.url.load(Ordering::Relaxed),
            "TLS option failure leaked synthetic marker"
        );
    }
}

#[test]
#[ignore = "requires a fresh subprocess with one explicitly supplied synthetic PG environment variable"]
fn pg_identity_rejects_ambient_pg_env() {
    let name = std::env::var("PHAROS_TEST_PG_ENV_NAME")
        .unwrap_or_else(|_| panic!("missing synthetic environment selector"));
    assert!(
        super::postgres_store::has_forbidden_pg_env(|candidate| candidate == name),
        "environment selector is not in the SQLx input list"
    );
    assert!(
        std::env::var_os(&name).is_some(),
        "synthetic environment input missing"
    );
    assert!(
        matches!(
            super::postgres_store::checked_pg_options(URL),
            Err(super::PgIdentityError::Unavailable)
        ),
        "ambient PostgreSQL environment was not rejected"
    );
}
