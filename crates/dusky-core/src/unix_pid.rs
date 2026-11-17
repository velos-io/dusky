//! Validated Unix process identifiers for safe `kill(2)` / `getpgid(2)` usage.

/// A process ID safe to pass to `kill(2)` and `getpgid(2)` (`2..=i32::MAX`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct UnixPid(i32);

impl UnixPid {
    /// Minimum assignable PID (`0` and `1` are reserved; `kill(0, …)` targets the caller's group).
    pub const MIN_RAW: u32 = 2;
    pub const MAX_RAW: u32 = i32::MAX as u32;

    /// Rejects `0`, `1`, and values above `i32::MAX`.
    pub fn new(raw: u32) -> Option<Self> {
        if (Self::MIN_RAW..=Self::MAX_RAW).contains(&raw) {
            Some(Self(raw as i32))
        } else {
            None
        }
    }

    pub fn as_i32(self) -> i32 {
        self.0
    }

    pub fn as_u32(self) -> u32 {
        self.0 as u32
    }

    /// Delivers `sig` to this process (`kill(pid, sig)`).
    #[cfg(unix)]
    pub fn signal_process(self, sig: i32) -> i32 {
        extern "C" {
            fn kill(pid: i32, sig: i32) -> i32;
        }
        // SAFETY: `self.0` is constrained to `2..=i32::MAX`, never `0`, `1`, or out-of-range.
        unsafe { kill(self.0, sig) }
    }

    #[cfg(not(unix))]
    pub fn signal_process(self, _sig: i32) -> i32 {
        let _ = self;
        -1
    }

    /// Delivers `sig` to this process group (`kill(-pgid, sig)`).
    #[cfg(unix)]
    pub fn signal_group(self, sig: i32) -> i32 {
        extern "C" {
            fn kill(pid: i32, sig: i32) -> i32;
        }
        // SAFETY: Negated `self.0` is a valid process-group id for `kill(2)`; magnitude is in range.
        unsafe { kill(-self.0, sig) }
    }

    #[cfg(not(unix))]
    pub fn signal_group(self, _sig: i32) -> i32 {
        let _ = self;
        -1
    }

    /// Returns the process group id for this process, when valid and not reserved.
    #[cfg(unix)]
    pub fn process_group_id(self) -> Option<Self> {
        extern "C" {
            fn getpgid(pid: i32) -> i32;
        }
        // SAFETY: `self.0` is a validated live PID argument for `getpgid(2)`.
        let pgid = unsafe { getpgid(self.0) };
        if pgid <= 1 {
            return None;
        }
        Self::new(pgid as u32)
    }

    #[cfg(not(unix))]
    pub fn process_group_id(self) -> Option<Self> {
        let _ = self;
        None
    }

    /// Process group of the current process (`getpgid(0)`).
    #[cfg(unix)]
    pub fn current_process_group() -> i32 {
        extern "C" {
            fn getpgid(pid: i32) -> i32;
        }
        // SAFETY: `getpgid(0)` is defined to query the calling process's group.
        unsafe { getpgid(0) }
    }

    #[cfg(not(unix))]
    pub fn current_process_group() -> i32 {
        -1
    }

    /// `kill(pid, 0)` liveness probe (treats unreaped zombies as alive).
    #[cfg(unix)]
    pub fn probe_alive(self) -> bool {
        self.signal_process(0) == 0
    }

    #[cfg(not(unix))]
    pub fn probe_alive(self) -> bool {
        let _ = self;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_reserved_and_overflow_pids() {
        assert!(UnixPid::new(0).is_none());
        assert!(UnixPid::new(1).is_none());
        assert!(UnixPid::new(u32::MAX).is_none());
    }

    #[test]
    fn accepts_assignable_range() {
        assert!(UnixPid::new(2).is_some());
        assert_eq!(UnixPid::new(2).unwrap().as_u32(), 2);
        assert!(UnixPid::new(i32::MAX as u32).is_some());
    }
}
