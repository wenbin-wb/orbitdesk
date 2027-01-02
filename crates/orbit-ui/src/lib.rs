#![recursion_limit = "1024"]

mod app;
mod model;
mod theme;

pub use app::{OrbitShell, run, run_mcp_stdio};
pub use model::{AppSection, BrowserAction, NodeStatus, NodeSummary, OrbitViewModel};
