//! Headroom — per-account plan-limit meter for Claude Code, Codex and Antigravity (`agy`).
//!
//! Reads only local files and official channels: the Claude Code status line input, Codex session logs and
//! `agy usage --json`. It never opens credential files and never sends model requests to measure usage.

pub mod accounts;
pub mod accuracy;
pub mod analysis_layout;
pub mod autostart;
pub mod chart;
pub mod collectors;
pub mod config;
pub mod game_guard;
pub mod identity;
pub mod jev;
pub mod line;
pub mod model;
pub mod net;
pub mod panel_layout;
pub mod paths;
pub mod predict;
pub mod proc;
pub mod report;
pub mod router;
pub mod setup;
pub mod store;
pub mod time;
pub mod tray_view;
pub mod ui_config;
