//! How events reach plugins: each plugin has a queue and gets its events one after the other, in
//! the order in which they happened.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use axiom_core::AppContext;
use axiom_core::events::{self, Event};
use serde_json::Value;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::mpsc;
use tokio::time::Instant;
use uuid::Uuid;

use crate::registry::{PluginBackend, PluginRegistry};

/// Most events that wait for one plugin, for example while it does not answer.
const QUEUE: usize = 10_000;
/// How often one object may be announced while somebody types in it.
const LIVE_INTERVAL: Duration = Duration::from_secs(30);

/// Delivers the events of this process and of the worker to the plugins that want them.
pub fn spawn(registry: &Arc<PluginRegistry>, ctx: &AppContext) {
    let mut events = ctx.events.subscribe();
    tokio::spawn(events::receive(ctx.clone()));
    let enabled = registry
        .plugins
        .iter()
        .enumerate()
        .filter(|(_, p)| p.enabled);
    let mut queues: Vec<(usize, mpsc::Sender<Event>)> = Vec::new();
    for (i, _) in enabled {
        let (queue, waiting) = mpsc::channel(QUEUE);
        tokio::spawn(work(registry.clone(), i, ctx.clone(), waiting));
        queues.push((i, queue));
    }
    let registry = registry.clone();
    tokio::spawn(async move {
        let mut live = LiveEdits::default();
        loop {
            let ready = tokio::select! {
                event = events.recv() => match event {
                    Ok(event) => live.take(event, Instant::now()),
                    Err(RecvError::Lagged(n)) => {
                        tracing::warn!("plugins fell behind, {n} events dropped");
                        continue;
                    }
                    Err(RecvError::Closed) => return,
                },
                () = tokio::time::sleep_until(live.next()) => live.due(Instant::now()),
            };
            for event in ready {
                for (i, queue) in &queues {
                    let manifest = &registry.plugins[*i].manifest;
                    if manifest.wants(&event.kind) && queue.try_send(event.clone()).is_err() {
                        tracing::warn!(plugin = %manifest.name, "too many events wait, {} dropped", event.kind);
                    }
                }
            }
        }
    });
}

/// Gives a plugin its events. Each runs in a task of its own, so that a panic ends only that one.
async fn work(
    registry: Arc<PluginRegistry>,
    plugin: usize,
    ctx: AppContext,
    mut waiting: mpsc::Receiver<Event>,
) {
    let plugin = &registry.plugins[plugin];
    let name = &plugin.manifest.name;
    if let PluginBackend::Builtin(b) = &plugin.backend {
        let _ = tokio::spawn(b.on_start(ctx.clone())).await;
    }
    while let Some(event) = waiting.recv().await {
        match &plugin.backend {
            PluginBackend::Builtin(b) => {
                let _ = tokio::spawn(b.on_event(ctx.clone(), event)).await;
            }
            PluginBackend::Wasm(w) if w.has_on_event => {
                let value = serde_json::to_value(&event).unwrap_or(Value::Null);
                if let Err(e) = w.call("on_event", value, None).await {
                    tracing::warn!(plugin = %name, "on_event failed: {e}");
                }
            }
            PluginBackend::Sidecar(s) => {
                let value = serde_json::to_value(&event).unwrap_or(Value::Null);
                s.send_event(&ctx, &value).await;
            }
            _ => {}
        }
    }
}

/// What was changed: kind of event, project and object.
type Edited = (String, Option<Uuid>, Option<String>);

/// An object in which somebody types.
struct LiveEdit {
    announced: Instant,
    /// The last change since then.
    waiting: Option<Event>,
}

/// Holds back live edits, which come with every few letters: plugins hear of the first one, then of
/// the last state every [`LIVE_INTERVAL`], and in any case of the end.
#[derive(Default)]
struct LiveEdits(HashMap<Edited, LiveEdit>);

impl LiveEdits {
    /// The events that are to be delivered now that `event` has happened.
    fn take(&mut self, event: Event, now: Instant) -> Vec<Event> {
        if event.data["live"] != Value::Bool(true) {
            // What was typed before comes first: nobody expects changes of a deleted finding.
            let mut ready = self.release(|e, _| e.project_id == event.project_id, now);
            ready.push(event);
            return ready;
        }
        let edited = (
            event.kind.clone(),
            event.project_id,
            event.object_id.clone(),
        );
        if let Some(edit) = self.0.get_mut(&edited)
            && now < edit.announced + LIVE_INTERVAL
        {
            edit.waiting = Some(event);
            return Vec::new();
        }
        let edit = LiveEdit {
            announced: now,
            waiting: None,
        };
        self.0.insert(edited, edit);
        vec![event]
    }

    /// When [`Self::due`] has something to do.
    fn next(&self) -> Instant {
        let first = self.0.values().map(|e| e.announced).min();
        first.unwrap_or_else(|| Instant::now() + LIVE_INTERVAL) + LIVE_INTERVAL
    }

    /// The events whose time has come. Objects that nobody changed since are forgotten.
    fn due(&mut self, now: Instant) -> Vec<Event> {
        let over = |edit: &LiveEdit| edit.announced + LIVE_INTERVAL <= now;
        self.0.retain(|_, e| e.waiting.is_some() || !over(e));
        self.release(|_, announced| announced + LIVE_INTERVAL <= now, now)
    }

    fn release(&mut self, which: impl Fn(&Event, Instant) -> bool, now: Instant) -> Vec<Event> {
        let mut ready = Vec::new();
        for edit in self.0.values_mut() {
            if let Some(event) = edit.waiting.take_if(|e| which(e, edit.announced)) {
                edit.announced = now;
                ready.push(event);
            }
        }
        ready.sort_by_key(|e| e.timestamp);
        ready
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn event(kind: &str, object: &str, n: i64) -> Event {
        Event {
            kind: kind.into(),
            project_id: Some(Uuid::nil()),
            object_id: Some(object.into()),
            user_id: None,
            timestamp: chrono::DateTime::from_timestamp(n, 0).unwrap(),
            data: if kind == "finding.updated" {
                json!({"live": true})
            } else {
                json!({})
            },
        }
    }

    fn seconds(events: Vec<Event>) -> Vec<i64> {
        events.iter().map(|e| e.timestamp.timestamp()).collect()
    }

    #[test]
    fn typing_is_announced_at_intervals_and_at_its_end() {
        let start = Instant::now();
        let at = |s: i64| start + Duration::from_secs(s as u64);
        let mut live = LiveEdits::default();
        let mut announced = Vec::new();
        for s in 0..70 {
            if live.next() <= at(s) {
                announced.extend(seconds(live.due(at(s))));
            }
            announced.extend(seconds(live.take(event("finding.updated", "a", s), at(s))));
        }
        assert_eq!(announced, [0, 29, 59]);
        assert_eq!(live.next(), at(90));
        assert_eq!(seconds(live.due(at(90))), [69]);
        assert_eq!(seconds(live.due(at(120))), Vec::<i64>::new());
        assert!(live.0.is_empty());
    }

    #[test]
    fn what_was_typed_comes_before_what_happens_next() {
        let now = Instant::now();
        let mut live = LiveEdits::default();
        assert_eq!(live.take(event("finding.updated", "a", 1), now).len(), 1);
        assert_eq!(live.take(event("finding.updated", "b", 2), now).len(), 1);
        assert_eq!(live.take(event("finding.updated", "b", 3), now).len(), 0);
        assert_eq!(live.take(event("finding.updated", "a", 4), now).len(), 0);
        assert_eq!(live.take(event("finding.updated", "a", 5), now).len(), 0);
        let after = live.take(event("finding.deleted", "a", 6), now);
        assert_eq!(seconds(after), [3, 5, 6]);
    }
}
