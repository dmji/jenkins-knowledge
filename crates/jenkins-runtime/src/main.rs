use jenkins_runtime::{Runtime, SearchOptions, DEFAULT_SEARCH_LIMIT, MAX_SEARCH_RESULTS};
use serde_json::{json, Value};

fn usage() {
    eprintln!("Usage: jenkins-knowledge runtime --package <dir|manifest.json> [--profile <name>] <command> [arguments] [--kind <kind>] [--source <source-id>] [--controller <id|name|url>] [--source-kind <kind>] [--plugin <id>] [--owner <name>] [--type <type>] [--context <context>] [--confidence <level>] [--limit <1..100>] [--offset <0..10000>] [--start-line <n> --end-line <n>] [--max-bytes <1..1048576>] [--byte-offset <n>] [--format json|text]");
    eprintln!("Commands: search <query>, list, get <name-or-id>, examples <name-or-id>, step <step-name>, steps, globals, declarative, types, library-symbols, plugin-symbols, controller, plugins, sources, source-files [--source <id>], symbol-source <name-or-id>, source <package-relative-path>, coverage, compatibility");
}

/// Execute Runtime CLI arguments from the unified `jenkins-knowledge runtime` namespace.
pub fn run_embedded(args: &[String]) -> Result<(), String> {
    run_args(args.iter().cloned()).map_err(|error| error.to_string())
}
