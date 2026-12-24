//! Shared agent model for Sente: process handling, events and the agent adapters.

pub mod adapter;
pub mod api;
mod claude;
mod codex;
pub mod codex_history;
pub mod environment;
pub mod event;
pub mod frames;
pub mod process;
pub mod recording;
pub mod session;
