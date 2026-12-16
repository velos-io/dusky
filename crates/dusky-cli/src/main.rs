mod commands;
mod daemon;
mod runner;
mod runtime;
mod terminal;

pub use runtime::IndexSyncState;

#[allow(unused_imports)]
pub(crate) use commands::{is_process_alive, server_pid_path, stop_process_by_pid};

use clap::Parser;
use commands::{run, Cli};

fn main() {
    run(Cli::parse());
}
