//! Per-process, non-outputting bounded collector for an exact single libtest.
use std::{
    fmt,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, OnceLock,
    },
};
use tracing::{
    field::{Field, Visit},
    span::{Attributes, Id, Record},
    Event, Subscriber,
};
use tracing_subscriber::{
    filter::LevelFilter,
    layer::{Context, SubscriberExt},
    Layer,
};
#[derive(Default)]
struct State {
    needles: Mutex<Vec<String>>,
    fields: Mutex<Vec<String>>,
    overflow: AtomicBool,
}
static STATE: OnceLock<Arc<State>> = OnceLock::new();
static DISPATCH: OnceLock<tracing::Dispatch> = OnceLock::new();
static COLLECTOR_INIT: std::sync::Once = std::sync::Once::new();
struct Sink(Arc<State>);
struct Visitor<'a>(&'a State);
struct Bounded<'a> {
    value: String,
    overflow: &'a AtomicBool,
}
impl fmt::Write for Bounded<'_> {
    fn write_str(&mut self, value: &str) -> fmt::Result {
        if self.value.len().saturating_add(value.len()) > 65536 {
            self.overflow.store(true, Ordering::SeqCst);
            return Err(fmt::Error);
        }
        self.value.push_str(value);
        Ok(())
    }
}
impl Visitor<'_> {
    fn store(&self, value: &str) {
        let mut fields = self.0.fields.lock().unwrap_or_else(|e| e.into_inner());
        if fields.len() >= 10000
            || value.len() > 65536
            || fields
                .iter()
                .map(String::len)
                .sum::<usize>()
                .saturating_add(value.len())
                > 1048576
        {
            self.0.overflow.store(true, Ordering::SeqCst)
        } else {
            fields.push(value.to_owned())
        }
    }
}
impl Visit for Visitor<'_> {
    fn record_debug(&mut self, _: &Field, v: &dyn fmt::Debug) {
        use std::fmt::Write;
        let mut sink = Bounded {
            value: String::new(),
            overflow: &self.0.overflow,
        };
        if write!(&mut sink, "{v:?}").is_err() {
            self.0.overflow.store(true, Ordering::SeqCst);
            return;
        }
        self.store(&sink.value);
    }
    fn record_str(&mut self, _: &Field, v: &str) {
        self.store(v);
    }
}
impl<S: Subscriber> Layer<S> for Sink {
    fn on_new_span(&self, a: &Attributes<'_>, _: &Id, _: Context<'_, S>) {
        a.record(&mut Visitor(&self.0))
    }
    fn on_record(&self, _: &Id, r: &Record<'_>, _: Context<'_, S>) {
        r.record(&mut Visitor(&self.0))
    }
    fn on_event(&self, e: &Event<'_>, _: Context<'_, S>) {
        e.record(&mut Visitor(&self.0))
    }
}
pub(super) fn install() -> Result<(), ()> {
    prepare_collector()?;
    tracing::dispatcher::set_global_default(DISPATCH.get().expect("collector").clone())
        .map_err(|_| ())
}
fn prepare_collector() -> Result<(), ()> {
    if STATE.get().is_some() && DISPATCH.get().is_some() {
        return Ok(());
    }
    COLLECTOR_INIT.call_once(|| {
        let state = Arc::new(State::default());
        let dispatch = tracing::Dispatch::new(
            tracing_subscriber::registry()
                .with(Sink(state.clone()))
                .with(LevelFilter::TRACE),
        );
        let _ = STATE.set(state);
        let _ = DISPATCH.set(dispatch);
    });
    if STATE.get().is_some() && DISPATCH.get().is_some() {
        Ok(())
    } else {
        Err(())
    }
}
#[derive(Clone)]
pub(super) struct Guard;
impl Guard {
    pub(super) fn new(needles: Vec<String>) -> Self {
        let guard = Self;
        for n in needles {
            guard.add(&n)
        }
        guard
    }
    pub(super) fn add(&self, s: &str) {
        if let Some(state) = STATE.get() {
            if s.len() > 65536 {
                state.overflow.store(true, Ordering::SeqCst);
                return;
            }
            let escaped = format!("{s:?}");
            let Some(inner) = escaped.strip_prefix('"').and_then(|v| v.strip_suffix('"')) else {
                state.overflow.store(true, Ordering::SeqCst);
                return;
            };
            let mut needles = state.needles.lock().unwrap_or_else(|e| e.into_inner());
            let total = needles.iter().map(String::len).sum::<usize>();
            if needles.len() > 9998
                || total.saturating_add(s.len()).saturating_add(inner.len()) > 1048576
            {
                state.overflow.store(true, Ordering::SeqCst);
                return;
            }
            needles.push(s.to_owned());
            needles.push(inner.to_owned());
        }
    }
    pub(super) fn subscriber(&self) -> tracing::Dispatch {
        DISPATCH.get().expect("collector installed").clone()
    }
    pub(super) fn safe_and_observed(&self) -> bool {
        let Some(state) = STATE.get() else {
            return false;
        };
        if state.overflow.load(Ordering::SeqCst) {
            return false;
        }
        let n = state.needles.lock().unwrap_or_else(|e| e.into_inner());
        let f = state.fields.lock().unwrap_or_else(|e| e.into_inner());
        !f.is_empty()
            && !f
                .iter()
                .any(|v| n.iter().any(|s| !s.is_empty() && v.contains(s)))
    }
}
#[tokio::test]
async fn spawned_trace_secret_detected_retroactively() {
    let _scope = scoped_collector();
    let child = tokio::spawn(async {
        tracing::warn!(value = "fixture-spawn-trace-secret");
    });
    child.await.unwrap();
    let guard = Guard::new(vec!["fixture-spawn-trace-secret".into()]);
    assert!(!guard.safe_and_observed());
}

pub(super) fn supervisor_trace_baseline() -> usize {
    STATE
        .get()
        .map(|state| state.fields.lock().unwrap_or_else(|e| e.into_inner()).len())
        .unwrap_or(0)
}
pub(super) fn check_after_shutdown(baseline_fields: usize) -> bool {
    let Some(state) = STATE.get() else {
        return true;
    };
    if state.overflow.load(Ordering::SeqCst) {
        return false;
    }
    let fields = state.fields.lock().unwrap_or_else(|e| e.into_inner());
    if fields.len() <= baseline_fields {
        return true;
    }
    let needles = state.needles.lock().unwrap_or_else(|e| e.into_inner());
    if needles.is_empty() {
        return true;
    }
    let new_fields = &fields[baseline_fields..];
    !new_fields.is_empty()
        && !new_fields
            .iter()
            .any(|v| needles.iter().any(|s| !s.is_empty() && v.contains(s)))
}

#[tokio::test]
async fn escaped_spawned_secret_detected_retroactively() {
    let _scope = scoped_collector();
    let secret = "fixture-quote-\"-slash-\\-secret";
    let child = tokio::spawn(async move {
        tracing::warn!(value=?secret);
    });
    child.await.unwrap();
    let guard = Guard::new(vec![secret.into()]);
    assert!(!guard.safe_and_observed());
}
#[test]
fn existing_global_subscriber_fails_closed() {
    // install() must refuse when another global subscriber already owns the
    // process. If a prior collector test already claimed the global slot,
    // set_global_default itself fails closed — same contract.
    match tracing::dispatcher::set_global_default(tracing::Dispatch::new(
        tracing_subscriber::registry(),
    )) {
        Ok(()) => assert!(install().is_err()),
        Err(_) => assert!(install().is_err()),
    }
}
fn scoped_collector() -> tracing::dispatcher::DefaultGuard {
    prepare_collector().expect("collector state");
    if let Some(state) = STATE.get() {
        state.overflow.store(false, Ordering::SeqCst);
        state.fields.lock().unwrap_or_else(|e| e.into_inner()).clear();
        state.needles.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }
    tracing::dispatcher::set_default(&DISPATCH.get().expect("collector").clone())
}
#[test]
fn oversized_trace_fails_closed() {
    let _guard = scoped_collector();
    let value = "x".repeat(70000);
    tracing::warn!(value=%value);
    assert!(!Guard::new(vec![]).safe_and_observed());
}
#[test]
fn oversized_secret_fails_closed() {
    let _guard = scoped_collector();
    tracing::warn!(value = "bounded-control");
    let guard = Guard::new(vec!["x".repeat(65537)]);
    assert!(!guard.safe_and_observed());
}
