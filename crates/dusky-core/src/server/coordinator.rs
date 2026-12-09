//! Instance-scoped execution coordinator replacing the process-global `EXECUTION_CONTROL` mutex.

use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

/// Coordinates execution slot admission, capacity changes, task starts, and queue dispatch.
///
/// Each [`super::HttpServer`] owns its own `ExecutionCoordinator` instance so independent server
/// instances (including concurrent tests and multi-workspace setups) never serialise on global
/// state. Stateless helper methods that do not receive an `&HttpServer` fall back to
/// [`ExecutionCoordinator::default_shared`].
#[derive(Clone, Debug)]
pub struct ExecutionCoordinator {
    lock: Arc<Mutex<()>>,
}

impl Default for ExecutionCoordinator {
    fn default() -> Self {
        Self::new()
    }
}

impl ExecutionCoordinator {
    /// Create a new isolated coordinator instance.
    pub fn new() -> Self {
        Self {
            lock: Arc::new(Mutex::new(())),
        }
    }

    /// Process-wide fallback coordinator for stateless `HttpServer::handle_request_*` helpers.
    pub fn default_shared() -> &'static Self {
        static SHARED: OnceLock<ExecutionCoordinator> = OnceLock::new();
        SHARED.get_or_init(ExecutionCoordinator::new)
    }

    /// Acquire the coordinator mutex, recovering cleanly from poison if a previous holder panicked.
    pub fn lock(&self) -> MutexGuard<'_, ()> {
        self.lock.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Borrow the underlying `Mutex<()>` (e.g. for `reaper::spawn_reaper_thread`).
    pub fn as_mutex(&self) -> &Mutex<()> {
        &self.lock
    }

    /// Clone the underlying `Arc<Mutex<()>>` for passing into background reaper or worker threads.
    pub fn clone_arc(&self) -> Arc<Mutex<()>> {
        Arc::clone(&self.lock)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_execution_coordinator_instances_are_independent() {
        let a = ExecutionCoordinator::new();
        let b = ExecutionCoordinator::new();
        let _guard_a = a.lock();
        // Locking `b` while `a` is held must not deadlock.
        let _guard_b = b.lock();
    }
}
