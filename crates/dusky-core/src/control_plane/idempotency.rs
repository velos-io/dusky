use crate::model::TaskEntry;
use serde::Serialize;

use super::error::{ControlPlaneError, ControlPlaneResult};
use super::local::LocalControlPlane;

impl LocalControlPlane {
    pub(super) fn check_command_replay<T: serde::de::DeserializeOwned>(
        &self,
        command_id: Option<&str>,
    ) -> ControlPlaneResult<Option<T>> {
        let Some(cmd_id) = command_id.map(str::trim).filter(|s| !s.is_empty()) else {
            return Ok(None);
        };
        let store = self.open_store()?;
        let Some((_entity_id, raw_json)) = store.get_command_receipt(cmd_id)? else {
            return Ok(None);
        };
        let parsed = serde_json::from_str::<T>(&raw_json).map_err(|e| {
            ControlPlaneError::Conflict(format!(
                "command_id '{cmd_id}' already committed with incompatible payload: {e}"
            ))
        })?;
        Ok(Some(parsed))
    }

    pub(super) fn record_command_receipt<T: Serialize>(
        &self,
        command_id: Option<&str>,
        entity_id: &str,
        value: &T,
        now_iso: &str,
    ) {
        let Some(cmd_id) = command_id.map(str::trim).filter(|s| !s.is_empty()) else {
            return;
        };
        if let Ok(store) = self.open_store() {
            if let Ok(json) = serde_json::to_string(value) {
                let _ = store.save_command_receipt(cmd_id, entity_id, &json, now_iso);
            }
        }
    }

    pub(super) fn entry_version(entry: &TaskEntry) -> u64 {
        let mut hash: u64 = 0xcbf29ce484222325;
        for byte in entry
            .code
            .as_str()
            .bytes()
            .chain(entry.status.as_str().bytes())
            .chain(entry.last_updated.bytes())
            .chain(std::iter::once(u8::from(entry.paused)))
        {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x100000001b3);
        }
        hash
    }

    pub(super) fn check_expected_version(
        expected: Option<u64>,
        actual: u64,
        entity_id: &str,
    ) -> ControlPlaneResult<()> {
        if let Some(exp) = expected {
            if exp != actual {
                return Err(ControlPlaneError::Conflict(format!(
                    "expected version {exp} for {entity_id}, current version is {actual}"
                )));
            }
        }
        Ok(())
    }
}
