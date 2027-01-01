//! How the program ends: what runs is told, gets some seconds to finish, and is cut after that.
//! Docker gives ten seconds from the signal, then it kills.

use std::time::Duration;

use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

/// Time for what is running when the program is stopped.
pub const GOODBYE: Duration = Duration::from_secs(6);
/// And for writing down what was cut.
const LAST_WORDS: Duration = Duration::from_secs(1);

#[derive(Clone, Debug, Default)]
pub struct Stopping {
    asked: CancellationToken,
    cut: CancellationToken,
    work: TaskTracker,
}

impl Stopping {
    /// The program shall end. Nothing new is begun from now on.
    pub fn begin(&self) {
        if self.has_begun() {
            return;
        }
        self.asked.cancel();
        let cut = self.cut.clone();
        tokio::spawn(async move {
            tokio::time::sleep(GOODBYE).await;
            cut.cancel();
        });
    }

    /// Begins when the program gets SIGINT (Ctrl+C) or SIGTERM (`docker stop`).
    pub fn begin_at_signal(&self) {
        let own = self.clone();
        tokio::spawn(async move {
            signal().await;
            tracing::info!("asked to stop");
            own.begin();
        });
    }

    pub fn has_begun(&self) -> bool {
        self.asked.is_cancelled()
    }

    pub async fn begun(&self) {
        self.asked.cancelled().await;
    }

    /// Does `work`, which [`Self::finish`] then waits for. `None` when the time was over before it
    /// was done.
    pub async fn finishing<T>(&self, work: impl Future<Output = T>) -> Option<T> {
        tokio::select! {
            done = work => Some(done),
            () = self.cut.cancelled() => None,
        }
    }

    /// Runs `work` in the background, and [`Self::finish`] waits for it.
    pub fn spawn(&self, work: impl Future<Output = ()> + Send + 'static) {
        self.work.spawn(work);
    }

    /// Makes [`Self::finish`] wait for `work`, whoever runs it.
    pub fn track<F: Future>(&self, work: F) -> impl Future<Output = F::Output> + use<F> {
        self.work.track_future(work)
    }

    /// Waits for what is running, but not longer than there is time.
    pub async fn finish(&self) {
        self.begin();
        self.work.close();
        let too_late = async {
            self.cut.cancelled().await;
            tokio::time::sleep(LAST_WORDS).await;
        };
        tokio::select! {
            () = self.work.wait() => {}
            () = too_late => {}
        }
    }
}

async fn signal() {
    let interrupt = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut sent) => drop(sent.recv().await),
            Err(_) => std::future::pending().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        () = interrupt => {}
        () = terminate => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};

    #[tokio::test(start_paused = true)]
    async fn short_work_is_finished_and_long_work_is_cut() {
        let stopping = Stopping::default();
        let done = Arc::new(AtomicU32::new(0));
        for seconds in [2, 60] {
            let (own, done) = (stopping.clone(), done.clone());
            stopping.spawn(async move {
                let work = tokio::time::sleep(Duration::from_secs(seconds));
                match own.finishing(work).await {
                    Some(()) => done.fetch_add(1, Ordering::SeqCst),
                    None => done.fetch_add(100, Ordering::SeqCst),
                };
            });
        }
        let began = tokio::time::Instant::now();
        stopping.finish().await;
        assert_eq!(done.load(Ordering::SeqCst), 101);
        assert_eq!(began.elapsed().as_secs(), GOODBYE.as_secs());
    }
}
