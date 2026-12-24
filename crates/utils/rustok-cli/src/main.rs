#![allow(clippy::print_stdout, clippy::print_stderr)]

use std::process::ExitCode;

#[tokio::main]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    // Read-only identity probe: no CLI command dispatch, database, migrations
    // or target initialization. The release preparer compares the server hash.
    if args.len() == 2 && args[1] == "native-composition-probe" {
        let identity = rustok_cli_registry::selected_composition_identity();
        return match serde_json::to_string(&identity) {
            Ok(json) => {
                println!("{json}");
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("{error}");
                ExitCode::FAILURE
            }
        };
    }
    let exit = rustok_cli::run_with_environment(args).await;
    if !exit.stdout.is_empty() {
        print!("{}", exit.stdout);
    }
    if !exit.stderr.is_empty() {
        eprint!("{}", exit.stderr);
    }

    ExitCode::from(exit.code as u8)
}
