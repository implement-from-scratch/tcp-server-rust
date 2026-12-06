use std::process::ExitCode;

use tcp_server_rust::{server, sys};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let port = match args.as_slice() {
        [_] => 8080,
        [_, port] => match port.parse::<u16>() {
            Ok(port) => port,
            Err(_) => {
                eprintln!("invalid port: {port}");
                return ExitCode::from(2);
            }
        },
        _ => {
            eprintln!("Usage: {} [port]", args[0]);
            return ExitCode::from(2);
        }
    };

    // The Rust runtime already ignores SIGPIPE, so writing to a client that
    // has gone away returns an error instead of killing the process.
    if let Err(e) = sys::install_stop_handler() {
        eprintln!("signal: {e}");
        return ExitCode::FAILURE;
    }
    match server::run(port) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("server: {e}");
            ExitCode::FAILURE
        }
    }
}
