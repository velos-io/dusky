//! Dusky embedded HTTP server (web mode).

mod coordinator;
mod dispatch;
mod engine;
mod http;
mod policy;
mod process_tree;
mod routes_system;
mod routes_tasks_actions;
mod routes_tasks_core;
mod scheduler;
mod sse;
mod ui;
mod workspace;

pub use coordinator::ExecutionCoordinator;
pub use engine::{HttpServer, WebExecutionContext, WorkerCommandParams};
pub use http::*;
pub use policy::{OriginTuple, TrustedOrigins};
pub use ui::render_agentic_dev_ui;
