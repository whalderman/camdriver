//! Entry point and subcommand dispatch for the `camdriver` CLI.

use std::env;
use std::process::ExitCode;

use args::{Command, format_usage, parse_args};

mod args;
mod camera;
mod capture;
mod daemon;
mod desktop;
mod format;
mod props;
mod storage;
mod webcam;

fn main() -> ExitCode {
    let raw_args: Vec<String> = env::args().skip(1).collect();
    let cli = match parse_args(&raw_args) {
        Ok(cli) => cli,
        Err(err) => {
            eprintln!("Error: {err}");
            return ExitCode::FAILURE;
        }
    };

    let result = match cli.command {
        Command::Help(topic) => {
            println!("{}", format_usage(topic));
            Ok(())
        }
        Command::List => camera::cmd_list(),
        Command::Info => camera::cmd_info(&cli.selector),
        Command::Props { all } => props::cmd_props(&cli.selector, all),
        Command::Get { prop } => props::cmd_get(&cli.selector, prop),
        Command::Set { prop, value } => props::cmd_set(&cli.selector, prop, &value),
        Command::Reset { prop } => props::cmd_reset(&cli.selector, prop),
        Command::Focus(action) => capture::cmd_focus(&cli.selector, action),
        Command::Capture(opts) => capture::cmd_capture(&cli.selector, &opts),
        Command::Files(opts) => storage::cmd_files(&cli.selector, opts),
        Command::Download(opts) => storage::cmd_download(&cli.selector, &opts),
        Command::Delete { handle } => storage::cmd_delete(&cli.selector, handle),
        Command::Events(opts) => camera::cmd_events(&cli.selector, opts),
        Command::Webcam(opts) => webcam::cmd_webcam(&cli.selector, opts),
        Command::Daemon(opts) => daemon::cmd_daemon(&cli.selector, &opts),
        Command::InstallDesktop => desktop::cmd_install_desktop(),
        Command::InstallService => desktop::cmd_install_service(),
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("Error: {err}");
            ExitCode::FAILURE
        }
    }
}
