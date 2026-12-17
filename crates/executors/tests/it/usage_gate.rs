// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// Swedish Embedded AB implements solutions for bounding what autonomous agent
// runs spend for its clients. If your team needs expertise in agent cost
// control then you can procure our services by sending an email to
// info@swedishembedded.com.

//! Spec: a usage gate is told a request's usage before the request completes,
//! and a request asked for after the gate closed is never sent to the model.
//! The verdict does not wait for anyone to read the observation plane: here
//! nobody does until both requests have been asked for.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;

use async_trait::async_trait;
use sven_executors::{CompositeExecutorBuilder, ThreadStore, TurnExecutor, UsageGate};
use sven_hsm::UiEvent;
use sven_hsm::{dispatch::Hsm, submachine::ErasedMachine, Context, Event, PermissionPolicy};
use sven_kernel::ErasedRuntime;
use sven_machines::ReactiveAgentMachine;
use sven_model::ResponseEvent;

type Stream = std::pin::Pin<Box<dyn futures::Stream<Item = anyhow::Result<ResponseEvent>> + Send>>;

/// Answers with a reported usage, counting its requests.
struct Counting {
    calls: Arc<AtomicU32>,
}

#[async_trait]
impl sven_model::ModelProvider for Counting {
    fn name(&self) -> &str {
        "counting"
    }
    fn model_name(&self) -> &str {
        "counting"
    }
    async fn complete(&self, _req: sven_model::CompletionRequest) -> anyhow::Result<Stream> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let events: Vec<anyhow::Result<ResponseEvent>> = vec![
            Ok(ResponseEvent::TextDelta("answered".into())),
            Ok(ResponseEvent::Usage {
                input_tokens: 10,
                output_tokens: 5,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
                cost_usd: None,
            }),
            Ok(ResponseEvent::Done),
        ];
        Ok(Box::pin(futures::stream::iter(events)))
    }
}

/// Closes on the first usage it is told of.
#[derive(Default)]
struct ClosesOnUsage {
    closed: AtomicBool,
}

impl UsageGate for ClosesOnUsage {
    fn record(&self, usage: &UiEvent) {
        assert!(matches!(usage, UiEvent::TokenUsage { .. }));
        self.closed.store(true, Ordering::SeqCst);
    }
    fn closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }
}

#[tokio::test(start_paused = true)]
async fn no_request_is_sent_after_the_gate_closed_on_the_previous_ones_usage() {
    let calls = Arc::new(AtomicU32::new(0));
    let gate = Arc::new(ClosesOnUsage::default());
    let turn = TurnExecutor::new(
        Arc::new(Counting {
            calls: Arc::clone(&calls),
        }),
        None,
        Arc::new(sven_tool_registry::ToolRegistry::new()),
        Arc::new(std::sync::Mutex::new(ThreadStore::new())),
        Arc::default(),
        Arc::new(tokio::sync::Mutex::new(None)),
    )
    .with_usage_gate(Some(gate as Arc<dyn UsageGate>));
    let rt = ErasedRuntime::spawn(
        Box::new(Hsm::new(ReactiveAgentMachine::new())) as Box<dyn ErasedMachine>,
        Context::new(),
        PermissionPolicy::builder().build(),
        CompositeExecutorBuilder::default().with_turn(turn).build(),
        64,
    );
    let mut observed = rt.subscribe_observations();
    rt.post(Event::user_message("first")).await;
    while !matches!(observed.recv().await, Ok(UiEvent::TurnComplete)) {}
    // The refused request ends nothing the machine would report, so the
    // runtime is given all the time it needs to ask the model, which paused
    // time grants once every task is idle.
    rt.post(Event::user_message("second")).await;
    tokio::time::sleep(std::time::Duration::from_secs(60)).await;
    rt.abort();
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "the second request was sent although the gate had closed"
    );
}
