//! Background work: periodic maintenance tasks and a small job queue.
//!
//! Periodic tasks are claimed through a row in `periodic_tasks`, so any number of processes
//! (`axiom serve`, `axiom worker`) can run the scheduler and each task still runs once per
//! interval. Jobs are queued on a Redis stream (`axiom:tasks`) consumed by `axiom worker`. Workers
//! announce themselves in Redis every few seconds; when Redis is not configured or no worker is
//! alive, jobs run in the requesting process instead of waiting in a queue nobody reads.

use std::time::Duration;

use chrono::Utc;
use serde_json::{Value, json};

use crate::{ApiError, AppContext};

/// `(id, interval in seconds)`. Later tasks add their maintenance jobs here (search index,
/// stale locks, collaboration events, history thinning, unreferenced files, archive restores,
/// automatic archiving and deletion, backup reminder) together with a branch in [`run_task`].
pub const PERIODIC_TASKS: &[(&str, i64)] = &[
    ("clear_sessions", 3600),
    ("cleanup_notifications", 86_400),
    ("cleanup_locks", 3600),
    ("search_index", 60),
    ("cleanup_history", 3600),
    ("cleanup_collab_events", 3600),
    ("cleanup_unreferenced_files", 86_400),
    (
        "backup_missing_notification",
        86_400 * crate::backup::BACKUP_REMINDER_DAYS,
    ),
    ("reset_stale_archive_restores", 3600),
    ("auto_archive_and_delete", 3600),
    // Last: without a connection it takes a while.
    ("check_updates", 86_400),
];

/// A run that did not finish within this time is considered crashed and may be retried.
const STALE_SECS: i64 = 3600;
/// Read notifications are kept this long, and those that nobody ever looked at a year.
const NOTIFICATION_RETENTION_DAYS: i64 = 90;
const UNREAD_NOTIFICATION_RETENTION_DAYS: i64 = 365;

const STREAM: &str = "axiom:tasks";
const DEAD_STREAM: &str = "axiom:tasks:dead";
const GROUP: &str = "workers";
const MAX_DELIVERIES: i64 = 5;
/// Sorted set of worker names scored by their last heartbeat (unix seconds).
const WORKERS_KEY: &str = "axiom:workers";
const HEARTBEAT_SECS: u64 = 10;
/// A worker that has not sent a heartbeat for this long is considered gone.
const WORKER_TIMEOUT_SECS: i64 = 30;

/// Run one periodic task now. Returns a short summary.
pub async fn run_task(ctx: &AppContext, id: &str) -> Result<String, ApiError> {
    let pool = &ctx.db.pool;
    Ok(match id {
        "cleanup_locks" => format!(
            "{} expired edit locks removed",
            crate::locks::cleanup(ctx).await?
        ),
        "search_index" => crate::search::run_index(ctx).await?,
        "cleanup_collab_events" => crate::collab::cleanup(ctx).await?,
        "cleanup_unreferenced_files" => crate::file_cleanup::run(ctx).await?,
        "backup_missing_notification" => crate::backup::notify_if_missing(ctx).await?,
        "reset_stale_archive_restores" => crate::archiving::reset_stale_restores(ctx).await?,
        "check_updates" => crate::updates::check(ctx).await?,
        "auto_archive_and_delete" => crate::archiving::auto_archive_and_delete(ctx).await?,
        "cleanup_history" => format!(
            "{} history entries thinned out",
            crate::history::thin(ctx).await?
        ),
        "clear_sessions" => format!(
            "{} expired sessions removed",
            axiom_db::sessions::delete_expired(pool).await?
        ),
        "cleanup_notifications" => format!(
            "{} notifications removed",
            axiom_db::notifications::cleanup(
                pool,
                Utc::now() - chrono::Duration::days(NOTIFICATION_RETENTION_DAYS),
                Utc::now() - chrono::Duration::days(UNREAD_NOTIFICATION_RETENTION_DAYS),
            )
            .await?
        ),
        other => return Err(ApiError::bad_request(format!("Unknown task {other}"))),
    })
}

/// The outcome of `work`, also when it panics: whoever runs many tasks goes on with the next.
async fn guarded<T: Send + 'static>(
    work: impl Future<Output = Result<T, ApiError>> + Send + 'static,
) -> Result<T, ApiError> {
    tokio::spawn(work)
        .await
        .unwrap_or_else(|e| Err(ApiError::internal(format!("the task ended suddenly: {e}"))))
}

/// Run every periodic task that is due (claimed atomically). Returns `(id, outcome)` per run.
pub async fn run_due(ctx: &AppContext) -> Vec<(String, Result<String, String>)> {
    let mut out = Vec::new();
    for (id, interval) in PERIODIC_TASKS {
        if ctx.stopping.has_begun() {
            break;
        }
        match axiom_db::periodic::try_claim(&ctx.db.pool, id, *interval, STALE_SECS).await {
            Ok(true) => {}
            Ok(false) => continue,
            Err(e) => {
                tracing::warn!("periodic task {id}: cannot claim: {e}");
                continue;
            }
        }
        let Some(res) = run_claimed(ctx, id).await else {
            break;
        };
        match &res {
            Ok(summary) => tracing::info!("periodic task {id}: {summary}"),
            Err(e) => tracing::warn!("periodic task {id} failed: {e}"),
        }
        out.push((id.to_string(), res));
    }
    out
}

/// Runs a claimed task and stores how it ended. `None` when the program stopped before it was
/// done; then whoever looks for due tasks next does it again.
async fn run_claimed(ctx: &AppContext, id: &str) -> Option<Result<String, String>> {
    let (own, task) = (ctx.clone(), id.to_string());
    let work = guarded(async move { run_task(&own, &task).await });
    let done = ctx.stopping.finishing(work).await;
    let done = done.map(|res| res.map_err(|e| e.message()));
    let stored = match &done {
        Some(res) => {
            let error = res.as_ref().err().map(String::as_str);
            axiom_db::periodic::finish(&ctx.db.pool, id, error).await
        }
        None => axiom_db::periodic::give_back(&ctx.db.pool, id).await,
    };
    if let Err(e) = stored {
        tracing::warn!("periodic task {id}: how it ended could not be stored: {e}");
    }
    done
}

/// Scheduler loop: checks for due tasks every `tick`, until the program is stopped.
pub fn spawn_scheduler(ctx: AppContext, tick: Duration) {
    let stopping = ctx.stopping.clone();
    stopping.spawn(async move {
        let mut interval = tokio::time::interval(tick);
        loop {
            tokio::select! {
                _ = interval.tick() => {}
                () = ctx.stopping.begun() => return,
            }
            run_due(&ctx).await;
        }
    });
}

pub async fn status_json(ctx: &AppContext) -> Result<Vec<Value>, ApiError> {
    let rows = axiom_db::periodic::list(&ctx.db.pool).await?;
    Ok(PERIODIC_TASKS
        .iter()
        .map(|(id, interval)| {
            let r = rows.iter().find(|r| r.id == *id);
            json!({
                "id": id,
                "interval_seconds": interval,
                "status": r.map(|r| r.status.as_str()).unwrap_or("idle"),
                "started": r.and_then(|r| r.started),
                "completed": r.and_then(|r| r.completed),
                "last_success": r.and_then(|r| r.last_success),
                "last_error": r.and_then(|r| r.last_error.clone()),
            })
        })
        .collect())
}

/// Queue a periodic task to run now (admin "run now"). Unknown ids are refused.
pub async fn run_now(ctx: &AppContext, id: &str) -> Result<(), ApiError> {
    if !PERIODIC_TASKS.iter().any(|(t, _)| *t == id) {
        return Err(ApiError::not_found());
    }
    if !axiom_db::periodic::try_claim(&ctx.db.pool, id, 0, STALE_SECS).await? {
        return Err(ApiError::conflict("The task is running already."));
    }
    enqueue(ctx, json!({"type": "periodic", "id": id})).await
}

// ---- job queue ----

/// Queue a job (`{"type": "periodic", "id": …}`; later tasks add job types to [`run_job`]).
/// Without Redis, or when no `axiom worker` is alive to read the queue, the job runs right away
/// in the background of this process.
pub async fn enqueue(ctx: &AppContext, job: Value) -> Result<(), ApiError> {
    if let Some(cm) = &ctx.redis {
        let mut cm = cm.clone();
        if !worker_alive(&mut cm).await {
            tracing::debug!("no worker alive, running job in this process");
            spawn_local_job(ctx, job);
            return Ok(());
        }
        let res: redis::RedisResult<String> = redis::cmd("XADD")
            .arg(STREAM)
            .arg("*")
            .arg("job")
            .arg(job.to_string())
            .query_async(&mut cm)
            .await;
        if res.is_ok() {
            return Ok(());
        }
    }
    spawn_local_job(ctx, job);
    Ok(())
}

fn spawn_local_job(ctx: &AppContext, job: Value) {
    let ctx = ctx.clone();
    ctx.stopping.clone().spawn(async move {
        if let Err(e) = run_job(&ctx, &job).await {
            tracing::warn!("job failed: {}", e.message());
        }
    });
}

/// True when at least one worker sent a heartbeat recently.
async fn worker_alive(cm: &mut redis::aio::ConnectionManager) -> bool {
    let since = Utc::now().timestamp() - WORKER_TIMEOUT_SECS;
    let count: redis::RedisResult<i64> = redis::cmd("ZCOUNT")
        .arg(WORKERS_KEY)
        .arg(since)
        .arg("+inf")
        .query_async(cm)
        .await;
    count.map(|n| n > 0).unwrap_or(false)
}

/// Announce this worker every few seconds (independent of how long a job takes) and drop
/// entries of workers that stopped long ago.
fn spawn_heartbeat(mut cm: redis::aio::ConnectionManager, consumer: String) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(HEARTBEAT_SECS));
        loop {
            tick.tick().await;
            let now = Utc::now().timestamp();
            let _: redis::RedisResult<i64> = redis::cmd("ZADD")
                .arg(WORKERS_KEY)
                .arg(now)
                .arg(&consumer)
                .query_async(&mut cm)
                .await;
            let _: redis::RedisResult<i64> = redis::cmd("ZREMRANGEBYSCORE")
                .arg(WORKERS_KEY)
                .arg("-inf")
                .arg(now - 10 * WORKER_TIMEOUT_SECS)
                .query_async(&mut cm)
                .await;
        }
    });
}

pub async fn run_job(ctx: &AppContext, job: &Value) -> Result<(), ApiError> {
    match job.get("type").and_then(Value::as_str) {
        Some("periodic") => {
            let id = job.get("id").and_then(Value::as_str).unwrap_or_default();
            match run_claimed(ctx, id).await {
                Some(Err(e)) => Err(ApiError::internal(e)),
                // What was cut is due, so the scheduler does it.
                Some(Ok(_)) | None => Ok(()),
            }
        }
        _ => Err(ApiError::bad_request("Unknown job")),
    }
}

/// Consume the queue until the program is stopped (`axiom worker`), one job at a time. Jobs that were
/// not finished within [`STALE_SECS`] are tried again by whoever sees them first; after several
/// deliveries they move to a dead-letter stream.
pub async fn run_worker(ctx: AppContext, consumer: String) -> anyhow::Result<()> {
    let (Some(shared), Some(url)) = (ctx.redis.clone(), ctx.settings.redis_url.clone()) else {
        tracing::warn!("worker: no Redis configured, only periodic tasks run");
        ctx.stopping.begun().await;
        return Ok(());
    };
    // The blocking queue reads get a connection of their own: on the shared (multiplexed)
    // connection they would hold back every other command of this process, the heartbeat too.
    let mut cm = redis::aio::ConnectionManager::new(redis::Client::open(url)?).await?;
    let _: redis::RedisResult<String> = redis::cmd("XGROUP")
        .arg("CREATE")
        .arg(STREAM)
        .arg(GROUP)
        .arg("$")
        .arg("MKSTREAM")
        .query_async(&mut cm)
        .await;
    // Announce the worker only once the consumer group exists, so queued jobs are never lost.
    spawn_heartbeat(shared, consumer.clone());
    while !ctx.stopping.has_begun() {
        // Reclaim jobs another worker started but never acknowledged.
        let claimed: redis::RedisResult<Value> = redis_json(
            redis::cmd("XAUTOCLAIM")
                .arg(STREAM)
                .arg(GROUP)
                .arg(&consumer)
                .arg(STALE_SECS * 1000)
                .arg("0")
                .arg("COUNT")
                .arg(1),
            &mut cm,
        )
        .await;
        let mut entries = claimed
            .ok()
            .map(|v| stream_entries(&v[1]))
            .unwrap_or_default();
        if entries.is_empty() {
            let read: redis::RedisResult<Value> = redis_json(
                redis::cmd("XREADGROUP")
                    .arg("GROUP")
                    .arg(GROUP)
                    .arg(&consumer)
                    .arg("COUNT")
                    .arg(1)
                    // Short enough for a program that is asked to stop.
                    .arg("BLOCK")
                    .arg(2000)
                    .arg("STREAMS")
                    .arg(STREAM)
                    .arg(">"),
                &mut cm,
            )
            .await;
            match read {
                Ok(v) => {
                    entries = v
                        .as_array()
                        .and_then(|s| s.first())
                        .map(|s| stream_entries(&s[1]))
                        .unwrap_or_default()
                }
                Err(e) => {
                    tracing::warn!("worker: read failed: {e}");
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    continue;
                }
            }
        }
        for (id, job) in entries {
            let deliveries = delivery_count(&mut cm, &id).await;
            match run_job(&ctx, &job).await {
                Ok(()) => {}
                Err(e) if deliveries < MAX_DELIVERIES => {
                    tracing::warn!(
                        "worker: job {id} failed (attempt {deliveries}): {}",
                        e.message()
                    );
                    continue;
                }
                Err(e) => {
                    tracing::error!("worker: job {id} gave up: {}", e.message());
                    let _: redis::RedisResult<String> = redis::cmd("XADD")
                        .arg(DEAD_STREAM)
                        .arg("*")
                        .arg("job")
                        .arg(job.to_string())
                        .query_async(&mut cm)
                        .await;
                }
            }
            let _: redis::RedisResult<i64> = redis::cmd("XACK")
                .arg(STREAM)
                .arg(GROUP)
                .arg(&id)
                .query_async(&mut cm)
                .await;
        }
    }
    Ok(())
}

/// Run a command and convert the reply to JSON for easy navigation.
async fn redis_json(
    cmd: &mut redis::Cmd,
    cm: &mut redis::aio::ConnectionManager,
) -> redis::RedisResult<Value> {
    let v: redis::Value = cmd.query_async(cm).await?;
    Ok(to_json(&v))
}

fn to_json(v: &redis::Value) -> Value {
    match v {
        redis::Value::Nil => Value::Null,
        redis::Value::Int(i) => json!(i),
        redis::Value::BulkString(b) => json!(String::from_utf8_lossy(b)),
        redis::Value::SimpleString(s) => json!(s),
        redis::Value::Array(a) | redis::Value::Set(a) => {
            Value::Array(a.iter().map(to_json).collect())
        }
        redis::Value::Map(m) => Value::Array(
            m.iter()
                .flat_map(|(k, v)| [to_json(k), to_json(v)])
                .collect(),
        ),
        _ => Value::Null,
    }
}

/// `[[id, [field, value, …]], …]` → `(id, job)`.
fn stream_entries(v: &Value) -> Vec<(String, Value)> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| {
            let id = e.get(0)?.as_str()?.to_string();
            let fields = e.get(1)?.as_array()?;
            let pos = fields.iter().position(|f| f == "job")?;
            let job = serde_json::from_str(fields.get(pos + 1)?.as_str()?).ok()?;
            Some((id, job))
        })
        .collect()
}

async fn delivery_count(cm: &mut redis::aio::ConnectionManager, id: &str) -> i64 {
    let v: redis::RedisResult<Value> = redis_json(
        redis::cmd("XPENDING")
            .arg(STREAM)
            .arg(GROUP)
            .arg(id)
            .arg(id)
            .arg(1),
        cm,
    )
    .await;
    v.ok()
        .and_then(|v| v.get(0).and_then(|e| e.get(3)).and_then(Value::as_i64))
        .unwrap_or(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_panic_is_a_failed_task() {
        assert!(guarded(async { Ok(1) }).await.is_ok());
        let broken = async |list: Vec<i32>| Ok(list[0]);
        assert!(guarded(broken(Vec::new())).await.is_err());
    }
}
