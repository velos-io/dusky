use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandEnvelope<T> {
    pub command_id: Option<String>,
    pub expected_version: Option<u64>,
    pub actor_id: Option<String>,
    pub payload: T,
}

impl<T> CommandEnvelope<T> {
    pub fn local(payload: T) -> Self {
        Self {
            command_id: None,
            expected_version: None,
            actor_id: None,
            payload,
        }
    }

    pub fn with_idempotency(
        mut self,
        command_id: impl Into<String>,
        expected_version: Option<u64>,
    ) -> Self {
        self.command_id = Some(command_id.into());
        self.expected_version = expected_version;
        self
    }

    pub fn with_actor(mut self, actor_id: impl Into<String>) -> Self {
        self.actor_id = Some(actor_id.into());
        self
    }
}
