// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
use std::collections::VecDeque;

/// A single step / message to be sent to the agent.
#[derive(Debug, Clone)]
pub struct Step {
    /// The actual content of the step
    pub content: String,
}

/// A queue of steps that are delivered to the agent one at a time.
/// Preserves FIFO ordering.
#[derive(Debug, Default)]
pub struct StepQueue(VecDeque<Step>);

impl StepQueue {
    pub fn new() -> Self {
        Self(VecDeque::new())
    }

    pub fn push(&mut self, step: Step) {
        self.0.push_back(step);
    }

    pub fn pop(&mut self) -> Option<Step> {
        self.0.pop_front()
    }

    pub fn peek(&self) -> Option<&Step> {
        self.0.front()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }
}

impl From<Vec<Step>> for StepQueue {
    fn from(v: Vec<Step>) -> Self {
        Self(v.into_iter().collect())
    }
}

// ─── Unit tests ──────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn step(content: &str) -> Step {
        Step {
            content: content.into(),
        }
    }

    #[test]
    fn new_queue_is_empty() {
        let q = StepQueue::new();
        assert!(q.is_empty());
        assert_eq!(q.len(), 0);
    }

    #[test]
    fn push_increases_len() {
        let mut q = StepQueue::new();
        q.push(step("a"));
        q.push(step("b"));
        assert_eq!(q.len(), 2);
        assert!(!q.is_empty());
    }

    #[test]
    fn pop_returns_fifo_order() {
        let mut q = StepQueue::new();
        q.push(step("first"));
        q.push(step("second"));
        q.push(step("third"));

        assert_eq!(q.pop().unwrap().content, "first");
        assert_eq!(q.pop().unwrap().content, "second");
        assert_eq!(q.pop().unwrap().content, "third");
        assert!(q.pop().is_none());
    }

    #[test]
    fn peek_does_not_consume() {
        let mut q = StepQueue::new();
        q.push(step("peek-me"));
        assert_eq!(q.peek().unwrap().content, "peek-me");
        assert_eq!(q.len(), 1);
    }

    #[test]
    fn pop_empty_returns_none() {
        let mut q = StepQueue::new();
        assert!(q.pop().is_none());
    }

    #[test]
    fn from_vec_preserves_order() {
        let steps = vec![step("x"), step("y"), step("z")];
        let mut q = StepQueue::from(steps);
        assert_eq!(q.pop().unwrap().content, "x");
        assert_eq!(q.pop().unwrap().content, "y");
        assert_eq!(q.pop().unwrap().content, "z");
    }
}
