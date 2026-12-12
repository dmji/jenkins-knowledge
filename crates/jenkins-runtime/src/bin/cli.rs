#[path = "../main.rs"]
#[allow(dead_code)]
mod runtime_cli;

use std::{
    env, fs,
    io::{self, IsTerminal, Read},
    path::{Path, PathBuf},
    process::{Command, ExitCode},
};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const RUNTIME_COMMANDS: &[(&str, &str)] = &[
    ("search", "Search symbols by name and supported filters"),
    ("list", "List symbols with optional filters"),
    ("get", "Show details for one symbol"),
    ("examples", "Show usage examples for one symbol"),
    ("step", "Show metadata for one Pipeline step"),
    ("steps", "List Pipeline steps"),
    ("globals", "List global variables"),
    ("declarative", "List Declarative Pipeline constructs"),
    ("types", "List catalog types"),
    ("library-symbols", "List Shared Library symbols"),
    ("plugin-symbols", "List plugin-provided symbols"),
    ("controller", "Show controller metadata"),
    ("plugins", "Show plugin inventory"),
    ("sources", "List package sources"),
    ("source-files", "List packaged source files"),
    ("symbol-source", "Find source files for a symbol"),
    ("source", "Read a packaged source file"),
    ("coverage", "Show catalog coverage"),
    ("compatibility", "Show package compatibility information"),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum ColorMode {
    Auto,
    Always,
    Never,
}

pub fn entrypoint() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let color = requested_color(&args);
    match run(args) {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            eprintln!(
                "{}",
                paint(
                    &format!("error: {error}"),
                    "31",
                    color_enabled(color, io::stderr().is_terminal())
                )
            );
            ExitCode::from(2)
        }
    }
}

fn requested_color(args: &[String]) -> ColorMode {
    let mut mode = ColorMode::Auto;
    for (index, arg) in args.iter().enumerate() {
        let value = if arg == "--color" {
            args.get(index + 1).map(String::as_str)
        } else {
            arg.strip_prefix("--color=")
        };
        match value {
            Some("always") => mode = ColorMode::Always,
            Some("never") => mode = ColorMode::Never,
            Some("auto") => mode = ColorMode::Auto,
            _ => {}
        }
    }
    mode
}

fn run(mut args: Vec<String>) -> Result<u8, String> {
    let color = take_color_option(&mut args)?;
    if args.is_empty() || args == ["--help"] || args == ["-h"] {
        print_root_help(color);
        return Ok(0);
    }
    if args == ["--version"] || args == ["-V"] || args == ["version"] {
        println!("jenkins-knowledge {VERSION}");
        return Ok(0);
    }
    match args[0].as_str() {
        "lsp" => dispatch_server("lsp", &args[1..]),
        "mcp" => dispatch_mcp(&args[1..]),
        "runtime" => dispatch_runtime(&args[1..]),
        "format" => dispatch_format(&args[1..]),
        "lint" => dispatch_lint(&args[1..]),
        "project" => dispatch_project(&args[1..]),
        "config" => dispatch_config(&args[1..]),
        "completion" => dispatch_completion(&args[1..]),
        command => Err(format!("unknown command '{command}'. Run 'jenkins-knowledge --help' to see available commands.")),
    }
}

fn take_color_option(args: &mut Vec<String>) -> Result<ColorMode, String> {
    let mut mode = ColorMode::Auto;
    let mut index = 0;
    while index < args.len() {
        let value = if args[index] == "--color" {
            if index + 1 >= args.len() {
                return Err("missing value for --color (expected auto, always, or never)".into());
            }
            let value = args.remove(index + 1);
            args.remove(index);
            Some(value)
        } else if let Some(value) = args[index].strip_prefix("--color=") {
            let value = value.to_owned();
            args.remove(index);
            Some(value)
        } else {
            None
        };
        if let Some(value) = value {
            mode = match value.as_str() {
                "auto" => ColorMode::Auto,
                "always" => ColorMode::Always,
                "never" => ColorMode::Never,
                _ => {
                    return Err(format!(
                        "invalid --color value '{value}' (expected auto, always, or never)"
                    ))
                }
            };
        } else {
            index += 1;
        }
    }
    Ok(mode)
}

fn color_enabled(mode: ColorMode, terminal: bool) -> bool {
    match mode {
        ColorMode::Always => true,
        ColorMode::Never => false,
        ColorMode::Auto => terminal && env::var_os("NO_COLOR").is_none(),
    }
}

fn paint(value: &str, code: &str, enabled: bool) -> String {
    if enabled {
        format!("\x1b[{code}m{value}\x1b[0m")
    } else {
        value.to_owned()
    }
}

fn print_root_help(mode: ColorMode) {
    let color = color_enabled(mode, io::stdout().is_terminal());
    println!("{}", paint("Jenkins Knowledge", "1;36", color));
    println!("Jenkins Pipeline knowledge and Groovy developer tools.");
    println!();
    println!(
        "Usage: jenkins-knowledge [--color auto|always|never] <command> [arguments] [options]"
    );
    println!();
    println!("{}", paint("Namespaces:", "1", color));
    println!("  lsp         Start the Language Server Protocol server");
    println!("  mcp         Start the Model Context Protocol server");
    println!("  runtime     Search and inspect a Knowledge Package");
    println!("  format      Format a Groovy source file");
    println!("  lint        Run static Groovy lint rules");
    println!("  project     Build and validate Knowledge Packages");
    println!("  config      Inspect package configuration discovery");
    println!("  completion  Generate shell completion scripts");
    println!("  version     Print version information");
    println!();
    println!("{}", paint("Global options:", "1", color));
    println!("  -h, --help              Print help");
    println!("  -V, --version           Print version");
    println!("      --color <WHEN>      Color output: auto, always, never [default: auto]");
    println!();
    println!("Examples:");
    println!("  jenkins-knowledge runtime search deploy");
    println!("  jenkins-knowledge runtime get deployApp --package ./package");
    println!("  jenkins-knowledge format Jenkinsfile");
    println!("  jenkins-knowledge lint Jenkinsfile");
    println!("  jenkins-knowledge lsp start");
    println!("  jenkins-knowledge mcp start --package ./package");
    println!("  jenkins-knowledge completion generate bash");
    println!();
}

fn namespace_help(namespace: &str) {
    match namespace {
        "lsp" => println!("Usage: jenkins-knowledge lsp start\n\nStart the Jenkins Knowledge LSP server over stdio."),
        "mcp" => println!("Usage: jenkins-knowledge mcp start [--package <dir>]\n\nStart the read-only MCP server over stdio.\nPackage selection: --package, JENKINS_KNOWLEDGE_PACKAGE, then project discovery."),
        "runtime" => {
            println!("Usage: jenkins-knowledge runtime <command> [arguments] [options]\n\nInspect a selected Knowledge Package. Package selection: --package, JENKINS_KNOWLEDGE_PACKAGE, then project discovery.\n\nCommands:");
            for (name, description) in RUNTIME_COMMANDS {
                println!("  {name:<18} {description}");
            }
            println!("\nCommon options:\n  -p, --package <PATH>  Knowledge Package directory or manifest.json\n      --profile <NAME>  Require the package profile to match\n      --kind <KIND>     Filter by symbol kind\n      --source <ID>     Filter by source ID\n      --limit <N>       Result count (1..=100)\n      --offset <N>      Result offset (0..=10000)\n      --format <FORMAT> Output format: json or text\n  -h, --help            Print help");
        }
        "project" => println!("Usage: jenkins-knowledge project <build|validate> ...\n\n  build <profile.yml> <output-dir>  Build a Knowledge Package\n  validate <catalog.json> <schema.json>  Validate a catalog against a JSON Schema"),
        "config" => println!("Usage: jenkins-knowledge config <show|path>\n\n  show  Show the selected package path and how it was selected\n  path  Print only the selected package path"),
        "completion" => println!("Usage: jenkins-knowledge completion generate <bash|zsh|fish>\n\nPrint a completion script to stdout. Install it using your shell's standard completion mechanism."),
        _ => {}
    }
}

fn dispatch_server(namespace: &str, args: &[String]) -> Result<u8, String> {
    if args.is_empty() || args == ["--help"] || args == ["-h"] {
        namespace_help(namespace);
        return Ok(0);
    }
    if args[0] != "start" {
        return Err(format!(
            "unknown {namespace} command '{}'. Run 'jenkins-knowledge {namespace} --help'.",
            args[0]
        ));
    }
    if args.len() > 1 {
        if args[1] == "--help" || args[1] == "-h" {
            namespace_help(namespace);
            return Ok(0);
        }
        return Err(format!(
            "unexpected argument '{}'; 'lsp start' takes no arguments",
            args[1]
        ));
    }
    jenkins_lsp::serve()
        .map(|()| 0)
        .map_err(|error| format!("LSP server failed: {error}"))
}

fn dispatch_mcp(args: &[String]) -> Result<u8, String> {
    if args.is_empty() || args == ["--help"] || args == ["-h"] {
        namespace_help("mcp");
        return Ok(0);
    }
    if args[0] != "start" {
        return Err(format!(
            "unknown mcp command '{}'. Run 'jenkins-knowledge mcp --help'.",
            args[0]
        ));
    }
    if args.len() > 1 && (args[1] == "--help" || args[1] == "-h") {
        namespace_help("mcp");
        return Ok(0);
    }
    let package = select_package(args)?;
    let forwarded = normalize_package_args(&args[1..], package);
    run_sibling("jenkins-mcp", &forwarded)
}

fn dispatch_runtime(args: &[String]) -> Result<u8, String> {
    if args.is_empty() || args == ["--help"] || args == ["-h"] {
        namespace_help("runtime");
        return Ok(0);
    }
    if args[0] == "help" {
        if let Some(command) = args.get(1) {
            runtime_command_help(command)?;
        } else {
            namespace_help("runtime");
        }
        return Ok(0);
    }
    if args.len() > 1 && (args[1] == "--help" || args[1] == "-h") {
        runtime_command_help(&args[0])?;
        return Ok(0);
    }
    let package = select_package(args)?;
    let forwarded = normalize_package_args(args, package);
    runtime_cli::run_embedded(&forwarded).map(|()| 0)
}

fn runtime_command_help(command: &str) -> Result<(), String> {
    let description = RUNTIME_COMMANDS
        .iter()
        .find(|(name, _)| *name == command)
        .map(|(_, description)| *description)
        .ok_or_else(|| {
            format!("unknown runtime command '{command}'. Run 'jenkins-knowledge runtime --help'.")
        })?;
    println!("{command} — {description}");
    println!("\nUsage: jenkins-knowledge runtime {command} [arguments] [options]");
    match command {
        "search" => {
            println!("\nArguments:\n  <query>  Text to search for in symbol names and metadata")
        }
        "get" | "examples" | "step" | "symbol-source" => {
            println!("\nArguments:\n  <name-or-id>  Exact symbol name or catalog ID")
        }
        "source" => println!(
            "\nArguments:\n  <package-relative-path>  Path to a source file in the package"
        ),
        _ => println!("\nArguments:\n  No positional arguments"),
    }
    println!("\nOptions:\n  -p, --package <PATH>  Knowledge Package directory or manifest.json [auto-detected]\n      --profile <NAME>  Require the package profile to match\n      --kind <KIND>     Filter by symbol kind\n      --source <ID>     Filter by source ID\n      --controller <ID> Filter by controller ID, name, or URL\n      --source-kind <KIND> Filter by source kind\n      --context <NAME>  Filter by Pipeline context\n      --plugin <ID>     Filter by plugin ID\n      --owner <NAME>    Filter by owner\n      --type <TYPE>     Filter by type\n      --confidence <LEVEL> Filter by confidence\n      --limit <N>       Maximum results (1..=100)\n      --offset <N>      Result offset (0..=10000)\n      --format json|text Output format [default: json]\n      --start-line <N> --end-line <N>  Select an inclusive source line range\n      --max-bytes <N>   Maximum source bytes (1..=1048576)\n      --byte-offset <N> Source byte offset\n  -h, --help            Print this help");
    Ok(())
}

fn dispatch_format(args: &[String]) -> Result<u8, String> {
    if args.is_empty() || args == ["--help"] || args == ["-h"] {
        println!("Usage: jenkins-knowledge format <FILE> [--write] [--indent N] [--tabs] [--crlf]\n\nFormat Groovy source and write the result to stdout. Use --write to replace the input file.");
        return Ok(0);
    }

    let mut path = None;
    let mut write = false;
    let mut options = groovy_syntax::formatter::FormatOptions::default();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--write" => write = true,
            "--tabs" => options.use_tabs = true,
            "--crlf" => options.crlf = true,
            "--indent" => {
                let value = args.get(index + 1).ok_or("missing value for --indent")?;
                options.indent_width = value
                    .parse::<usize>()
                    .map_err(|_| format!("invalid indentation width '{value}'"))?;
                if !(1..=16).contains(&options.indent_width) {
                    return Err("--indent must be between 1 and 16".into());
                }
                index += 1;
            }
            option if option.starts_with('-') && option != "-" => {
                return Err(format!("unknown format option '{option}'"));
            }
            value if path.is_none() => path = Some(value.to_owned()),
            value => return Err(format!("unexpected format argument '{value}'")),
        }
        index += 1;
    }

    let path = path.ok_or("format requires a source file path")?;
    if write && path == "-" {
        return Err("--write cannot be used with stdin".into());
    }
    let source = read_source(&path)?;
    let formatted = groovy_syntax::formatter::format_groovy(&source, &options)?;
    if write {
        fs::write(&path, formatted).map_err(|error| format!("cannot write '{path}': {error}"))?;
    } else {
        print!("{formatted}");
    }
    Ok(0)
}

fn dispatch_lint(args: &[String]) -> Result<u8, String> {
    if args.is_empty() || args == ["--help"] || args == ["-h"] {
        println!("Usage: jenkins-knowledge lint <FILE> [--format text|json]\n\nRun static Groovy lint rules. Exit status: 0 clean, 1 findings, 2 invocation or runtime error.");
        return Ok(0);
    }

    let mut path = None;
    let mut output_format = "text";
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--format" => {
                output_format = args.get(index + 1).ok_or("missing value for --format")?;
                if !matches!(output_format, "text" | "json") {
                    return Err(format!(
                        "unsupported lint format '{output_format}'; expected text or json"
                    ));
                }
                index += 1;
            }
            option if option.starts_with('-') && option != "-" => {
                return Err(format!("unknown lint option '{option}'"));
            }
            value if path.is_none() => path = Some(value.to_owned()),
            value => return Err(format!("unexpected lint argument '{value}'")),
        }
        index += 1;
    }

    let path = path.ok_or("lint requires a source file path")?;
    let source = read_source(&path)?;
    let document =
        groovy_syntax::GroovyDocument::new(source, groovy_syntax::PositionEncoding::Utf16)?;
    let diagnostics = groovy_analysis::lint::lint(&document);

    if output_format == "json" {
        let items = diagnostics
            .iter()
            .map(|diagnostic| {
                serde_json::json!({
                    "ruleId": diagnostic.rule_id,
                    "severity": match diagnostic.severity {
                        groovy_analysis::lint::LintSeverity::Error => "error",
                        groovy_analysis::lint::LintSeverity::Warning => "warning",
                        groovy_analysis::lint::LintSeverity::Information => "information",
                    },
                    "message": diagnostic.message,
                    "range": {
                        "start": {
                            "line": diagnostic.range.start.line,
                            "character": diagnostic.range.start.character,
                        },
                        "end": {
                            "line": diagnostic.range.end.line,
                            "character": diagnostic.range.end.character,
                        },
                    },
                })
            })
            .collect::<Vec<_>>();
        let output = serde_json::to_string_pretty(&serde_json::json!({
            "path": path,
            "diagnostics": items,
        }))
        .map_err(|error| error.to_string())?;
        println!("{output}");
    } else {
        for diagnostic in &diagnostics {
            let severity = match diagnostic.severity {
                groovy_analysis::lint::LintSeverity::Error => "error",
                groovy_analysis::lint::LintSeverity::Warning => "warning",
                groovy_analysis::lint::LintSeverity::Information => "info",
            };
            println!(
                "{}:{}:{}: {} [{}] {}",
                path,
                diagnostic.range.start.line + 1,
                diagnostic.range.start.character + 1,
                severity,
                diagnostic.rule_id,
                diagnostic.message
            );
        }
    }

    Ok(if diagnostics.is_empty() { 0 } else { 1 })
}

fn read_source(path: &str) -> Result<String, String> {
    if path == "-" {
        let mut source = String::new();
        io::stdin()
            .read_to_string(&mut source)
            .map_err(|error| format!("cannot read stdin: {error}"))?;
        Ok(source)
    } else {
        fs::read_to_string(path).map_err(|error| format!("cannot read '{path}': {error}"))
    }
}

fn dispatch_project(args: &[String]) -> Result<u8, String> {
    if args.is_empty() || args == ["--help"] || args == ["-h"] {
        namespace_help("project");
        return Ok(0);
    }
    if args.len() > 1 && (args[1] == "--help" || args[1] == "-h") {
        match args[0].as_str() {
            "build" => println!("Usage: jenkins-knowledge project build <profile.yml> <output-package-dir>\n\nBuild a Knowledge Package from a collection profile."),
            "validate" => println!("Usage: jenkins-knowledge project validate <catalog.json> <schema.json>\n\nValidate a catalog against the repository JSON Schema."),
            _ => namespace_help("project"),
        }
        return Ok(0);
    }
    match args[0].as_str() {
        "build" => {
            let mut forwarded = vec!["build".to_owned()];
            forwarded.extend_from_slice(&args[1..]);
            run_sibling("knowledge-builder", &forwarded)
        }
        "validate" => run_sibling("catalog-validator", &args[1..]),
        command => Err(format!(
            "unknown project command '{command}'. Run 'jenkins-knowledge project --help'.",
        )),
    }
}

fn dispatch_config(args: &[String]) -> Result<u8, String> {
    if args.is_empty() || args == ["--help"] || args == ["-h"] {
        namespace_help("config");
        return Ok(0);
    }
    if args.len() > 1 && (args[1] == "--help" || args[1] == "-h") {
        match args[0].as_str() {
            "show" => println!("Usage: jenkins-knowledge config show\n\nPrint the selected package path and selection source."),
            "path" => println!("Usage: jenkins-knowledge config path\n\nPrint only the selected package path."),
            _ => namespace_help("config"),
        }
        return Ok(0);
    }
    if args.len() != 1 {
        return Err("config show/path does not accept additional arguments".into());
    }
    let (path, source) = select_package_with_source(&[])?;
    match args[0].as_str() {
        "show" => {
            println!("package: {path}");
            println!("source: {source}");
        }
        "path" => println!("{path}"),
        command => {
            return Err(format!(
                "unknown config command '{command}'. Run 'jenkins-knowledge config --help'.",
            ))
        }
    }
    Ok(0)
}

fn dispatch_completion(args: &[String]) -> Result<u8, String> {
    if args.len() == 2 && args[0] == "generate" && (args[1] == "--help" || args[1] == "-h") {
        println!("Usage: jenkins-knowledge completion generate <bash|zsh|fish>\n\nGenerate a completion script for the selected shell and print it to stdout.");
        return Ok(0);
    }
    if args.len() != 2 || args[0] != "generate" {
        if args.is_empty() || args == ["--help"] || args == ["-h"] {
            namespace_help("completion");
            return Ok(0);
        }
        return Err("usage: jenkins-knowledge completion generate <bash|zsh|fish>".into());
    }
    match args[1].as_str() {
        "bash" => print!("{}", bash_completion()),
        "zsh" => print!("{}", zsh_completion()),
        "fish" => print!("{}", fish_completion()),
        shell => {
            return Err(format!(
                "unsupported shell '{shell}'; expected bash, zsh, or fish",
            ))
        }
    }
    Ok(0)
}

fn normalize_package_args(args: &[String], discovered_package: String) -> Vec<String> {
    let mut normalized = Vec::with_capacity(args.len() + 2);
    let mut has_package = false;
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        if arg == "--package" || arg == "-p" {
            let value = args.get(index + 1).cloned().unwrap_or_default();
            normalized.push("--package".to_owned());
            normalized.push(value);
            has_package = true;
            index += 2;
        } else if let Some(value) = arg.strip_prefix("--package=") {
            normalized.push("--package".to_owned());
            normalized.push(value.to_owned());
            has_package = true;
            index += 1;
        } else {
            normalized.push(arg.clone());
            index += 1;
        }
    }
    if !has_package {
        normalized.splice(0..0, ["--package".to_owned(), discovered_package]);
    }
    normalized
}

fn select_package(args: &[String]) -> Result<String, String> {
    Ok(select_package_with_source(args)?.0)
}

fn select_package_with_source(args: &[String]) -> Result<(String, &'static str), String> {
    for (index, arg) in args.iter().enumerate() {
        if arg == "--package" || arg == "-p" {
            let path = args.get(index + 1).ok_or("missing value for --package")?;
            return Ok((path.clone(), "command line (--package)"));
        }
        if let Some(path) = arg.strip_prefix("--package=") {
            return Ok((path.to_owned(), "command line (--package)"));
        }
    }
    if let Some(path) = env::var_os("JENKINS_KNOWLEDGE_PACKAGE") {
        return Ok((
            path.to_string_lossy().into_owned(),
            "JENKINS_KNOWLEDGE_PACKAGE",
        ));
    }
    let current = env::current_dir()
        .map_err(|error| format!("cannot determine current directory: {error}"))?;
    for directory in current.ancestors() {
        if is_package_dir(directory) {
            return Ok((
                directory.to_string_lossy().into_owned(),
                "discovered manifest.json",
            ));
        }
    }
    Err("no Knowledge Package selected. Pass --package <dir>, set JENKINS_KNOWLEDGE_PACKAGE, or run from a directory containing manifest.json.".into())
}

fn is_package_dir(directory: &Path) -> bool {
    let manifest = directory.join("manifest.json");
    if !manifest.is_file() {
        return false;
    }
    fs::read_to_string(manifest)
        .ok()
        .and_then(|contents| serde_json::from_str::<serde_json::Value>(&contents).ok())
        .is_some_and(|value| {
            value
                .get("catalog")
                .and_then(serde_json::Value::as_str)
                .is_some()
        })
}

fn run_sibling(name: &str, args: &[String]) -> Result<u8, String> {
    let current = env::current_exe()
        .map_err(|error| format!("cannot locate jenkins-knowledge executable: {error}"))?;
    let directory = current
        .parent()
        .ok_or("cannot locate executable directory")?;
    let executable = sibling_path(directory, name);
    if !executable.is_file() {
        return Err(format!("required executable '{}' was not found beside '{}'; install the complete Jenkins Knowledge binary bundle", executable.display(), current.display()));
    }
    let status = Command::new(&executable)
        .args(args)
        .status()
        .map_err(|error| format!("cannot start {}: {error}", executable.display()))?;
    Ok(status.code().unwrap_or(1).clamp(0, 255) as u8)
}

fn sibling_path(directory: &Path, name: &str) -> PathBuf {
    #[cfg(windows)]
    let name = format!("{name}.exe");
    #[cfg(not(windows))]
    let name = name.to_owned();
    directory.join(name)
}

fn bash_completion() -> &'static str {
    r#"_jenkins_knowledge() {
  local cur prev
  cur="${COMP_WORDS[COMP_CWORD]}"
  prev="${COMP_WORDS[COMP_CWORD-1]}"
  local root="lsp mcp runtime format lint project config completion version --help --version --color"
  local runtime="search list get examples step steps globals declarative types library-symbols plugin-symbols controller plugins sources source-files symbol-source source coverage compatibility"
  if [[ "${COMP_WORDS[1]}" == "runtime" && ${COMP_CWORD} -ge 2 ]]; then
    COMPREPLY=( $(compgen -W "${runtime}" -- "${cur}") )
  else
    COMPREPLY=( $(compgen -W "${root}" -- "${cur}") )
  fi
}
complete -F _jenkins_knowledge jenkins-knowledge
"#
}

fn zsh_completion() -> &'static str {
    r#"#compdef jenkins-knowledge
_arguments '1:command:(lsp mcp runtime format lint project config completion version)' '*:argument:'
"#
}

fn fish_completion() -> &'static str {
    r#"complete -c jenkins-knowledge -f -a 'lsp mcp runtime format lint project config completion version'
complete -c jenkins-knowledge -n '__fish_seen_subcommand_from runtime' -a 'search list get examples step steps globals declarative types library-symbols plugin-symbols controller plugins sources source-files symbol-source source coverage compatibility'
"#
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_completions_only_register_the_canonical_command() {
        assert!(bash_completion().contains("jenkins-knowledge"));
        assert!(!bash_completion().contains(" jk"));
        assert!(zsh_completion().contains("#compdef jenkins-knowledge"));
        assert!(!zsh_completion().contains("jk"));
        assert!(fish_completion().contains("complete -c jenkins-knowledge"));
        assert!(!fish_completion().contains("complete -c jk"));
        assert!(bash_completion().contains("format lint"));
        assert!(zsh_completion().contains("format lint"));
        assert!(fish_completion().contains("format lint"));
    }

    #[test]
    fn color_auto_respects_terminal_and_no_color_convention() {
        assert!(!color_enabled(ColorMode::Auto, false));
        assert!(!color_enabled(ColorMode::Never, true));
        assert!(color_enabled(ColorMode::Always, false));
    }

    #[test]
    fn package_directory_requires_a_manifest_with_catalog_reference() {
        let root =
            env::temp_dir().join(format!("jenkins-knowledge-cli-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("manifest.json"), r#"{"profile":"test"}"#).unwrap();
        assert!(!is_package_dir(&root));
        fs::write(
            root.join("manifest.json"),
            r#"{"profile":"test","catalog":"catalog.json"}"#,
        )
        .unwrap();
        assert!(is_package_dir(&root));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn sibling_executable_name_is_platform_aware() {
        let path = sibling_path(Path::new("/tmp"), "jenkins-mcp");
        #[cfg(windows)]
        assert!(path.ends_with("jenkins-mcp.exe"));
        #[cfg(not(windows))]
        assert!(path.ends_with("jenkins-mcp"));
    }

    #[test]
    fn package_overrides_are_normalized_for_companion_binaries() {
        let explicit = normalize_package_args(
            &["-p".into(), "./explicit".into(), "search".into()],
            "./discovered".into(),
        );
        assert_eq!(explicit, ["--package", "./explicit", "search"]);

        let equals = normalize_package_args(
            &["--package=./explicit".into(), "search".into()],
            "./discovered".into(),
        );
        assert_eq!(equals, ["--package", "./explicit", "search"]);

        let discovered = normalize_package_args(&["search".into()], "./discovered".into());
        assert_eq!(discovered, ["--package", "./discovered", "search"]);
    }

    #[test]
    fn format_command_only_rewrites_with_explicit_write_flag() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("Jenkinsfile");
        fs::write(&path, "pipeline{agent any}").unwrap();
        let path = path.to_string_lossy().into_owned();

        assert_eq!(dispatch_format(std::slice::from_ref(&path)).unwrap(), 0);
        assert_eq!(fs::read_to_string(&path).unwrap(), "pipeline{agent any}");
        assert_eq!(
            dispatch_format(&[path.clone(), "--write".into()]).unwrap(),
            0
        );
        assert_ne!(fs::read_to_string(&path).unwrap(), "pipeline{agent any}");
    }

    #[test]
    fn lint_command_returns_one_when_findings_exist() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("Unused.groovy");
        fs::write(&path, "def unused = 1").unwrap();
        let path = path.to_string_lossy().into_owned();
        assert_eq!(dispatch_lint(&[path]).unwrap(), 1);
    }

    #[test]
    fn all_runtime_commands_have_help_descriptions() {
        assert!(RUNTIME_COMMANDS
            .iter()
            .all(|(name, description)| !name.is_empty() && !description.is_empty()));
    }
}
