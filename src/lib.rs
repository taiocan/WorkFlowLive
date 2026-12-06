//! WorkFlow Live — passive, local observability for agent work-order execution.
//! One-way: nothing here sends instructions to agents or writes to governed CodeOS artifacts.

pub mod activity;
pub mod backlog;
pub mod client;
pub mod config;
pub mod event;
pub mod launch;
pub mod normalize;
pub mod procinfo;
pub mod progress;
pub mod registry;
pub mod spool;
pub mod state;
pub mod store;
pub mod view;

pub fn now_us() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_micros() as u64)
        .unwrap_or(0)
}
