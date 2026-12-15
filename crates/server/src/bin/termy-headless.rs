use std::process::ExitCode;

const HELP: &str = "\
Usage: termy server --help    Manage your local server
       termy remote --help    Manage pinned Tailscale servers
       termy ctl --help       Control sessions, tabs and panes

This is the headless build of Termy. It cannot open a window.";

fn main() -> ExitCode {
    if let Some(status) = termy_server::dispatch() {
        return status.into();
    }
    match std::env::args_os().nth(1) {
        Some(arg) if arg == "--help" || arg == "-h" => {
            println!("{HELP}");
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("{HELP}");
            ExitCode::from(2)
        }
    }
}
