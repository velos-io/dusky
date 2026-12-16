//! CLI command modules for the `dusky` binary (T334 initiative).
//!
//! T344: `cli` (clap surface + flag validation) and `util` (shared path/process helpers).
//! T345+: leaf subcommand handlers (`queue`, …).

mod bootstrap;
mod cli;
mod dispatch;
mod doc;
mod doctor;
mod entry;
mod queue;
mod serve;
mod telegram;
mod util;

#[allow(unused_imports)]
pub(crate) use cli::{validate_cli_flags, Cli, Commands, VERSION_WITH_BUILD_DATE};
pub(crate) use doc::{run_doc, run_version};
pub(crate) use doctor::exit_unless_doctor_ok;
pub(crate) use entry::run;
#[allow(unused_imports)]
pub(crate) use queue::{run_list, run_new, run_next_code, NewTaskOptions};
pub(crate) use serve::{run_serve, run_stop, server_pid_path, ServeOptions};
pub(crate) use telegram::{
    run_listen_or_exit, run_notify_or_exit, run_telegram_notify, ProcessRunnerTelegramTransport,
};
#[allow(unused_imports)]
pub(crate) use util::{
    exit_for, is_process_alive, normalize_path, resolve_repo_root, stop_process_by_pid,
};
