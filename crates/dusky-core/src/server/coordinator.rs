use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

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
    pub fn new() -> Self {
        Self {
            lock: Arc::new(Mutex::new(())),
        }
    }

    pub fn default_shared() -> &'static Self {
        static SHARED: OnceLock<ExecutionCoordinator> = OnceLock::new();
        SHARED.get_or_init(ExecutionCoordinator::new)
    }

    pub fn lock(&self) -> MutexGuard<'_, ()> {
        self.lock.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn as_mutex(&self) -> &Mutex<()> {
        &self.lock
    }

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
        let _guard_b = b.lock();
    }
}
