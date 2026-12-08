//! Bounded latest-only local transcript preparation. This is a Pharos-specific
//! worker, not a copy of Codex's frame scheduling implementation.
use std::sync::{Arc, Condvar, Mutex};
use serde_json::Value;
use crate::tui_conversation::{RenderedTranscript, TranscriptCache, TranscriptState};
use crate::tui_style::{apply_palette, PaletteSnapshot};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PrepareKey {
    pub(crate) scope: String,
    pub(crate) generation: u64,
    pub(crate) revision: u64,
    pub(crate) width: u16,
    pub(crate) theme: u64,
    pub(crate) fold: u64,
}
struct Job { key: PrepareKey, rows: Arc<[Value]>, state: TranscriptState, palette: PaletteSnapshot, ticket: u64 }
struct State { pending: Option<Job>, result: Option<(PrepareKey, u64, Result<Arc<RenderedTranscript>, String>)>, ticket: u64, epoch: u64, closed: bool }
struct Shared { state: Mutex<State>, wake: Condvar,
    #[cfg(test)] hook: Option<Arc<dyn Fn() + Send + Sync>>,
    #[cfg(test)] counts: Mutex<(usize, usize, usize)>,
}
pub(crate) struct HistoryPrepare { shared: Arc<Shared> }
impl HistoryPrepare {
    pub(crate) fn new() -> Self { Self::start(#[cfg(test)] None) }
    #[cfg(test)]
    pub(crate) fn with_hook(hook: Arc<dyn Fn() + Send + Sync>) -> Self { Self::start(Some(hook)) }
    fn start(#[cfg(test)] hook: Option<Arc<dyn Fn() + Send + Sync>>) -> Self {
        let shared = Arc::new(Shared { state: Mutex::new(State { pending: None, result: None, ticket: 0, epoch: 0, closed: false }), wake: Condvar::new(), #[cfg(test)] hook, #[cfg(test)] counts: Mutex::new((0,0,0)) });
        let worker = Arc::clone(&shared);
        std::thread::spawn(move || {
            let mut cache = TranscriptCache::default();
            let mut prior: Option<(String, u64, u64, Arc<[Value]>)> = None;
            let mut worker_epoch = 0u64;
            loop {
            let (job, epoch) = {
                let mut state = worker.state.lock().unwrap_or_else(|e| e.into_inner());
                while state.pending.is_none() && !state.closed && state.epoch == worker_epoch { state = worker.wake.wait(state).unwrap_or_else(|e| e.into_inner()); }
                if state.closed { return; }
                (state.pending.take(), state.epoch)
            };
            if epoch != worker_epoch { cache.clear(); prior = None; worker_epoch = epoch; }
            let Some(job) = job else { continue; };
            #[cfg(test)]
            if let Some(hook) = &worker.hook { hook(); }
            apply_palette(job.palette);
            let cancelled = || {
                let state = worker.state.lock().unwrap_or_else(|e| e.into_inner());
                state.closed || state.epoch != epoch || state.pending.as_ref().is_some_and(|pending| {
                    pending.key.scope != job.key.scope || pending.key.generation != job.key.generation ||
                    pending.key.width != job.key.width || pending.key.theme != job.key.theme || pending.key.fold != job.key.fold
                })
            };
            let same_scope = prior.as_ref().is_some_and(|(scope, generation, _, _)| *scope == job.key.scope && *generation == job.key.generation);
            let same_revision = prior.as_ref().is_some_and(|(_, _, revision, _)| same_scope && *revision == job.key.revision);
            let mut seen = std::collections::HashSet::new();
            let valid_ids = job.rows.iter().all(|row| row.get("turnId").and_then(Value::as_str).filter(|id| !id.is_empty()).is_some_and(|id| seen.insert(id)));
            let mut incremental = same_scope && !same_revision && valid_ids;
            if incremental {
                let old = &prior.as_ref().unwrap().3;
                incremental = job.rows.len() >= old.len() && old.iter().zip(job.rows.iter()).all(|(a,b)| {
                    a.get("turnId").and_then(Value::as_str).filter(|id| !id.is_empty()) == b.get("turnId").and_then(Value::as_str).filter(|id| !id.is_empty()) && a.get("turnId").and_then(Value::as_str).is_some()
                });
                if incremental {
                    for (i, row) in job.rows.iter().enumerate() {
                        if cancelled() { incremental = false; break; }
                        if old.get(i) != Some(row) && !matches!(cache.upsert_turn(row, job.key.revision), Ok(true)) { incremental = false; break; }
                    }
                }
            }
            #[cfg(test)] { let mut counts=worker.counts.lock().unwrap(); if same_revision { counts.2+=1; } else if incremental { counts.1+=1; } else { counts.0+=1; } }
            let prepared = if cancelled() { Ok(false) } else if same_revision || incremental { Ok(true) } else { cache.replace_turns_cancelable(&job.rows, &cancelled) };
            let outcome = prepared.and_then(|ready| {
                if !ready || cancelled() { return Ok(None); }
                cache.render_cancelable(&job.state, job.key.width, job.key.theme, &cancelled);
                if cancelled() { return Ok(None); }
                cache.prepared_arc().map(Some).ok_or_else(|| "History unavailable".to_owned())
            });
            if outcome.as_ref().is_ok_and(|value| value.is_some()) {
                prior = Some((job.key.scope.clone(), job.key.generation, job.key.revision, Arc::clone(&job.rows)));
            } else {
                cache.clear(); prior = None;
            }
            let mut state = worker.state.lock().unwrap_or_else(|e| e.into_inner());
            let (old, discarded) = if !state.closed && state.ticket == job.ticket {
                match outcome {
                    Ok(Some(value)) => (state.result.replace((job.key, job.ticket, Ok(value))), None),
                    Err(error) => (state.result.replace((job.key, job.ticket, Err(error))), None),
                    Ok(None) => (None, None),
                }
            } else { (None, Some(outcome)) };
            drop(state);
            drop(old); drop(discarded);
        }});
        Self { shared }
    }
    pub(crate) fn request(&self, key: PrepareKey, rows: Arc<[Value]>, state: TranscriptState, palette: PaletteSnapshot) {
        let mut shared = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        shared.ticket = shared.ticket.wrapping_add(1);
        let ticket = shared.ticket;
        let old_result = shared.result.take();
        let old_pending = shared.pending.replace(Job { key, rows, state, palette, ticket });
        self.shared.wake.notify_one();
        drop(shared); drop(old_result); drop(old_pending);
    }
    pub(crate) fn invalidate(&self) {
        let mut shared = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        shared.ticket = shared.ticket.wrapping_add(1);
        shared.epoch = shared.epoch.wrapping_add(1);
        let pending = shared.pending.take(); let result = shared.result.take();
        self.shared.wake.notify_one();
        drop(shared); drop(pending); drop(result);
    }
    pub(crate) fn poll(&self, current: &PrepareKey) -> Option<Result<Arc<RenderedTranscript>, String>> {
        let mut shared = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        let result = shared.result.take();
        let ticket = shared.ticket;
        drop(shared);
        let (key, result_ticket, result) = result?;
        (result_ticket == ticket && &key == current).then_some(result)
    }
}
impl Drop for HistoryPrepare {
    fn drop(&mut self) {
        let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        state.closed = true; let pending = state.pending.take(); let result = state.result.take();
        self.shared.wake.notify_one();
        drop(state); drop(pending); drop(result);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::time::{Duration, Instant};

    fn key() -> PrepareKey { PrepareKey { scope: "local/session".into(), generation: 1, revision: 1, width: 40, theme: 1, fold: 1 } }
    fn rows(s: &str) -> Arc<[Value]> { vec![json!({"turnId":"one","parts":[{"type":"text","text":s}]})].into() }
    fn wait(worker: &HistoryPrepare, key: &PrepareKey) -> Arc<RenderedTranscript> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(result) = worker.poll(key) { return result.unwrap(); }
            assert!(Instant::now() < deadline, "history worker did not finish");
            std::thread::yield_now();
        }
    }
    #[test]
    fn latest_request_wins_and_reuses_arc_snapshot() {
        let worker=HistoryPrepare::new(); let state=TranscriptState::default(); let snapshot=rows("latest");
        let palette=crate::tui_style::palette_snapshot(); let old=key(); let mut latest=old.clone(); latest.revision=2;
        worker.request(old.clone(),rows("old"),state.clone(),palette);
        worker.request(latest.clone(),Arc::clone(&snapshot),state.clone(),palette);
        let rendered=wait(&worker,&latest);
        assert!(rendered.text.to_string().contains("latest"));
        assert!(!rendered.text.to_string().contains("old"));
        assert!(worker.poll(&old).is_none());
        assert!(Arc::strong_count(&snapshot) <= 3);
    }
    #[test]
    fn in_flight_job_cannot_publish_after_replacement_or_invalidation() {
        use std::sync::{Barrier, atomic::{AtomicBool, Ordering}};
        for invalidate in [false, true] {
            let entered=Arc::new(Barrier::new(2)); let release=Arc::new(Barrier::new(2));
            let first=Arc::new(AtomicBool::new(true));
            let hook={ let entered=Arc::clone(&entered); let release=Arc::clone(&release); let first=Arc::clone(&first);
                Arc::new(move || { if first.swap(false,Ordering::SeqCst) { entered.wait(); release.wait(); } }) };
            let worker=HistoryPrepare::start(Some(hook)); let state=TranscriptState::default();
            let palette=crate::tui_style::palette_snapshot(); let old=key(); let mut latest=old.clone(); latest.revision=2;
            worker.request(old.clone(),rows("old private"),state.clone(),palette);
            entered.wait(); // The worker has taken the old job; it cannot have published.
            if invalidate { worker.invalidate(); }
            worker.request(latest.clone(),rows("latest"),state.clone(),palette);
            release.wait();
            let result=wait(&worker,&latest);
            let text=result.text.to_string();
            assert!(text.contains("latest") && !text.contains("old private"));
            assert!(worker.poll(&old).is_none());
        }
    }
    #[test]
    fn invalidation_and_all_key_fields_reject_stale_results() {
        let worker=HistoryPrepare::new(); let state=TranscriptState::default(); let palette=crate::tui_style::palette_snapshot(); let original=key();
        for variant in 0..6 {
            worker.request(original.clone(),rows("private"),state.clone(),palette);
            let deadline=Instant::now()+Duration::from_secs(5);
            while worker.shared.state.lock().unwrap().result.is_none() {
                assert!(Instant::now()<deadline); std::thread::yield_now();
            }
            let mut changed=original.clone();
            match variant { 0=>changed.scope="other".into(), 1=>changed.generation+=1, 2=>changed.revision+=1, 3=>changed.width+=1, 4=>changed.theme+=1, _=>changed.fold+=1 }
            assert!(worker.poll(&changed).is_none());
        }
        worker.request(original.clone(),rows("private"),state,palette); worker.invalidate();
        assert!(worker.poll(&original).is_none());
        let guard=worker.shared.state.lock().unwrap(); assert!(guard.pending.is_none() && guard.result.is_none());
    }
    #[test]
    fn stream_updates_and_layout_changes_reuse_worker_cache() {
        let worker=HistoryPrepare::new(); let state=TranscriptState::default(); let palette=crate::tui_style::palette_snapshot(); let mut k=key();
        let first: Arc<[Value]> = vec![json!({"turnId":"one","parts":[{"type":"text","text":"unchanged"}]}),json!({"turnId":"two","parts":[{"type":"text","text":"first"}]})].into();
        worker.request(k.clone(),Arc::clone(&first),state.clone(),palette); drop(wait(&worker,&k));
        for n in 2..5 {
            k.revision=n; let updated: Arc<[Value]>=vec![first[0].clone(),json!({"turnId":"two","parts":[{"type":"text","text":format!("partial {n}")}]})].into();
            worker.request(k.clone(),updated,state.clone(),palette); let result=wait(&worker,&k); assert!(result.text.to_string().contains(&format!("partial {n}")));
        }
        k.width=30; k.theme=2; k.fold=2; let current=worker.shared.state.lock().unwrap().ticket; assert!(current>0);
        let updated: Arc<[Value]>=vec![first[0].clone(),json!({"turnId":"two","parts":[{"type":"text","text":"partial 4"}]})].into();
        worker.request(k.clone(),updated,state,palette); drop(wait(&worker,&k));
        assert_eq!(*worker.shared.counts.lock().unwrap(),(1,3,1));
    }
    #[test]
    fn duplicate_appended_turn_forces_full_replacement_and_preserves_both() {
        let worker=HistoryPrepare::new(); let state=TranscriptState::default(); let palette=crate::tui_style::palette_snapshot(); let mut k=key();
        let row=json!({"turnId":"same","parts":[{"type":"text","text":"duplicate marker"}]});
        worker.request(k.clone(),vec![row.clone()].into(),state.clone(),palette); drop(wait(&worker,&k));
        k.revision+=1; worker.request(k.clone(),vec![row.clone(),row].into(),state,palette);
        let result=wait(&worker,&k); assert_eq!(result.text.to_string().matches("duplicate marker").count(),2);
        assert_eq!(*worker.shared.counts.lock().unwrap(),(2,0,0));
    }
    #[test]
    fn palette_snapshot_reaches_worker_thread() {
        crate::tui_style::configure(Some("nord")).unwrap();
        let expected=crate::tui_style::reasoning(); let palette=crate::tui_style::palette_snapshot();
        crate::tui_style::configure(Some("mocha")).unwrap();
        let worker=HistoryPrepare::new(); let state=TranscriptState::default(); let k=key();
        worker.request(k.clone(),vec![json!({"turnId":"one","parts":[{"type":"reasoning","text":"snapshot"}]})].into(),state.clone(),palette);
        let rendered=wait(&worker,&k);
        assert!(rendered.text.lines.iter().any(|line| line.style.fg == expected.fg));
    }
}
