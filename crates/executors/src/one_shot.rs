// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for testing agent runtimes
// against their observable events for its clients. If your team needs
// expertise in event-driven agent execution then you can procure our
// services by sending an email to info@swedishembedded.com.
//! The runtime every executor's unit tests drive an effect through: a
//! machine that ends on the first domain event posted to it, so a test reads
//! exactly what an executor answered.

use std::sync::{Arc, Mutex};

use sven_hsm::{
    Context, Effect, Event, Hsm, Machine, MachineId, ObservationSink, PermissionPolicy, Reaction,
};
use sven_kernel::{EffectExecutor, ErasedRuntime, EventSink};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum State {
    Top,
    Idle,
    Done,
}

/// Ends in `Done` on the first event that is not a lifecycle event and keeps
/// that event; every other event is handled without effect.
pub(crate) struct OneShotMachine {
    id: MachineId,
    first: Arc<Mutex<Option<Event>>>,
}

impl OneShotMachine {
    pub(crate) fn new() -> Self {
        Self {
            id: MachineId::new(),
            first: Arc::default(),
        }
    }
}

impl Machine for OneShotMachine {
    type State = State;
    fn id(&self) -> MachineId {
        self.id
    }
    fn top(&self) -> State {
        State::Top
    }
    fn initial(&self) -> State {
        State::Idle
    }
    fn superstate(&self, _: State) -> State {
        State::Top
    }
    fn is_terminal(&self, s: State) -> bool {
        s == State::Done
    }
    fn dispatch_state(&mut self, s: State, e: &Event, _: &mut Context) -> Reaction<State> {
        if s != State::Idle || e.is_lifecycle() {
            return Reaction::Handled(vec![]);
        }
        *self.first.lock().unwrap() = Some(e.clone());
        Reaction::Transition {
            target: State::Done,
            effects: vec![],
            rationale: "got a domain event".into(),
        }
    }
}

/// The runtime's own executor: the machine emits no effects.
struct NoOpExec;

#[async_trait::async_trait]
impl EffectExecutor for NoOpExec {
    async fn execute(&mut self, _: Effect, _: &EventSink, _: &ObservationSink) {}
}

/// A running [`OneShotMachine`] and the event that ends it.
pub(crate) struct OneShot {
    pub(crate) rt: ErasedRuntime,
    first: Arc<Mutex<Option<Event>>>,
}

impl OneShot {
    pub(crate) fn spawn() -> Self {
        let machine = OneShotMachine::new();
        let first = Arc::clone(&machine.first);
        let rt = ErasedRuntime::spawn(
            Box::new(Hsm::new(machine)),
            Context::new(),
            PermissionPolicy::builder().build(),
            NoOpExec,
            16,
        );
        Self { rt, first }
    }

    pub(crate) fn sink(&self) -> EventSink {
        self.rt.sink()
    }

    /// Waits for the machine to end and returns the event that ended it.
    pub(crate) async fn first_event(self) -> Event {
        self.rt.wait_done().await;
        let _ = self.rt.join().await;
        self.first
            .lock()
            .unwrap()
            .take()
            .expect("the machine ends only on a domain event")
    }
}

/// Executes `effect` on `exec` and returns the event it posts back.
pub(crate) async fn answer<E: EffectExecutor>(exec: &mut E, effect: Effect) -> Event {
    answer_observed(exec, effect, &ObservationSink::default()).await
}

/// [`answer`], with the executor's observations sent to `obs`.
pub(crate) async fn answer_observed<E: EffectExecutor>(
    exec: &mut E,
    effect: Effect,
    obs: &ObservationSink,
) -> Event {
    let one_shot = OneShot::spawn();
    exec.execute(effect, &one_shot.sink(), obs).await;
    one_shot.first_event().await
}

/// The name of `event`'s kind, as tests compare it.
pub(crate) fn kind_of(event: &Event) -> String {
    format!("{:?}", event.kind())
}

/// Executes `effect` and returns the kind of the event it posts back.
pub(crate) async fn answer_kind<E: EffectExecutor>(exec: &mut E, effect: Effect) -> String {
    kind_of(&answer(exec, effect).await)
}

/// Executes `effect` and asserts that no event is posted back for it. An
/// absence is only observable within a window; 200 ms is far past the time
/// any executor here takes to answer synchronously.
pub(crate) async fn assert_no_answer<E: EffectExecutor>(exec: &mut E, effect: Effect) {
    let one_shot = OneShot::spawn();
    exec.execute(effect, &one_shot.sink(), &ObservationSink::default())
        .await;
    let outcome = sven_rt::timeout(
        std::time::Duration::from_millis(200),
        one_shot.rt.wait_done(),
    )
    .await;
    one_shot.rt.abort();
    assert!(
        outcome.is_err(),
        "no event should be posted for this effect, but the machine ended"
    );
}
