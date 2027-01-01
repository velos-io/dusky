use std::sync::{Arc, OnceLock, RwLock, RwLockReadGuard, RwLockWriteGuard};

#[derive(Clone, Debug)]
pub struct ExecutionCoordinator {
    lock: Arc<RwLock<()>>,
}

impl Default for ExecutionCoordinator {
    fn default() -> Self {
        Self::new()
    }
}

impl ExecutionCoordinator {
    pub fn new() -> Self {
        Self {
            lock: Arc::new(RwLock::new(())),
        }
    }

    pub fn default_shared() -> &'static Self {
        static SHARED: OnceLock<ExecutionCoordinator> = OnceLock::new();
        SHARED.get_or_init(ExecutionCoordinator::new)
    }

    pub fn read(&self) -> RwLockReadGuard<'_, ()> {
        self.lock.read().unwrap_or_else(|e| e.into_inner())
    }

    pub fn write(&self) -> RwLockWriteGuard<'_, ()> {
        self.lock.write().unwrap_or_else(|e| e.into_inner())
    }

    pub fn lock(&self) -> RwLockWriteGuard<'_, ()> {
        self.write()
    }

    pub fn as_rwlock(&self) -> &RwLock<()> {
        &self.lock
    }

    pub fn clone_arc(&self) -> Arc<RwLock<()>> {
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

    #[test]
    fn test_execution_coordinator_allows_concurrent_reads_and_blocks_writes() {
        let coord = ExecutionCoordinator::new();
        let _r1 = coord.read();
        let _r2 = coord.read();
        assert!(coord.as_rwlock().try_write().is_err());
    }
}
