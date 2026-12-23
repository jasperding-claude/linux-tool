use std::process::ExitCode;

fn main() -> ExitCode {
    pr_monitor_agent::run(std::env::args_os().skip(1))
}
