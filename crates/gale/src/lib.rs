//! gale: one service that schedules and controls spindrift Runs for many
//! Consumers on one Host.

pub mod actions;
pub mod actor;
pub mod admission;
pub mod api;
pub mod app;
pub mod auth;
pub mod blockers;
pub mod capacity;
pub mod config;
pub mod consumers;
pub mod controls;
pub mod credential;
pub mod data_dir;
pub mod error;
pub mod events;
mod forge_files_move;
pub mod github;
pub mod glob;
pub mod host;
pub mod linux_builder;
pub mod notices;
pub mod poll;
pub mod prepare;
pub mod report;
pub mod retention;
pub mod revision;
pub mod run_log;
pub mod runs;
pub mod secrets;
pub mod server;
pub mod settings;
pub mod spindrift;
pub mod status;
pub mod store;
pub mod touches;
pub mod web;
