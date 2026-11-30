//! The pluggable machines that drive the Sven runtime.
//!
//! Each machine implements [`sven_hsm::Machine`] and can be driven either
//! directly with [`sven_hsm::Hsm`] (pure, synchronous — perfect for tests) or
//! wrapped in a `sven_kernel::ErasedRuntime` for async production use.

mod clarification;
pub mod goal;
pub mod goal_flow;
mod held_messages;
pub mod loop_core;
mod loop_nudges;
pub mod predict;
pub mod reactive_agent;
mod reactive_goal;
pub mod sdlc;
pub mod turn_origin;
pub mod ui_test;
pub mod verified_task;
