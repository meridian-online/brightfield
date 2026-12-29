//! What the three suites' test files share: scenes, fixtures and stubs.
//! Each root file (`shell.rs`, `gpu.rs`, `managed.rs`) declares this module
//! once, and a test file reaches a part of it with `use crate::support::<part>;`.
//! No suite uses every part, so each part allows dead code.

pub mod agent_protocol;
pub mod gpu_jitter;
pub mod hand_written;
pub mod harness;
pub mod http_stub;
pub mod operations;
pub mod orders_protocol;
pub mod picks;
pub mod scenes;
pub mod scripted_database;
pub mod shipped_protocol;
pub mod sink;
pub mod writer;
