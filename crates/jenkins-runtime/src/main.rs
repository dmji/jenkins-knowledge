use jenkins_runtime::{Runtime, SearchOptions, DEFAULT_SEARCH_LIMIT, MAX_SEARCH_RESULTS};
use serde_json::{json, Value};
use std::{env, process};

fn usage() {
    eprintln!("Usage: jenkins-knowledge runtime --package <dir|manifest.json> [--profile <name>] <command> [arguments] [--kind <kind>] [--source <source-id>] [--controller <id|name|url>] [--source-kind <kind>] [--plugin <id>] [--owner <name>] [--type <type>] [--context <context>] [--confidence <level>] [--limit <1..100>] [--offset <0..10000>] [--start-line <n> --end-line <n>] [--max-bytes <1..1048576>] [--byte-offset <n>] [--format json|text]");
    eprintln!("Commands: search <query>, list, get <name-or-id>, examples <name-or-id>, step <step-name>, steps, globals, declarative, types, library-symbols, plugin-symbols, controller, plugins, sources, source-files [--source <id>], symbol-source <name-or-id>, source <package-relative-path>, coverage, compatibility");
}

fn main() {
    if let Err(error) = run() {
        eprintln!("error: {error}");
        process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    run_args(env::args().skip(1))
}

pub fn run_embedded(args: &[String]) -> Result<(), String> {
    run_args(args.iter().cloned()).map_err(|error| error.to_string())
}

fn run_args(mut args: impl Iterator<Item = String>) -> Result<(), Box<dyn std::error::Error>> {
    let mut package = None;
    let mut profile = None;
    let mut positional = Vec::new();
    let mut kind = None;
    let mut source = None;
    let mut controller = None;
    let mut source_kind = None;
    let mut context = None;
    let mut plugin = None;
    let mut owner = None;
    let mut type_name = None;
    let mut confidence = None;
    let mut limit = DEFAULT_SEARCH_LIMIT;
    let mut offset = 0usize;
    let mut start_line = None;
    let mut end_line = None;
    let mut max_bytes = None;
    let mut byte_offset = 0usize;
    let mut format = "json".to_owned();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--package" | "-p" => package = args.next(),
            "--profile" => profile = args.next(),
            "--kind" => kind = args.next(),
            "--source" => source = args.next(),
            "--controller" => controller = args.next(),
            "--source-kind" => source_kind = args.next(),
            "--context" => context = args.next(),
            "--plugin" => plugin = args.next(),
            "--owner" => owner = args.next(),
            "--type" => type_name = args.next(),
            "--confidence" => confidence = args.next(),
            "--limit" => limit = args.next().ok_or("missing value for --limit")?.parse()?,
            "--offset" => offset = args.next().ok_or("missing value for --offset")?.parse()?,
            "--start-line" => start_line = Some(args.next().ok_or("missing value for --start-line")?.parse()?),
            "--end-line" => end_line = Some(args.next().ok_or("missing value for --end-line")?.parse()?),
            "--max-bytes" => max_bytes = Some(args.next().ok_or("missing value for --max-bytes")?.parse()?),
            "--byte-offset" => byte_offset = args.next().ok_or("missing value for --byte-offset")?.parse()?,
            "--format" => format = args.next().ok_or("missing value for --format")?,
            "-h" | "--help" => {
                usage();
                return Ok(());
            }
            _ => positional.push(arg),
        }
    }
    let package = package.ok_or("missing required --package")?;
    let command = positional.first().ok_or("missing command")?;
    let query = positional.get(1).map(String::as_str).unwrap_or("");
    if !matches!(format.as_str(), "json" | "text") {
        return Err("--format must be 'json' or 'text'".into());
    }
    if start_line.is_some() != end_line.is_some() {
        return Err("--start-line and --end-line must be supplied together".into());
    }
    let line_range = start_line.zip(end_line);
    let runtime = Runtime::open(package)?;
    if let Some(requested) = profile {
        if requested != runtime.profile() {
            return Err(format!(
                "requested profile '{requested}' does not match package profile '{}'; select the matching package explicitly",
                runtime.profile()
            )
            .into());
        }
    }
    if !(1..=MAX_SEARCH_RESULTS).contains(&limit) {
        return Err(format!("--limit must be between 1 and {MAX_SEARCH_RESULTS}").into());
    }
    let search_options = SearchOptions {
        query: if command == "search" { query.to_owned() } else { String::new() },
        kind, source: source.clone(), controller, plugin, owner, type_name, confidence,
        prefix: None, contexts: context.map(|value| vec![value]), kinds: None, source_kind,
        limit,
    };
    let output = match command.as_str() {
        "search" | "list" => {
            let page = runtime.search_page(&search_options, offset)?;
            let returned = page.results.len();
            let next_offset = if page.has_more { Some(page.offset + returned) } else { None };
            json!({
                "profile": runtime.profile(),
                "offset": page.offset,
                "limit": page.limit,
                "total": page.total,
                "returned": returned,
                "hasMore": page.has_more,
                "nextOffset": next_offset,
                "results": page.results
            })
        },
        "coverage" => json!({"profile": runtime.profile(), "coverage": runtime.coverage()}),
        "compatibility" => runtime.compatibility_report(None),
        "controller" => json!({"profile": runtime.profile(), "controller": runtime.controller_details()}),
        "plugins" => json!({"profile": runtime.profile(), "status": runtime.plugin_inventory_status(), "plugins": runtime.plugins()}),
        "sources" => json!({"profile": runtime.profile(), "sources": runtime.source_details()}),
        "source-files" => runtime.source_files(source.as_deref(), offset, limit)?,
        "symbol-source" => runtime.source_for_symbol(query)?,
        "source" => runtime.read_source_file(query, line_range, max_bytes, byte_offset)?,
        "steps" | "globals" | "declarative" | "types" | "library-symbols" | "plugin-symbols" => {
            let mut options = search_options.clone();
            let result_key = match command.as_str() {
                "steps" => { options.kind = Some("step".into()); "steps" }
                "globals" => { options.kind = Some("global-variable".into()); "globals" }
                "declarative" => { options.kind = Some("declarative-directive".into()); "constructs" }
                "types" => { options.kind = Some("class".into()); "types" }
                "library-symbols" => { options.source_kind = Some("shared-library".into()); "symbols" }
                _ => { options.source_kind = Some("plugin".into()); "symbols" }
            };
            let page = runtime.search_page(&options, offset)?;
            let page_offset = page.offset;
            let page_total = page.total;
            let page_limit = page.limit;
            let page_has_more = page.has_more;
            let returned = page.results.len();
            let next_offset = if page_has_more { Some(page_offset + returned) } else { None };
            let results = if matches!(command.as_str(), "steps" | "types") {
                page.results.iter().filter_map(|symbol| symbol["id"].as_str().and_then(|id| {
                    if command == "steps" { runtime.pipeline_step(id).ok() } else { runtime.get(id).ok() }
                })).collect::<Vec<_>>()
            } else { page.results };
            let mut response = json!({"profile": runtime.profile(), "offset": page_offset, "total": page_total, "returned": returned, "limit": page_limit, "hasMore": page_has_more, "nextOffset": next_offset});
            response[result_key] = json!(results);
            response
        },
        "get" => runtime.get(query)?,
        "examples" => runtime.examples(query)?,
        "step" => runtime.pipeline_step(query)?,
        _ => {
            usage();
            return Err(format!("unknown command '{command}'").into());
        }
    };
    if format == "text" {
        println!("{}", render_text(command, &output));
    } else {
        println!("{}", serde_json::to_string_pretty(&output)?);
    }
    Ok(())
}

fn render_text(command: &str, output: &Value) -> String {
    match command {
        "source" => {
            let file = &output["file"];
            let mut rendered = format!(
                "{} [{} @ {}]\n",
                file["relativePath"].as_str().unwrap_or("source"),
                file["sourceId"].as_str().unwrap_or("unknown source"),
                file["revision"].as_str().unwrap_or("unknown revision")
            );
            if let Some(start) = output["range"]["startLine"].as_u64() {
                rendered.push_str(&format!("[lines {}-{}]\n", start, output["range"]["endLine"]));
            } else if let Some(start) = output["range"]["startByteOffset"].as_u64() {
                rendered.push_str(&format!("[bytes {}-{}]\n", start, output["range"]["endByteOffset"]));
            }
            if let Some(content) = output["content"].as_str() {
                rendered.push_str(content);
            } else if let Some(content) = output["contentHex"].as_str() {
                rendered.push_str("Binary source (hex):\n");
                rendered.push_str(content);
            }
            if output["truncated"] == true {
                rendered.push_str(&format!("\n[truncated; continue at byte {}]", output["nextByteOffset"]));
            } else if output["complete"] == false && output["range"].is_null() {
                rendered.push_str("\n[partial source]");
            }
            rendered
        }
        "source-files" => {
            let files = output["files"].as_array().map(Vec::as_slice).unwrap_or(&[]);
            if files.is_empty() {
                return "No packaged source files found.".into();
            }
            files.iter().map(|file| format!(
                "{} ({})  {} bytes  {} @ {}",
                file["path"].as_str().unwrap_or("?"),
                file["relativePath"].as_str().unwrap_or("?"),
                file["size"].as_u64().unwrap_or_default(),
                file["sourceId"].as_str().unwrap_or("?"),
                file["revision"].as_str().unwrap_or("?")
            )).collect::<Vec<_>>().join("\n")
        }
        "symbol-source" => {
            let symbol = &output["symbol"];
            let mut lines = vec![format!(
                "{} [{}] — {}",
                symbol["name"].as_str().unwrap_or("symbol"),
                symbol["id"].as_str().unwrap_or("unknown id"),
                symbol["confidence"].as_str().unwrap_or("unknown confidence")
            )];
            let files = output["files"].as_array().map(Vec::as_slice).unwrap_or(&[]);
            if files.is_empty() {
                lines.push("No matching source payload is included in this package.".into());
            } else {
                for file in files {
                    lines.push(format!(
                        "{}  [{} @ {}]",
                        file["path"].as_str().unwrap_or("?"),
                        file["sourceId"].as_str().unwrap_or("?"),
                        file["revision"].as_str().unwrap_or("?")
                    ));
                }
            }
            lines.join("\n")
        }
        "get" | "step" => {
            let mut lines = vec![format!(
                "{} [{}] — {}",
                output["name"].as_str().unwrap_or("symbol"),
                output["id"].as_str().unwrap_or("unknown id"),
                output["confidence"].as_str().unwrap_or("unknown confidence")
            )];
            if let Some(signature) = output["signature"].as_str() { lines.push(signature.into()); }
            if let Some(description) = output["description"].as_str() { lines.push(description.into()); }
            lines.join("\n")
        }
        "search" | "list" | "steps" | "globals" | "declarative" | "types" | "library-symbols" | "plugin-symbols" => {
            let key = match command { "steps" => "steps", "globals" => "globals", "declarative" => "constructs", "types" => "types", "library-symbols" | "plugin-symbols" => "symbols", _ => "results" };
            let results = output[key].as_array().map(Vec::as_slice).unwrap_or(&[]);
            if results.is_empty() { return "No matching symbols.".into(); }
            results.iter().map(|item| format!(
                "{}  [{}]  {}",
                item["name"].as_str().unwrap_or("?"),
                item["id"].as_str().unwrap_or("?"),
                item["signature"].as_str().unwrap_or("")
            )).collect::<Vec<_>>().join("\n")
        }
        _ => serde_json::to_string_pretty(output).unwrap_or_else(|_| output.to_string()),
    }
}
