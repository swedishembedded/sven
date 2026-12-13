//! Timer effect executor.
//!
//! Handles [`Effect::ScheduleTimeout`] and [`Effect::CancelTimeout`] by
//! delegating to a [`sven_kernel::TimerService`] backed by a
//! [`sven_kernel::Clock`] injected at construction.

use std::sync::Arc;

use async_trait::async_trait;
use sven_hsm::{Effect, ObservationSink};
use sven_kernel::{Clock, EffectExecutor, EventSink, TimerService};

/// Executes timer effects using an injected [`Clock`].
///
/// A [`TimerService`] is created lazily on first use (because it requires an
/// `EventSink`, which is only available at execution time).
pub struct TimerExecutor {
    clock: Arc<dyn Clock>,
    service: Option<TimerService>,
}

impl TimerExecutor {
    /// Creates a new timer executor backed by `clock`.
    ///
    /// Pass a [`sven_kernel::SystemClock`] in production and a
    /// [`sven_kernel::VirtualClock`] in tests.
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self {
            clock,
            service: None,
        }
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
impl EffectExecutor for TimerExecutor {
    async fn execute(&mut self, effect: Effect, sink: &EventSink, _obs: &ObservationSink) {
        let svc = self
            .service
            .get_or_insert_with(|| TimerService::new(Arc::clone(&self.clock), sink.clone()));

        match effect {
            Effect::ScheduleTimeout { timer_id, duration } => {
                tracing::debug!(?timer_id, ?duration, "TimerExecutor: scheduling timeout");
                svc.schedule(timer_id, duration);
            }
            Effect::CancelTimeout { timer_id } => {
                tracing::debug!(?timer_id, "TimerExecutor: cancelling timeout");
                svc.cancel(timer_id);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use sven_hsm::{Effect, ObservationSink, TimerId};
    use sven_kernel::{EffectExecutor, VirtualClock};

    use super::TimerExecutor;
    use crate::one_shot::{kind_of, OneShot};

    #[tokio::test]
    async fn schedule_timeout_effect_fires_after_advance() {
        let clock = VirtualClock::new();
        let mut exec = TimerExecutor::new(Arc::new(clock.clone()));
        let one_shot = OneShot::spawn();
        exec.execute(
            Effect::ScheduleTimeout {
                timer_id: TimerId::new(),
                duration: Duration::from_secs(5),
            },
            &one_shot.sink(),
            &ObservationSink::default(),
        )
        .await;

        clock.advance(Duration::from_secs(6));
        assert_eq!(kind_of(&one_shot.first_event().await), "Timeout");
    }

    /// A timeout cancelled through the executor never fires, and one
    /// scheduled after it on the same executor still does.
    #[tokio::test]
    async fn cancel_timeout_effect_stops_only_that_timeout() {
        let clock = VirtualClock::new();
        let mut exec = TimerExecutor::new(Arc::new(clock.clone()));
        let one_shot = OneShot::spawn();
        let sink = one_shot.sink();
        let obs = ObservationSink::default();
        let cancelled = TimerId::new();
        exec.execute(
            Effect::ScheduleTimeout {
                timer_id: cancelled,
                duration: Duration::from_secs(5),
            },
            &sink,
            &obs,
        )
        .await;
        exec.execute(
            Effect::CancelTimeout {
                timer_id: cancelled,
            },
            &sink,
            &obs,
        )
        .await;

        clock.advance(Duration::from_secs(10));
        sven_rt::sleep(Duration::from_millis(20)).await;
        assert!(!one_shot.rt.status().done, "a cancelled timeout fired");

        exec.execute(
            Effect::ScheduleTimeout {
                timer_id: TimerId::new(),
                duration: Duration::from_secs(5),
            },
            &sink,
            &obs,
        )
        .await;
        clock.advance(Duration::from_secs(6));
        let fired = sven_rt::timeout(Duration::from_secs(15), one_shot.first_event())
            .await
            .expect("the later timeout fires");
        assert_eq!(kind_of(&fired), "Timeout");
    }
}
