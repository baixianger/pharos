//! Test-only trace detector: retains match flags, never captured fields.
use std::{
    fmt,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};
use tracing::{
    Event, Subscriber,
    field::{Field, Visit},
    span::{Attributes, Id, Record},
};
use tracing_subscriber::{
    Layer,
    filter::LevelFilter,
    layer::{Context, SubscriberExt},
};
#[derive(Default)]
struct State {
    needles: Mutex<Vec<String>>,
    found: AtomicBool,
    spans: AtomicUsize,
}
struct Detector(Arc<State>);
struct Visitor<'a>(&'a State);
impl Visit for Visitor<'_> {
    fn record_debug(&mut self, _: &Field, value: &dyn fmt::Debug) {
        let text = format!("{value:?}");
        if self
            .0
            .needles
            .lock()
            .unwrap()
            .iter()
            .any(|n| !n.is_empty() && text.contains(n))
        {
            self.0.found.store(true, Ordering::Relaxed)
        }
    }
}
impl<S: Subscriber> Layer<S> for Detector {
    fn on_new_span(&self, attrs: &Attributes<'_>, _: &Id, _: Context<'_, S>) {
        self.0.spans.fetch_add(1, Ordering::Relaxed);
        attrs.record(&mut Visitor(&self.0))
    }
    fn on_record(&self, _: &Id, record: &Record<'_>, _: Context<'_, S>) {
        record.record(&mut Visitor(&self.0))
    }
    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        event.record(&mut Visitor(&self.0))
    }
}
pub(super) struct Guard(Arc<State>);
impl Guard {
    pub(super) fn new() -> Self {
        Self(Arc::new(State::default()))
    }
    pub(super) fn add(&self, s: String) {
        self.0.needles.lock().unwrap().push(s)
    }
    pub(super) fn dispatch(&self) -> tracing::Dispatch {
        tracing::Dispatch::new(
            tracing_subscriber::registry()
                .with(Detector(self.0.clone()))
                .with(LevelFilter::TRACE),
        )
    }
    pub(super) fn safe(&self) -> bool {
        !self.0.found.load(Ordering::Relaxed) && self.0.spans.load(Ordering::Relaxed) > 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn detects_synthetic_leak_without_retaining_it() {
        let guard = Guard::new();
        guard.add("SYNTHETIC_GUARD_MARKER_739".to_owned());
        tracing::dispatcher::with_default(&guard.dispatch(), || {
            let _span = tracing::trace_span!("guard_negative").entered();
            tracing::trace!(field = "SYNTHETIC_GUARD_MARKER_739");
        });
        assert!(!guard.safe());
    }
}
