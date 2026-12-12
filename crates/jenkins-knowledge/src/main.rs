#[path = "../../jenkins-runtime/src/bin/cli.rs"]
mod cli;

fn main() -> std::process::ExitCode {
    cli::entrypoint()
}
