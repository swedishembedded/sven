//! Internal re-emit effect executor.
//!
//! Handles [`Effect::EmitInternal`]: immediately posts the named internal
//! signal back into the kernel queue as
//! `Event::Internal(InternalEvent::Custom { name, payload })`.
//!
//! This is used by machines that need to self-schedule a domain-internal
//! signal without leaving the pure transition model (e.g. completing a
//! sub-phase and immediately re-dispatching the result within the same
//! machine without waiting for external input).

use async_trait::async_trait;
use sven_hsm::event::InternalEvent;
use sven_hsm::{Effect, Event, ObservationSink};
use sven_kernel::{EffectExecutor, EventSink};

/// Executes [`Effect::EmitInternal`] by re-posting the signal to the kernel queue.
pub struct InternalExecutor;

impl InternalExecutor {
    /// Creates a new internal re-emit executor.
    pub fn new() -> Self {
        Self
    }
}

impl Default for InternalExecutor {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
impl EffectExecutor for InternalExecutor {
    async fn execute(&mut self, effect: Effect, sink: &EventSink, _obs: &ObservationSink) {
        let Effect::EmitInternal { name, payload } = effect else {
            return;
        };

        tracing::debug!(name = %name, "InternalExecutor: re-emitting internal signal");
        let _ = sink
            .emit(Event::Internal(InternalEvent::Custom { name, payload }))
            .await;
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use sven_hsm::Effect;

    use super::InternalExecutor;
    use crate::one_shot::{answer_kind, assert_no_answer};

    #[tokio::test]
    async fn emit_internal_posts_custom_event() {
        let mut exec = InternalExecutor::new();
        let effect = Effect::EmitInternal {
            name: "my_signal".into(),
            payload: json!({"data": 42}),
        };
        assert_eq!(answer_kind(&mut exec, effect).await, "Custom");
    }

    #[tokio::test]
    async fn non_emit_internal_effect_is_ignored() {
        assert_no_answer(&mut InternalExecutor::new(), Effect::PersistAudit).await;
    }
}
