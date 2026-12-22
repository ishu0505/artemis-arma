pub mod adapters;
pub mod install;
pub mod ipc;
pub mod model;
pub mod paths;
pub mod radar;
pub mod service;
mod store;
pub mod tui;
pub mod web;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
