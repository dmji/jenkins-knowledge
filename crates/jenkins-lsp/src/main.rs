use crossbeam_channel::RecvTimeoutError;
use groovy_analysis::{closure::{resolve_closure_member, ClosureMemberResolution, ClosureReceiverKind}, index_classpath, members_of_type, ExternalMember, GroovyVersion, KnowledgePackageIndex, SemanticModel, Symbol, SymbolKind, TypeProvider, WorkspaceIndex};
use groovy_syntax::{position_to_byte, GroovyDocument, PositionEncoding, SyntaxNode, SyntaxRange, TextPosition};
use jenkins_runtime::{Runtime, SearchOptions, MAX_SEARCH_OFFSET, MAX_SEARCH_RESULTS};
use lsp_server::{Connection, Message, Notification, Request, Response};
use serde_json::{json, Value};
use std::{collections::{HashMap, HashSet}, error::Error, fs, path::{Path, PathBuf}, sync::{atomic::{AtomicBool, Ordering}, mpsc::{self, Receiver}, Arc, Mutex}, thread::{self, JoinHandle}, time::{Duration, SystemTime, UNIX_EPOCH}};

fn log(connection: &Connection, message: impl Into<String>, kind: i64) {
    let notification = Notification::new(
        "window/logMessage".into(),
        json!({"type": kind, "message": message.into()}),
    );
    let _ = connection.sender.send(Message::Notification(notification));
}

fn open_runtime(settings: &Value, workspace_root: Option<&Path>) -> Result<Runtime, Box<dyn Error>> {
    let package = settings.get("packagePath").and_then(Value::as_str)
        .filter(|path| !path.is_empty())
        .ok_or("set jenkinsKnowledge.packagePath to a Knowledge Package directory")?;
    let package_path = PathBuf::from(package);
    let package_path = if package_path.is_absolute() {
        package_path
    } else if let Some(root) = workspace_root {
        root.join(package_path)
    } else {
        package_path
    };
    let runtime = Runtime::open(package_path)?;
    if let Some(profile) = settings.get("profile").and_then(Value::as_str) {
        if !profile.is_empty() && profile != runtime.profile() {
            return Err(format!("configured profile '{profile}' does not match package profile '{}'; select the matching package", runtime.profile()).into());
        }
    }
    Ok(runtime)
}

fn configure_knowledge_package(index: &mut WorkspaceIndex, runtime: Option<&Runtime>) {
    if let Some(runtime) = runtime {
        index.set_knowledge_package(KnowledgePackageIndex::from_runtime(runtime));
    } else {
        index.clear_knowledge_package();
    }
}

fn java_stub_root() -> PathBuf {
    std::env::temp_dir().join(format!(
        "jenkins-knowledge-java-stubs-{}",
        std::process::id()
    ))
}

fn configure_java_classpath(
    workspace_index: &mut WorkspaceIndex,
    settings: &Value,
    workspace_roots: &[PathBuf],
    connection: &Connection,
) {
    if let Some(version) = settings.get("groovyVersion").and_then(Value::as_str).and_then(GroovyVersion::parse) {
        workspace_index.set_groovy_version(version);
    }
    let paths = settings.get("javaClasspath").and_then(Value::as_array)
        .into_iter().flatten().filter_map(Value::as_str)
        .flat_map(|path| {
            let path = PathBuf::from(path);
            if path.is_absolute() || workspace_roots.is_empty() {
                vec![path]
            } else {
                workspace_roots.iter().map(|root| root.join(&path)).collect()
            }
        }).collect::<Vec<_>>();
    let release = settings.get("javaTargetRelease").and_then(Value::as_u64)
        .and_then(|value| u16::try_from(value).ok()).unwrap_or(21);
    let index = index_classpath(&paths, release);
    for diagnostic in index.diagnostics() {
        log(connection, format!("Java classpath '{}': {}", diagnostic.path.display(), diagnostic.message), 2);
    }
    log(connection, format!("Indexed {} Java classpath types", index.types().count()), 3);
    workspace_index.set_java_classpath(index);
}

fn settings(params: &Value) -> &Value {
    let settings = params.get("settings").unwrap_or(params);
    settings.get("jenkinsKnowledge").unwrap_or(settings)
}

fn word_at(text: &str, line_number: usize, utf16_column: usize) -> Option<String> {
    let line = text.lines().nth(line_number)?;
    let mut byte_column = 0;
    let mut units = 0;
    for (index, character) in line.char_indices() {
        if units >= utf16_column { break; }
        units += character.len_utf16();
        byte_column = index + character.len_utf8();
    }
    if units < utf16_column { byte_column = line.len(); }

    let mut start = byte_column;
    while start > 0 {
        let previous = line[..start].char_indices().next_back()?;
        if !(previous.1.is_alphanumeric() || matches!(previous.1, '_' | '$')) { break; }
        start = previous.0;
    }
    let mut end = byte_column;
    while end < line.len() {
        let character = line[end..].chars().next()?;
        if !(character.is_alphanumeric() || matches!(character, '_' | '$')) { break; }
        end += character.len_utf8();
    }
    (start < end).then(|| line[start..end].to_string())
}

fn prefix_at(text: &str, line_number: usize, utf16_column: usize) -> String {
    let Some(line) = text.lines().nth(line_number) else { return String::new(); };
    let mut byte_column = 0;
    let mut units = 0;
    for (index, character) in line.char_indices() {
        if units + character.len_utf16() > utf16_column { break; }
        units += character.len_utf16();
        byte_column = index + character.len_utf8();
    }
    let mut start = byte_column;
    while start > 0 {
        let Some((index, character)) = line[..start].char_indices().next_back() else { break; };
        if !(character.is_alphanumeric() || matches!(character, '_' | '$')) { break; }
        start = index;
    }
    line[start..byte_column].to_owned()
}

const MAX_CONTEXT_SCAN_BYTES: usize = 1024 * 1024;

fn relevant_block(name: &str) -> Option<&'static str> {
    match name {
        "pipeline" | "stages" | "stage" | "steps" | "post" | "script" | "agent"
        | "environment" | "options" | "parameters" | "triggers" | "tools" | "when"
        | "parallel" | "matrix" | "axes" | "excludes" | "input" => {
            // The matched token is one of the static literals above.
            Some(match name {
                "pipeline" => "pipeline",
                "stages" => "stages",
                "stage" => "stage",
                "steps" => "steps",
                "post" => "post",
                "script" => "script",
                "agent" => "agent",
                "environment" => "environment",
                "options" => "options",
                "parameters" => "parameters",
                "triggers" => "triggers",
                "tools" => "tools",
                "when" => "when",
                "parallel" => "parallel",
                "matrix" => "matrix",
                "axes" => "axes",
                "excludes" => "excludes",
                "input" => "input",
                _ => unreachable!(),
            })
        }
        _ => None,
    }
}

fn skip_quoted_string(bytes: &[u8], start: usize) -> usize {
    let quote = bytes[start];
    let triple = bytes.get(start..start + 3) == Some(&[quote, quote, quote]);
    let delimiter = if triple { 3 } else { 1 };
    let mut index = start + delimiter;
    while index < bytes.len() {
        if bytes[index] == b'\\' {
            index = (index + 2).min(bytes.len());
        } else if triple && bytes.get(index..index + 3) == Some(&[quote, quote, quote]) {
            return index + 3;
        } else if !triple && bytes[index] == quote {
            return index + 1;
        } else {
            index += 1;
        }
    }
    bytes.len()
}

fn skip_slashy_string(bytes: &[u8], start: usize) -> usize {
    let mut index = start + 1;
    while index < bytes.len() {
        if bytes[index] == b'\\' {
            index = (index + 2).min(bytes.len());
        } else if bytes[index] == b'/' {
            return index + 1;
        } else {
            index += 1;
        }
    }
    bytes.len()
}

fn skip_dollar_slashy_string(bytes: &[u8], start: usize) -> usize {
    let mut index = start + 2;
    while index < bytes.len() {
        if bytes[index] == b'$' && (bytes.get(index + 1) == Some(&b'$') || bytes.get(index + 1) == Some(&b'/')) {
            index += 2;
        } else if bytes[index] == b'/' && bytes.get(index + 1) == Some(&b'$') {
            return index + 2;
        } else {
            index += 1;
        }
    }
    bytes.len()
}

fn slashy_string_can_start(bytes: &[u8], index: usize) -> bool {
    let mut previous = index;
    while previous > 0 && bytes[previous - 1].is_ascii_whitespace() {
        previous -= 1;
    }
    if previous == 0 {
        return true;
    }
    if matches!(bytes[previous - 1], b'=' | b'(' | b'[' | b'{' | b',' | b':' | b';'
        | b'!' | b'?' | b'&' | b'|' | b'~' | b'>') {
        return true;
    }
    let end = previous;
    while previous > 0 && (bytes[previous - 1].is_ascii_alphanumeric()
        || matches!(bytes[previous - 1], b'_' | b'$')) {
        previous -= 1;
    }
    let word = &bytes[previous..end];
    word == b"return" || word == b"throw" || word == b"case"
        || word == b"in" || word == b"assert"
}

/// Return the relevant Declarative block stack before the cursor. This is a
/// bounded lexical recognizer, not a Groovy parser: it skips comments and all
/// Groovy string literal forms and only accepts block names at statement starts
/// outside map/list literals and ordinary Groovy closures.
#[derive(Clone, Debug)]
struct IdentifierOccurrence {
    name: String,
    start: usize,
    end: usize,
    line: usize,
    character: usize,
    end_character: usize,
    statement_start: bool,
    declarative: bool,
    context: Option<&'static str>,
}

fn scan_source(source: &str, collect_identifiers: bool) -> Option<(Vec<&'static str>, Vec<IdentifierOccurrence>)> {
    if source.len() > MAX_CONTEXT_SCAN_BYTES {
        return None;
    }
    let bytes = source.as_bytes();
    let mut stack: Vec<Option<&'static str>> = Vec::new();
    let mut candidate = None;
    let mut parentheses = 0usize;
    let mut brackets = 0usize;
    let mut statement_start = true;
    let mut last_significant = None;
    let mut index = 0usize;
    let mut identifiers = Vec::new();

    while index < bytes.len() {
        match bytes[index] {
            b'/' if bytes.get(index + 1) == Some(&b'/') => {
                index += 2;
                while index < bytes.len() && bytes[index] != b'\n' {
                    index += 1;
                }
            }
            b'/' if bytes.get(index + 1) == Some(&b'*') => {
                index += 2;
                while index + 1 < bytes.len()
                    && !(bytes[index] == b'*' && bytes[index + 1] == b'/')
                {
                    index += 1;
                }
                index = (index + 2).min(bytes.len());
            }
            b'$' if bytes.get(index + 1) == Some(&b'/') => {
                index = skip_dollar_slashy_string(bytes, index);
                statement_start = false;
                last_significant = Some(b'$');
            }
            b'\'' | b'"' => {
                index = skip_quoted_string(bytes, index);
                statement_start = false;
                last_significant = Some(b'"');
            }
            b'/' if slashy_string_can_start(bytes, index) => {
                index = skip_slashy_string(bytes, index);
                statement_start = false;
                last_significant = Some(b'\"');
            }
            b'\n' => {
                if parentheses == 0 && brackets == 0
                    && !matches!(last_significant, Some(b'.' | b'=' | b',' | b':' | b'(' | b'['
                        | b'+' | b'-' | b'*' | b'/' | b'&' | b'|' | b'?' | b'!')) {
                    statement_start = true;
                    if last_significant == Some(b')') {
                        candidate = None;
                    }
                }
                index += 1;
            }
            byte if byte.is_ascii_whitespace() => index += 1,
            b'{' => {
                let declarative_parent = stack.iter().all(|block| {
                    block.is_some_and(|name| name != "script")
                });
                let opened = if declarative_parent && parentheses == 0 && brackets == 0 {
                    candidate.take()
                } else {
                    None
                };
                stack.push(opened);
                statement_start = true;
                last_significant = Some(b'{');
                index += 1;
            }
            b'}' => {
                stack.pop();
                candidate = None;
                statement_start = true;
                last_significant = Some(b'}');
                index += 1;
            }
            b'(' => {
                parentheses = parentheses.saturating_add(1);
                statement_start = false;
                last_significant = Some(b'(');
                index += 1;
            }
            b')' => {
                parentheses = parentheses.saturating_sub(1);
                statement_start = false;
                last_significant = Some(b')');
                index += 1;
            }
            b'[' => {
                brackets = brackets.saturating_add(1);
                candidate = None;
                statement_start = false;
                last_significant = Some(b'[');
                index += 1;
            }
            b']' => {
                brackets = brackets.saturating_sub(1);
                candidate = None;
                statement_start = false;
                last_significant = Some(b']');
                index += 1;
            }
            b';' => {
                candidate = None;
                statement_start = true;
                last_significant = Some(b';');
                index += 1;
            }
            b':' => {
                candidate = None;
                statement_start = false;
                last_significant = Some(b':');
                index += 1;
            }
            b'.' | b'=' | b'+' | b'-' | b'*' | b'%' | b'!' | b'?' | b'&' | b'|' | b'~' => {
                candidate = None;
                statement_start = false;
                last_significant = Some(bytes[index]);
                index += 1;
            }
            byte if byte.is_ascii_alphabetic() || matches!(byte, b'_' | b'$') => {
                let start = index;
                index += 1;
                while index < bytes.len()
                    && (bytes[index].is_ascii_alphanumeric()
                        || matches!(bytes[index], b'_' | b'$'))
                {
                    index += 1;
                }
                let in_groovy_expression = parentheses > 0 || brackets > 0
                    || stack.iter().any(|block| block.is_none() || *block == Some("script"));
                if collect_identifiers {
                    if identifiers.len() >= 20_000 { return None; }
                    identifiers.push(IdentifierOccurrence {
                        name: source[start..index].to_owned(),
                        start,
                        end: index,
                        line: 0,
                        character: 0,
                        end_character: 0,
                        statement_start,
                        declarative: stack.contains(&Some("pipeline"))
                            && stack.iter().all(Option::is_some)
                            && !stack.contains(&Some("script")),
                        context: if stack.iter().any(Option::is_none) {
                            Some("scripted")
                        } else {
                            stack.last().copied().flatten().or(Some("scripted"))
                        },
                    });
                }
                if statement_start && !in_groovy_expression {
                    candidate = relevant_block(&source[start..index]);
                }
                statement_start = false;
                last_significant = Some(bytes[index - 1]);
            }
            _ => {
                candidate = None;
                statement_start = false;
                last_significant = Some(bytes[index]);
                index += 1;
            }
        }
    }

    if collect_identifiers {
        let mut line_starts = vec![0usize];
        for (position, byte) in bytes.iter().enumerate() {
            if *byte == b'\n' { line_starts.push(position + 1); }
        }
        for identifier in &mut identifiers {
            let line_index = line_starts.partition_point(|start| *start <= identifier.start).saturating_sub(1);
            let line_start = line_starts[line_index];
            identifier.line = line_index;
            identifier.character = source[line_start..identifier.start].encode_utf16().count();
            identifier.end_character = identifier.character + source[identifier.start..identifier.end].encode_utf16().count();
        }
    }

    Some((stack.into_iter().flatten().collect(), identifiers))
}

fn scan_block_contexts(source: &str) -> Option<Vec<&'static str>> {
    scan_source(source, false).map(|(blocks, _)| blocks)
}

fn scan_identifiers(source: &str) -> Option<Vec<IdentifierOccurrence>> {
    scan_source(source, true).map(|(_, identifiers)| identifiers)
}

fn completion_context(text: &str, line: usize, character: usize) -> (String, Vec<String>, Vec<String>) {
    let prefix = prefix_at(text, line, character);
    let lines: Vec<_> = text.lines().take(line).collect();
    let mut before = lines.join("\n");
    if let Some(current) = text.lines().nth(line) {
        if !before.is_empty() { before.push('\n'); }
        let byte_column = current.char_indices()
            .scan(0usize, |units, (index, ch)| {
                let current_units = *units;
                *units += ch.len_utf16();
                Some((index, ch, current_units))
            })
            .take_while(|(_, ch, units)| *units + ch.len_utf16() <= character)
            .map(|(index, ch, _)| index + ch.len_utf8())
            .last().unwrap_or(0);
        before.push_str(&current[..byte_column]);
    }

    let blocks = scan_block_contexts(&before).unwrap_or_default();
    let in_script = blocks.contains(&"script");
    let in_steps = blocks.contains(&"steps");
    let in_post = blocks.contains(&"post");
    let declarative = blocks.contains(&"pipeline") && !in_script;
    let scripted = !declarative || in_script;
    let step_context = scripted || in_steps || in_post;
    let include_api_types = scripted;
    let mut contexts = vec!["pipeline".to_owned()];
    if scripted { contexts.push("scripted".into()); }
    for block in blocks {
        if block != "pipeline" && !contexts.iter().any(|context| context == block) {
            contexts.push(block.to_owned());
        }
    }
    let mut kinds = Vec::new();
    if step_context { kinds.push("step".into()); }
    kinds.push("global-variable".into());
    if declarative && !in_steps && !in_script { kinds.push("declarative-directive".into()); }
    if include_api_types {
        kinds.extend(["class".into(), "method".into(), "property".into(), "constructor".into()]);
    }
    (prefix, contexts, kinds)
}

fn supported_symbol(symbol: &Value) -> bool {
    let kind = symbol["kind"].as_str().unwrap_or_default();
    let source_kind = symbol["source"]["kind"].as_str().unwrap_or_default();
    matches!(kind, "step" | "declarative-directive" | "global-variable")
        || matches!(kind, "class" | "method" | "property" | "constructor")
            && matches!(source_kind, "plugin" | "jenkins-core" | "jenkins-controller" | "shared-library")
}

fn symbol_markdown(runtime: &Runtime, symbol: &Value) -> String {
    let detail = symbol["id"].as_str().and_then(|id| runtime.get(id).ok())
        .unwrap_or_else(|| symbol.clone());
    let name = detail["name"].as_str().unwrap_or("Unknown symbol");
    let kind = detail["kind"].as_str().unwrap_or("symbol");
    let signature = detail["signature"].as_str().unwrap_or("Signature unavailable");
    let description = detail["description"].as_str().unwrap_or("No description available.");
    let confidence = detail["confidence"].as_str().unwrap_or("unknown");
    let source = &detail["source"];
    let source_name = source["name"].as_str().or_else(|| detail["sourceId"].as_str()).unwrap_or("unknown source");
    let source_kind = source["kind"].as_str().unwrap_or("unknown kind");
    let revision = source["revision"].as_str().unwrap_or("unknown revision");
    let availability = detail["availability"]["status"].as_str().unwrap_or("unknown");
    let mut sections = vec![format!("**{name}** · {kind}"), format!("`{signature}`"), description.to_owned()];

    if let Some(parameters) = detail["parameters"].as_array().filter(|items| !items.is_empty()) {
        let rendered = parameters.iter().map(|parameter| {
            let name = parameter["name"].as_str().unwrap_or("arg");
            let ty = parameter["type"].as_str().or_else(|| parameter["genericType"].as_str()).unwrap_or("unknown type");
            let default = parameter["defaultValue"].as_str().map(|value| format!(" = `{value}`")).unwrap_or_default();
            let description = parameter["description"].as_str().map(|value| format!(" — {value}")).unwrap_or_default();
            format!("- `{name}: {ty}{default}`{description}")
        }).collect::<Vec<_>>().join("\n");
        sections.push(format!("**Parameters**\n{rendered}"));
    }
    if let Some(return_type) = detail["returnType"].as_str() {
        sections.push(format!("**Returns:** `{return_type}`"));
    }
    if let Some(overloads) = detail["overloads"].as_array().filter(|items| !items.is_empty()) {
        let rendered = overloads.iter().filter_map(Value::as_str).map(|value| format!("- `{value}`")).collect::<Vec<_>>().join("\n");
        if !rendered.is_empty() { sections.push(format!("**Overloads**\n{rendered}")); }
    }
    sections.push(format!("**Source:** {source_name} ({source_kind}) · revision `{revision}`"));
    if let Some(provenance) = source["manifestProvenance"]["name"].as_str() {
        sections.push(format!("**Source provenance:** {provenance}"));
    }
    sections.push(format!("**Availability:** {availability}"));
    let plugin_records = detail["executionConstraintsSummary"]["pluginAvailability"]["plugins"].as_array().cloned().unwrap_or_default();
    if !plugin_records.is_empty() {
        let rendered = plugin_records.iter().map(|plugin| {
            let inventory = &plugin["inventory"];
            let name = inventory["shortName"].as_str().or_else(|| inventory["name"].as_str()).unwrap_or_else(|| plugin["id"].as_str().unwrap_or("unknown plugin"));
            let version = inventory["version"].as_str().unwrap_or("unknown version");
            let active = inventory["active"].as_bool().map(|value| if value { "active" } else { "inactive" }).unwrap_or("state unknown");
            format!("- `{name}` · {version} · {active}")
        }).collect::<Vec<_>>().join("\n");
        let heading = if source_kind == "plugin" { "Plugin" } else { "Plugin dependencies" };
        sections.push(format!("**{heading}**\n{rendered}"));
    }
    if let Some(reason) = detail["availability"]["reason"].as_str() {
        sections.push(format!("**Availability evidence:** {reason}"));
    }
    let constraints = &detail["executionConstraintsSummary"];
    sections.push(format!("**CPS:** {} · **Sandbox:** {}",
        constraints["cps"].as_str().unwrap_or("unknown"),
        constraints["sandbox"].as_str().unwrap_or("unknown")));
    if let Some(contexts) = constraints["contexts"]["values"].as_array() {
        let contexts = contexts.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ");
        if !contexts.is_empty() { sections.push(format!("**Contexts:** {contexts}")); }
    }
    if let Some(references) = detail["typeReferences"].as_array().filter(|items| !items.is_empty()) {
        let rendered = references.iter().map(|reference| format!("- `{}`: {} ({})",
            reference["role"].as_str().unwrap_or("type"),
            reference["name"].as_str().unwrap_or("unknown"),
            reference["status"].as_str().unwrap_or("unknown")))
            .collect::<Vec<_>>().join("\n");
        sections.push(format!("**Type references**\n{rendered}"));
    }
    if kind == "class" {
        let members = detail["members"].as_array().into_iter().flatten().take(30).map(|member| {
            format!("- `{}` ({})", member["signature"].as_str().or_else(|| member["name"].as_str()).unwrap_or("unknown member"), member["kind"].as_str().unwrap_or("member"))
        }).collect::<Vec<_>>().join("\n");
        sections.push(format!("**Members ({})**\n{}", detail["membersStatus"].as_str().unwrap_or("unknown"), if members.is_empty() { "No member declarations are available." } else { &members }));
    }
    if let Some(provenance) = detail["provenance"].as_array().filter(|items| !items.is_empty()) {
        let provenance = provenance.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ");
        sections.push(format!("**Provenance:** {provenance}"));
    }
    if let Some(fields) = detail["fieldEvidence"].as_object().filter(|fields| !fields.is_empty()) {
        let rendered = fields.iter().map(|(field, value)| format!("{field}: {}", value.as_str().unwrap_or("unknown"))).collect::<Vec<_>>().join(", ");
        sections.push(format!("**Field evidence:** {rendered}"));
    }
    sections.push(format!("**Confidence:** {confidence} · **Profile:** {}", runtime.profile()));
    sections.join("\n\n")
}


fn normalized_repository(value: &str) -> Option<String> {
    let value = value.trim().trim_end_matches('/');
    let (host, path) = if let Some(remote) = value.strip_prefix("git@") {
        remote.split_once(':')?
    } else if let Some(remote) = value.strip_prefix("ssh://") {
        remote.strip_prefix("git@").unwrap_or(remote).split_once('/')?
    } else {
        let remote = value.strip_prefix("https://").filter(|remote| !remote.contains('@'))?;
        remote.split_once('/')?
    };
    let path = path.trim_end_matches(".git").trim_end_matches('/');
    let segments = path.split('/').collect::<Vec<_>>();
    if host.is_empty() || host.contains(['?', '#', '@', ':'])
        || segments.len() < 2
        || segments.iter().any(|part| part.is_empty() || *part == "." || *part == ".."
            || !part.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.')))
    {
        return None;
    }
    Some(format!("{}/{}", host.to_ascii_lowercase(), path))
}

fn git_config_path(repository_root: &Path) -> Option<PathBuf> {
    let dot_git = repository_root.join(".git");
    if dot_git.is_dir() {
        return Some(dot_git.join("config"));
    }
    let pointer = fs::read_to_string(&dot_git).ok()?;
    let git_dir = pointer.lines().find_map(|line| line.trim().strip_prefix("gitdir:"))?.trim();
    let git_dir = PathBuf::from(git_dir);
    let git_dir = if git_dir.is_absolute() { git_dir } else { repository_root.join(git_dir) };
    Some(git_dir.join("config"))
}

fn git_remote_repositories(config_path: &Path) -> Vec<String> {
    let Ok(config) = fs::read_to_string(config_path) else { return Vec::new(); };
    let mut in_remote = false;
    let mut remotes = Vec::new();
    for line in config.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_remote = line.starts_with("[remote ");
        } else if in_remote {
            if let Some((key, value)) = line.split_once('=') {
                if key.trim() == "url" {
                    if let Some(repository) = normalized_repository(value.trim().trim_matches('"')) {
                        remotes.push(repository);
                    }
                }
            }
        }
    }
    remotes
}

#[cfg(test)]
fn is_shared_library_document(runtime: Option<&Runtime>, uri: &str, workspace_root: Option<&Path>) -> bool {
    let roots = workspace_root.into_iter().map(Path::to_path_buf).collect::<Vec<_>>();
    is_shared_library_document_in_roots(runtime, uri, &roots)
}

fn is_shared_library_document_in_roots(runtime: Option<&Runtime>, uri: &str, workspace_roots: &[PathBuf]) -> bool {
    let Some(runtime) = runtime else { return false; };
    let Some(file_path) = file_uri_path(uri).and_then(|path| path.canonicalize().ok()) else { return false; };
    let belongs_to_workspace = workspace_roots.iter().any(|root| {
        root.canonicalize().is_ok_and(|root| file_path.starts_with(root))
    });
    if file_path.extension().and_then(|extension| extension.to_str()) != Some("groovy")
        || !belongs_to_workspace
    {
        return false;
    }

    for file in runtime.manifest()["sourceFiles"].as_array().into_iter().flatten() {
        let Some(source_id) = file["sourceId"].as_str() else { continue; };
        let Some(relative_path) = file["relativePath"].as_str() else { continue; };
        let Some(source) = runtime.sources().iter().find(|source| source["id"].as_str() == Some(source_id)) else { continue; };
        if source["kind"] != "shared-library" { continue; }
        let Some(repository) = source["url"].as_str().and_then(normalized_repository)
            .or_else(|| file["repository"].as_str().and_then(normalized_repository)) else { continue; };

        for repository_root in file_path.ancestors().skip(1) {
            let Some(config_path) = git_config_path(repository_root) else { continue; };
            if !git_remote_repositories(&config_path).iter().any(|remote| remote == &repository) { continue; }
            let Ok(local_relative) = file_path.strip_prefix(repository_root) else { continue; };
            let local_relative = local_relative.to_string_lossy().replace('\\', "/");
            if local_relative == relative_path { return true; }
        }
    }
    false
}


fn cursor_byte_offset(text: &str, line_number: usize, utf16_column: usize) -> Option<usize> {
    let line_start = text.split_inclusive('\n').take(line_number).map(str::len).sum::<usize>();
    let line = text.lines().nth(line_number)?;
    let mut byte_column = 0usize;
    let mut units = 0usize;
    for character in line.chars() {
        let width = character.len_utf16();
        if units + width > utf16_column { break; }
        units += width;
        byte_column += character.len_utf8();
    }
    if units != utf16_column { return None; }
    Some(line_start + byte_column)
}

fn call_context(text: &str, line: usize, character: usize) -> Option<(String, usize)> {
    #[derive(Clone, Copy)]
    struct Delimiter { kind: u8, offset: usize, commas: usize }
    let end = cursor_byte_offset(text, line, character)?;
    let bytes = &text.as_bytes()[..end];
    let mut stack: Vec<Delimiter> = Vec::new();
    let mut index = 0usize;
    while index < bytes.len() {
        match bytes[index] {
            b'/' if bytes.get(index + 1) == Some(&b'/') => {
                index += 2;
                while index < bytes.len() && bytes[index] != b'\n' { index += 1; }
            }
            b'/' if bytes.get(index + 1) == Some(&b'*') => {
                index += 2;
                while index + 1 < bytes.len() && !(bytes[index] == b'*' && bytes[index + 1] == b'/') { index += 1; }
                index = (index + 2).min(bytes.len());
            }
            b'$' if bytes.get(index + 1) == Some(&b'/') => index = skip_dollar_slashy_string(bytes, index),
            b'\'' | b'"' => index = skip_quoted_string(bytes, index),
            b'/' if slashy_string_can_start(bytes, index) => index = skip_slashy_string(bytes, index),
            b'(' | b'[' | b'{' => { stack.push(Delimiter { kind: bytes[index], offset: index, commas: 0 }); index += 1; }
            b')' | b']' | b'}' => {
                let expected = match bytes[index] { b')' => b'(', b']' => b'[', _ => b'{' };
                if stack.last().is_some_and(|delimiter| delimiter.kind == expected) { stack.pop(); }
                index += 1;
            }
            b',' => {
                if let Some(delimiter) = stack.last_mut().filter(|delimiter| delimiter.kind == b'(') { delimiter.commas += 1; }
                index += 1;
            }
            _ => index += 1,
        }
    }
    let call = stack.iter().rev().find(|delimiter| delimiter.kind == b'(')?;
    let mut name_end = call.offset;
    while name_end > 0 && bytes[name_end - 1].is_ascii_whitespace() { name_end -= 1; }
    let mut name_start = name_end;
    while name_start > 0 && (bytes[name_start - 1].is_ascii_alphanumeric() || matches!(bytes[name_start - 1], b'_' | b'$')) { name_start -= 1; }
    if name_start == name_end { return None; }
    let name = std::str::from_utf8(&bytes[name_start..name_end]).ok()?.to_owned();
    Some((name, call.commas))
}

#[cfg(test)]
fn groovy_signature_help(index: &WorkspaceIndex, text: &str, line: usize, character: usize) -> Value {
    groovy_signature_help_with_knowledge(index, text, line, character, true)
}

struct GroovyCallContext {
    name: String,
    callee_range: std::ops::Range<usize>,
    active_parameter: usize,
    named_parameter: Option<String>,
    in_closure: bool,
}

fn groovy_call_context(
    document: &GroovyDocument,
    text: &str,
    line: usize,
    character: usize,
) -> Option<GroovyCallContext> {
    let offset = position_to_byte(text, TextPosition { line: line as u32, character: character as u32 }, PositionEncoding::Utf16);
    let nodes = document.nodes();
    let field = |parent: &SyntaxNode, name: &str| parent.children.iter().copied().find(|child| {
        nodes.get(*child).is_some_and(|node| node.field_name.as_deref() == Some(name))
    });
    let mut best = None::<(usize, usize, usize, bool)>;
    for (id, call) in nodes.iter().enumerate() {
        let constructor = call.kind == "object_creation_expression";
        if !constructor && call.kind != "method_invocation" { continue; }
        let Some(callee) = field(call, if constructor { "type" } else { "function" }) else { continue; };
        let arguments = field(call, "arguments");
        let closure = field(call, "closure");
        let inside_arguments = arguments.is_some_and(|id| {
            let range = &nodes[id].range.bytes;
            range.start <= offset && offset <= range.end
        });
        let inside_closure = closure.is_some_and(|id| {
            let range = &nodes[id].range.bytes;
            range.start <= offset && offset <= range.end
        });
        if !inside_arguments && !inside_closure { continue; }
        let size = call.range.bytes.end.saturating_sub(call.range.bytes.start);
        if best.as_ref().is_none_or(|(best_size, ..)| size < *best_size) {
            best = Some((size, id, callee, inside_closure));
        }
    }
    let (_, call_id, callee_id, in_closure) = best?;
    let call = &nodes[call_id];
    let callee = &nodes[callee_id];
    let callee_text = text.get(callee.range.bytes.clone())?;
    let name = callee_text.rsplit(|ch: char| !(ch == '_' || ch == '$' || ch.is_alphanumeric()))
        .find(|part| !part.is_empty())?.to_owned();
    let mut active = 0usize;
    let mut named = None;
    if let Some(arguments_id) = field(call, "arguments") {
        let arguments = &nodes[arguments_id];
        active = arguments.children.iter()
            .filter(|child| nodes[**child].kind == "," && nodes[**child].range.bytes.start < offset)
            .count();
        named = arguments.children.iter().find_map(|child| {
            let argument = &nodes[*child];
            if argument.kind != "named_argument" || offset < argument.range.bytes.start || offset > argument.range.bytes.end {
                return None;
            }
            let key = field(argument, "key")?;
            text.get(nodes[key].range.bytes.clone()).map(str::to_owned)
        });
    }
    Some(GroovyCallContext {
        name,
        callee_range: callee.range.bytes.clone(),
        active_parameter: active,
        named_parameter: named,
        in_closure,
    })
}

fn groovy_signature_help_with_knowledge(
    index: &WorkspaceIndex,
    text: &str,
    line: usize,
    character: usize,
    include_knowledge_symbols: bool,
) -> Value {
    let Ok(document) = GroovyDocument::new(text, PositionEncoding::Utf16) else { return Value::Null; };
    let Some(context) = groovy_call_context(&document, text, line, character) else {
        return Value::Null;
    };
    let GroovyCallContext { name, callee_range, active_parameter, named_parameter, in_closure } = context;
    let Some(model) = semantic_model(index, "", text) else { return Value::Null; };
    let reference = model.references.iter()
        .filter(|reference| {
            reference.name == name
                && reference.external_resolution.is_some()
                && reference.range.bytes.start >= callee_range.start
                && reference.range.bytes.end <= callee_range.end
        })
        .min_by_key(|reference| reference.range.bytes.end - reference.range.bytes.start);
    let Some(reference) = reference else { return Value::Null; };
    let members = match reference.external_resolution.as_ref() {
        Some(groovy_analysis::MemberResolution::Resolved(members))
        | Some(groovy_analysis::MemberResolution::Ambiguous(members)) => members,
        _ => return Value::Null,
    };
    let (_, contexts, kinds) = completion_context(text, line, character);
    let mut members = members.iter().filter(|member| {
        let knowledge_member = index.knowledge_package()
            .is_some_and(|knowledge| knowledge.metadata_for_member(member).is_some());
        (!knowledge_member || include_knowledge_symbols)
            && index.knowledge_package().is_none_or(|knowledge| {
                !include_knowledge_symbols || knowledge.member_allowed_in_context(member, &contexts, &kinds)
            })
    }).collect::<Vec<_>>();
    members.sort_by_key(|member| {
        let required = member.parameters.iter().filter(|parameter| parameter.required && !parameter.varargs).count();
        let total = member.parameters.len();
        let accepts_count = active_parameter < total
            || member.parameters.last().is_some_and(|parameter| parameter.varargs)
            || active_parameter >= required;
        let named_matches = named_parameter.as_deref().is_none_or(|name| {
            member.parameters.iter().any(|parameter| parameter.name == name)
                || (member.parameters.len() == 1
                    && member.parameters[0].type_name.as_deref().is_some_and(|ty| ty.contains("Map")))
        });
        let closure_matches = !in_closure || member.parameters.last()
            .is_some_and(|parameter| parameter.type_name.as_deref().is_some_and(|ty| ty.contains("Closure")));
        (!accepts_count, !named_matches, !closure_matches, total.abs_diff(active_parameter + 1))
    });
    let signatures = members.iter().map(|member| {
        let label = member.signature.clone().unwrap_or_else(|| member.name.clone());
        let parameters = member.parameters.iter().map(|parameter| json!({
            "label": format!("{} {}", parameter.type_name.as_deref().unwrap_or("def"), parameter.name)
        })).collect::<Vec<_>>();
        let documentation = index.knowledge_package()
            .and_then(|knowledge| knowledge.metadata_for_member(member)
                .map(|symbol| knowledge_symbol_markdown(symbol, knowledge.profile(), knowledge.source_name_for_symbol(symbol["id"].as_str().unwrap_or_default()))))
            .unwrap_or_else(|| external_member_documentation(index, member));
        json!({"label":label,"parameters":parameters,"documentation":{
            "kind":"markdown","value":documentation
        }})
    }).collect::<Vec<_>>();
    if signatures.is_empty() { return Value::Null; }
    let active_signature = signatures.iter().position(|signature| {
        signature["parameters"].as_array().is_some_and(|parameters| parameters.len() > active_parameter)
    }).unwrap_or(0);
    let count = signatures[active_signature]["parameters"].as_array().map_or(0, Vec::len);
    let mut result = json!({"signatures":signatures,"activeSignature":active_signature});
    if count > 0 { result["activeParameter"] = json!(active_parameter.min(count - 1)); }
    result
}

fn signature_help(runtime: Option<&Runtime>, text: &str, line: usize, character: usize, shared_library_only: bool) -> Value {
    let (Some(runtime), Some((name, active_parameter))) = (runtime, call_context(text, line, character)) else { return Value::Null; };
    let source_kind = if shared_library_only { Some("shared-library".to_owned()) } else { None };
    let options = SearchOptions {
        query: name.clone(),
        limit: MAX_SEARCH_RESULTS,
        source_kind: source_kind.clone(),
        ..SearchOptions::default()
    };
    let mut symbols = runtime.search_with_options(&options).into_iter()
        .filter(|symbol| symbol["name"].as_str() == Some(name.as_str())
            && matches!(symbol["kind"].as_str(), Some("method" | "constructor"))
            && supported_symbol(symbol))
        .map(|symbol| (symbol, None::<String>))
        .collect::<Vec<_>>();

    let globals = runtime.search_with_options(&SearchOptions {
        query: name.clone(),
        kind: Some("global-variable".into()),
        source_kind: source_kind.clone(),
        limit: MAX_SEARCH_RESULTS,
        ..SearchOptions::default()
    });
    for global in globals.into_iter().filter(|symbol| {
        symbol["name"].as_str() == Some(name.as_str())
            && symbol["source"]["kind"] == "shared-library"
            && supported_symbol(symbol)
    }) {
        let source_id = global["sourceId"].as_str().map(str::to_owned);
        let methods = runtime.search_with_options(&SearchOptions {
            query: "call".into(),
            kind: Some("method".into()),
            source: source_id,
            owner: Some(name.clone()),
            source_kind: Some("shared-library".into()),
            limit: MAX_SEARCH_RESULTS,
            ..SearchOptions::default()
        });
        symbols.extend(methods.into_iter()
            .filter(|symbol| symbol["name"] == "call" && symbol["namespace"] == name)
            .map(|symbol| (symbol, Some(name.clone()))));
    }

    symbols.sort_by(|left, right| left.0["signature"].as_str().cmp(&right.0["signature"].as_str())
        .then_with(|| left.0["id"].as_str().cmp(&right.0["id"].as_str())));
    symbols.dedup_by(|left, right| left.0["id"] == right.0["id"]);
    if symbols.is_empty() { return Value::Null; }
    let signatures = symbols.iter().flat_map(|(symbol, alias)| {
        let detail = symbol["id"].as_str().and_then(|id| runtime.get(id).ok()).unwrap_or_else(|| symbol.clone());
        let name = alias.as_deref().unwrap_or_else(|| detail["name"].as_str().unwrap_or("unknown"));
        let source_kind = detail["source"]["kind"].as_str().unwrap_or_default();
        let parameters = detail["parameters"].as_array().into_iter().flatten().map(|parameter| {
            let name = parameter["name"].as_str().unwrap_or("parameter");
            let evidence = detail["fieldEvidence"]["parameters"].as_str().unwrap_or_default();
            let ty = parameter["type"].as_str().or_else(|| parameter["genericType"].as_str());
            let label = match ty {
                Some(ty) if evidence == "verified" || source_kind == "shared-library" => format!("{ty} {name}"),
                Some(ty) if evidence == "inferred" && detail["confidence"] == "inferred" => format!("{ty} {name}"),
                _ => name.to_owned(),
            };
            let mut info = json!({"label":label});
            let description = parameter["description"].as_str().map(str::to_owned);
            let evidence = detail["fieldEvidence"]["parameters"].as_str().unwrap_or_default();
            let documentation = if evidence == "inferred" && detail["confidence"] == "inferred" {
                Some(match description {
                    Some(description) => format!("{description}\nParameter type is inferred from catalog evidence."),
                    None => "Parameter type is inferred from catalog evidence.".to_owned(),
                })
            } else { description };
            if let Some(documentation) = documentation { info["documentation"] = json!(documentation); }
            info
        }).collect::<Vec<_>>();
        let label = if !parameters.is_empty() || alias.is_some() {
            format!("{name}({})", parameters.iter().map(|parameter| parameter["label"].as_str().unwrap_or("parameter")).collect::<Vec<_>>().join(", "))
        } else {
            detail["signature"].as_str().filter(|value| !value.is_empty())
                .map(str::to_owned).unwrap_or_else(|| format!("{name}(…)"))
        };
        let documentation = json!({"kind":"markdown","value":symbol_markdown(runtime, &detail)});
        let mut information = vec![json!({"label":label,"documentation":documentation,"parameters":parameters})];
        if let Some(overloads) = detail["overloads"].as_array() {
            for overload in overloads.iter().filter_map(Value::as_str).filter(|value| !value.is_empty()) {
                information.push(json!({"label":overload,"documentation":documentation}));
            }
        }
        information
    }).collect::<Vec<_>>();
    let active_signature = signatures.iter().position(|signature| {
        signature["parameters"].as_array().is_some_and(|parameters| parameters.len() > active_parameter)
    }).unwrap_or_else(|| signatures.iter().enumerate()
        .max_by_key(|(_, signature)| signature["parameters"].as_array().map_or(0, Vec::len))
        .map_or(0, |(index, _)| index));
    let parameter_count = signatures.get(active_signature)
        .and_then(|signature| signature["parameters"].as_array()).map_or(0, Vec::len);
    let mut result = json!({"signatures":signatures,"activeSignature":active_signature});
    if parameter_count > 0 { result["activeParameter"] = json!(active_parameter.min(parameter_count - 1)); }
    result
}

fn is_groovy_path(path: &Path) -> bool {
    let file_name = path.file_name().and_then(|name| name.to_str()).unwrap_or_default();
    matches!(path.extension().and_then(|extension| extension.to_str()), Some("groovy" | "jenkinsfile"))
        || file_name == "Jenkinsfile"
        || file_name.starts_with("Jenkinsfile.")
}

fn is_groovy_document_uri(uri: &str) -> bool {
    file_uri_path(uri).is_some_and(|path| is_groovy_path(&path))
}

fn lsp_range(range: &SyntaxRange) -> Value {
    json!({
        "start": {"line": range.start.line, "character": range.start.character},
        "end": {"line": range.end.line, "character": range.end.character}
    })
}

fn completion_item_kind(kind: SymbolKind) -> u8 {
    match kind {
        SymbolKind::Class | SymbolKind::Import => 7,
        SymbolKind::Method => 2,
        SymbolKind::Constructor => 4,
        SymbolKind::Field => 5,
        SymbolKind::Property => 10,
        SymbolKind::Parameter | SymbolKind::Local => 6,
        SymbolKind::Package => 9,
    }
}

fn document_symbol_kind(kind: SymbolKind) -> u8 {
    match kind {
        SymbolKind::Class => 5,
        SymbolKind::Import => 3,
        SymbolKind::Method => 6,
        SymbolKind::Constructor => 9,
        SymbolKind::Field => 8,
        SymbolKind::Property => 7,
        SymbolKind::Parameter | SymbolKind::Local => 13,
        SymbolKind::Package => 4,
    }
}

fn semantic_model(index: &WorkspaceIndex, _uri: &str, text: &str) -> Option<SemanticModel> {
    let document = GroovyDocument::new(text, PositionEncoding::Utf16).ok()?;
    Some(SemanticModel::analyze_with_provider(&document, index))
}

fn external_member_symbol(member: ExternalMember) -> Symbol {
    Symbol {
        id: 0,
        name: member.name,
        kind: member.kind,
        range: SyntaxRange {
            bytes: 0..0,
            start: TextPosition { line: 0, character: 0 },
            end: TextPosition { line: 0, character: 0 },
        },
        full_range: SyntaxRange {
            bytes: 0..0,
            start: TextPosition { line: 0, character: 0 },
            end: TextPosition { line: 0, character: 0 },
        },
        scope_id: 0,
        container: Some(member.declaring_type),
        qualified_name: None,
        type_name: member.type_name,
        signature: member.signature,
        parameters: member.parameters,
        visibility: member.visibility,
        is_static: member.is_static,
    }
}

#[cfg(test)]
fn groovy_completion(index: &WorkspaceIndex, uri: &str, text: &str, line: usize, character: usize) -> Value {
    groovy_completion_with_knowledge(index, uri, text, line, character, true)
}

fn completion_position(source: &str, offset: usize) -> TextPosition {
    let offset = offset.min(source.len());
    let prefix = &source[..offset];
    let line = prefix.bytes().filter(|byte| *byte == b'\n').count() as u32;
    let line_start = prefix.rfind('\n').map_or(0, |index| index + 1);
    TextPosition {
        line,
        character: prefix[line_start..].encode_utf16().count() as u32,
    }
}

fn leading_comment_block_end(text: &str, start: usize) -> usize {
    let start = start.min(text.len());
    let mut offset = start;
    let mut saw_comment = false;
    for line in text[offset..].split_inclusive('\n') {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            offset += line.len();
        } else if trimmed.starts_with("//")
            || trimmed.starts_with("/*")
            || trimmed.starts_with('*')
            || trimmed.starts_with("*/")
            || trimmed.starts_with("#!")
        {
            saw_comment = true;
            offset += line.len();
        } else {
            break;
        }
    }
    if saw_comment { offset } else { start }
}

fn groovy_import_edit(text: &str, model: &SemanticModel, symbol: &Symbol) -> Option<Value> {
    if symbol.kind != SymbolKind::Class {
        return None;
    }
    let qualified_name = symbol.qualified_name.as_deref()?;
    let package_name = qualified_name.rsplit_once('.')?.0;
    if matches!(package_name, "java.lang" | "java.util" | "java.io" | "java.net" | "groovy.lang" | "groovy.util")
        || model.package_name.as_deref() == Some(package_name)
        || model.imports.iter().any(|import| import.qualified_name == qualified_name)
    {
        return None;
    }
    let last_import = model.imports.iter().map(|import| import.range.bytes.end).max();
    let package_end = text.split_inclusive('\n').scan(0usize, |offset, line| {
        *offset += line.len();
        Some((*offset, line))
    }).find_map(|(offset, line)| line.trim_start().starts_with("package ").then_some(offset));
    let insertion = if let Some(import_end) = last_import {
        text.get(import_end..).and_then(|tail| tail.find('\n').map(|index| import_end + index + 1))
            .unwrap_or(text.len())
    } else {
        leading_comment_block_end(text, package_end.unwrap_or(0))
    };
    let position = completion_position(text, insertion);
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let prefix = if insertion == text.len() && !text.is_empty() && !text.ends_with('\n') {
        newline
    } else {
        ""
    };
    Some(json!({
        "range": {
            "start": {"line": position.line, "character": position.character},
            "end": {"line": position.line, "character": position.character}
        },
        "newText": format!("{prefix}import {qualified_name}{newline}")
    }))
}

fn import_completion_prefix(text: &str, line: usize, character: usize) -> Option<String> {
    let current = text.lines().nth(line)?;
    let byte_column = current.char_indices()
        .scan(0usize, |units, (index, ch)| {
            let current_units = *units;
            *units += ch.len_utf16();
            Some((index, ch, current_units))
        })
        .take_while(|(_, ch, units)| *units + ch.len_utf16() <= character)
        .map(|(index, ch, _)| index + ch.len_utf8())
        .last().unwrap_or(0);
    let before = current.get(..byte_column)?.trim_start();
    before.strip_prefix("import ").filter(|prefix| !prefix.starts_with("static "))
        .map(str::to_owned)
}

fn external_type_symbol(ty: &groovy_analysis::ExternalType) -> Symbol {
    Symbol {
        id: 0,
        name: ty.qualified_name.rsplit('.').next().unwrap_or(&ty.qualified_name).to_owned(),
        kind: SymbolKind::Class,
        type_name: Some(ty.qualified_name.clone()),
        signature: None,
        qualified_name: Some(ty.qualified_name.clone()),
        range: SyntaxRange {
            bytes: 0..0,
            start: TextPosition { line: 0, character: 0 },
            end: TextPosition { line: 0, character: 0 },
        },
        full_range: SyntaxRange {
            bytes: 0..0,
            start: TextPosition { line: 0, character: 0 },
            end: TextPosition { line: 0, character: 0 },
        },
        scope_id: 0,
        container: None,
        parameters: Vec::new(),
        visibility: groovy_analysis::MemberVisibility::Public,
        is_static: false,
    }
}

fn groovy_import_completions(
    index: &WorkspaceIndex,
    prefix: &str,
) -> Value {
    let mut items = Vec::new();
    let mut seen = HashSet::new();
    for indexed in index.all_classes() {
        let Some(qualified_name) = indexed.symbol.qualified_name.as_deref() else { continue; };
        if !qualified_name.starts_with(prefix) || !seen.insert(qualified_name.to_owned()) {
            continue;
        }
        items.push(json!({
            "label": qualified_name,
            "kind": 7,
            "detail": "Workspace class",
            "insertText": qualified_name,
            "filterText": qualified_name,
            "sortText": format!("0-{qualified_name}")
        }));
    }
    for ty in index.java_classpath().types() {
        if !ty.qualified_name.starts_with(prefix) || !seen.insert(ty.qualified_name.clone()) {
            continue;
        }
        items.push(json!({
            "label": ty.qualified_name,
            "kind": 7,
            "detail": "Java classpath",
            "insertText": ty.qualified_name,
            "filterText": ty.qualified_name,
            "sortText": format!("1-{}", ty.qualified_name)
        }));
    }
    items.sort_by(|left, right| left["sortText"].as_str().cmp(&right["sortText"].as_str()));
    items.truncate(200);
    json!({"isIncomplete": false, "items": items})
}

fn groovy_keyword_completions(
    document: &GroovyDocument,
    text: &str,
    line: usize,
    character: usize,
    prefix: &str,
) -> Vec<Value> {
    if prefix.is_empty() {
        return Vec::new();
    }
    let offset = position_to_byte(
        text,
        TextPosition { line: line as u32, character: character as u32 },
        PositionEncoding::Utf16,
    );
    let before = text.get(..offset).unwrap_or_default().trim_end();
    let before_prefix = before.strip_suffix(prefix).unwrap_or(before).trim_end();
    if before_prefix.ends_with('.') || before_prefix.ends_with("?.") || before_prefix.ends_with("*.") {
        return Vec::new();
    }
    if document.nodes().iter().any(|node| {
        (node.kind == "comment" || node.kind.contains("string"))
            && node.range.bytes.start <= offset
            && offset <= node.range.bytes.end
    }) {
        return Vec::new();
    }
    const KEYWORDS: &[&str] = &[
        "abstract", "as", "assert", "boolean", "break", "byte", "case", "catch", "char",
        "class", "continue", "def", "default", "do", "double", "else", "enum", "extends",
        "false", "final", "finally", "float", "for", "if", "implements", "import", "in",
        "instanceof", "int", "interface", "long", "native", "new", "null", "package",
        "private", "protected", "public", "return", "short", "static", "strictfp",
        "super", "switch", "synchronized", "this", "throw", "throws", "trait", "transient",
        "true", "try", "void", "volatile", "while",
    ];
    KEYWORDS.iter().filter(|keyword| keyword.starts_with(prefix)).map(|keyword| {
        json!({
            "label": keyword,
            "kind": 14,
            "detail": "Groovy keyword",
            "insertText": keyword,
            "filterText": keyword,
            "sortText": format!("1-keyword-{keyword}")
        })
    }).collect()
}

fn groovy_completion_with_knowledge(
    index: &WorkspaceIndex,
    uri: &str,
    text: &str,
    line: usize,
    character: usize,
    include_knowledge_symbols: bool,
) -> Value {
    let Some(model) = semantic_model(index, uri, text) else {
        return json!({"isIncomplete": false, "items": []});
    };
    let Ok(document) = GroovyDocument::new(text, PositionEncoding::Utf16) else {
        return json!({"isIncomplete": false, "items": []});
    };
    let byte_offset = position_to_byte(
        text,
        TextPosition { line: line as u32, character: character as u32 },
        PositionEncoding::Utf16,
    );
    if let Some(import_prefix) = import_completion_prefix(text, line, character) {
        return groovy_import_completions(index, &import_prefix);
    }
    let prefix = prefix_at(text, line, character);
    let mut entries = model.visible_symbols_at(byte_offset).into_iter()
        .map(|symbol| (uri.to_owned(), symbol.clone()))
        .collect::<Vec<_>>();
    for indexed in index.all_classes() {
        if indexed.uri != uri {
            entries.push((indexed.uri, indexed.symbol));
        }
    }
    let external_members = index.external_members_at(text, byte_offset);
    for member in external_members {
        let source = if index.find_qualified_class(&member.declaring_type).is_empty() {
            format!("java-classpath:{}", member.declaring_type)
        } else {
            format!("workspace-member:{}", member.declaring_type)
        };
        entries.push((source, external_member_symbol(member)));
    }

    if !text
        .get(..byte_offset)
        .unwrap_or_default()
        .trim_end()
        .ends_with('.')
    {
        if let Some(context) = model.closure_context_at(byte_offset) {
            let receiver_for = |kind: ClosureReceiverKind| match kind {
                ClosureReceiverKind::Owner => &context.owner,
                ClosureReceiverKind::Delegate => &context.delegate,
                ClosureReceiverKind::ThisObject => &context.this_object,
            };
            let mut candidate_names = HashSet::new();
            for receiver_kind in context.resolution_order() {
                if let Some(receiver_type) = receiver_for(*receiver_kind)
                    .type_name
                    .as_deref()
                {
                    candidate_names.extend(
                        members_of_type(index, receiver_type, Some(false))
                            .into_iter()
                            .map(|member| member.name),
                    );
                }
            }
            for name in candidate_names {
                if !prefix.is_empty() && !name.starts_with(&prefix) {
                    continue;
                }
                let resolution =
                    resolve_closure_member(index, context, &name, Some(false));
                let members = match resolution {
                    ClosureMemberResolution::Resolved(members)
                    | ClosureMemberResolution::Ambiguous(members) => members,
                    ClosureMemberResolution::Unknown => continue,
                };
                for resolved in members {
                    let mut symbol = external_member_symbol(resolved.member);
                    symbol.signature = Some(format!(
                        "{} · via {:?}",
                        symbol.signature.as_deref().unwrap_or(&symbol.name),
                        resolved.receiver
                    ));
                    entries.push((
                        format!("closure:{:?}:{}", resolved.receiver, symbol.container.as_deref().unwrap_or_default()),
                        symbol,
                    ));
                }
            }
        }
    }
    for ty in index.java_classpath().types() {
        let symbol = external_type_symbol(ty);
        if !prefix.is_empty() && symbol.name.starts_with(&prefix) {
            entries.push((format!("java-classpath-type:{}", ty.qualified_name), symbol));
        }
    }
    if include_knowledge_symbols {
        if let Some(knowledge) = index.knowledge_package() {
            let (_, contexts, kinds) = completion_context(text, line, character);
            for member in knowledge.unqualified_members_for_context(&contexts, &kinds) {
                if prefix.is_empty() || member.name.starts_with(&prefix) {
                    entries.push(("knowledge-package".into(), external_member_symbol(member)));
                }
            }
        }
    }

    let mut seen = HashSet::new();
    entries.retain(|(_, symbol)| {
        let qualified_class = (symbol.kind == SymbolKind::Class)
            .then(|| symbol.qualified_name.clone()).flatten();
        (prefix.is_empty() || symbol.name.starts_with(&prefix))
            && seen.insert((symbol.name.clone(), symbol.kind, symbol.signature.clone(), qualified_class))
    });
    let priority = |source: &str| {
        if source == uri { 0u8 }
        else if source == "knowledge-package" { 1 }
        else if source.starts_with("java-classpath") { 3 }
        else { 2 }
    };
    entries.sort_by(|left, right| priority(&left.0).cmp(&priority(&right.0))
        .then_with(|| left.1.name.cmp(&right.1.name))
        .then_with(|| left.1.kind.as_str().cmp(right.1.kind.as_str()))
        .then_with(|| left.1.signature.cmp(&right.1.signature)));

    let mut items = entries.into_iter().map(|(symbol_uri, symbol)| {
        let detail = symbol.signature.clone()
            .or_else(|| symbol.type_name.as_ref().map(|type_name| format!("{type_name} · {}", symbol.kind.as_str())))
            .unwrap_or_else(|| symbol.kind.as_str().to_owned());
        let documentation = format!(
            "**Groovy {}**\n\n{}{}",
            symbol.kind.as_str(),
            symbol.signature.as_deref().unwrap_or(&symbol.name),
            symbol.type_name.as_ref().map(|type_name| format!("\n\nType: `{type_name}`")).unwrap_or_default()
        );
        let rank = priority(&symbol_uri);
        let mut item = json!({
            "label": symbol.name,
            "kind": completion_item_kind(symbol.kind),
            "detail": detail,
            "documentation": {"kind":"markdown", "value":documentation},
            "insertText": symbol.name,
            "filterText": symbol.name,
            "sortText": format!("{rank}-{}-{}", symbol.kind.as_str(), symbol.name),
            "data": {"uri":symbol_uri, "start":symbol.range.bytes.start}
        });
        if symbol.kind == SymbolKind::Class && symbol_uri != uri {
            if let Some(edit) = groovy_import_edit(text, &model, &symbol) {
                item["additionalTextEdits"] = json!([edit]);
            }
        }
        item
    }).collect::<Vec<_>>();
    items.extend(groovy_keyword_completions(
        &document, text, line, character, &prefix,
    ));
    items.sort_by(|left, right| left["sortText"].as_str().cmp(&right["sortText"].as_str())
        .then_with(|| left["label"].as_str().cmp(&right["label"].as_str())));
    items.truncate(200);

    json!({"isIncomplete": false, "items": items})
}

fn merge_completion(base: Value, extra: Value) -> Value {
    let mut result = base;
    let mut items = result["items"].as_array().cloned().unwrap_or_default();
    for item in &mut items {
        let sort_text = item["sortText"].as_str().unwrap_or_default();
        item["sortText"] = json!(format!("1-{sort_text}"));
    }
    let mut seen = items.iter().filter_map(|item| {
        Some((item["label"].as_str()?.to_owned(), item["detail"].as_str().unwrap_or_default().to_owned()))
    }).collect::<HashSet<_>>();
    for item in extra["items"].as_array().into_iter().flatten() {
        let Some(label) = item["label"].as_str() else { continue; };
        let key = (label.to_owned(), item["detail"].as_str().unwrap_or_default().to_owned());
        if seen.insert(key) {
            items.push(item.clone());
        }
    }
    items.sort_by(|left, right| left["sortText"].as_str().cmp(&right["sortText"].as_str())
        .then_with(|| left["label"].as_str().cmp(&right["label"].as_str())));
    items.truncate(200);
    result["items"] = json!(items);
    result["isIncomplete"] = json!(
        result["isIncomplete"].as_bool().unwrap_or(false)
            || extra["isIncomplete"].as_bool().unwrap_or(false)
    );
    result
}

fn indexed_external_member_for_reference(
    index: &WorkspaceIndex,
    reference: &groovy_analysis::Reference,
) -> Option<(String, Symbol)> {
    let member = match reference.external_resolution.as_ref()? {
        groovy_analysis::MemberResolution::Resolved(members) if members.len() == 1 => {
            members.first()?
        }
        groovy_analysis::MemberResolution::Resolved(_)
        | groovy_analysis::MemberResolution::Ambiguous(_)
        | groovy_analysis::MemberResolution::Unknown => return None,
    };
    let classes = index.find_qualified_class(&member.declaring_type);
    if classes.len() != 1 {
        return None;
    }
    let class = classes.into_iter().next()?;
    let model = index.model(&class.uri)?;
    let symbol = model
        .symbols
        .iter()
        .find(|symbol| {
            symbol.container.as_deref() == Some(member.declaring_type.as_str())
                && symbol.name == member.name
                && symbol.kind == member.kind
                && symbol.signature == member.signature
        })?
        .clone();
    Some((class.uri, symbol))
}

fn indexed_symbol_for_reference(
    index: &WorkspaceIndex,
    uri: &str,
    model: &SemanticModel,
    reference: &groovy_analysis::Reference,
) -> Option<(String, Symbol)> {
    if let Some(location) = indexed_external_member_for_reference(index, reference) {
        return Some(location);
    }

    if let Some(symbol_id) = reference.resolved_symbol {
        let symbol = model.symbol(symbol_id)?.clone();
        if symbol.kind == SymbolKind::Import {
            if let Some(qualified_name) = symbol.type_name.as_deref() {
                let classes = index.find_qualified_class(qualified_name);
                if classes.len() == 1 {
                    let class = classes.into_iter().next().unwrap();
                    return Some((class.uri, class.symbol));
                }
            }
        }
        return Some((uri.to_owned(), symbol));
    }

    if reference.kind == groovy_analysis::ReferenceKind::Type {
        if let Some(import) = model.imports.iter().find(|import| import.name == reference.name) {
            let classes = index.find_qualified_class(&import.qualified_name);
            if classes.len() == 1 {
                let class = classes.into_iter().next().unwrap();
                return Some((class.uri, class.symbol));
            }
            return None;
        }
        if let Some(package) = &model.package_name {
            let qualified_name = format!("{package}.{}", reference.name);
            let classes = index.find_qualified_class(&qualified_name);
            if classes.len() == 1 {
                let class = classes.into_iter().next().unwrap();
                return Some((class.uri, class.symbol));
            }
            return None;
        }
        let classes = index.find_classes(&reference.name);
        if classes.len() == 1 {
            let class = classes.into_iter().next().unwrap();
            return Some((class.uri, class.symbol));
        }
    }
    None
}

fn knowledge_symbol_markdown(symbol: &Value, profile: &str, source_name: Option<&str>) -> String {
    let kind = symbol["kind"].as_str().unwrap_or("catalog symbol");
    let name = symbol["name"].as_str().unwrap_or("unknown");
    let signature = symbol["signature"].as_str().unwrap_or(name);
    let mut markdown = format!("**Jenkins Knowledge {kind}**\n\n`{signature}`\n\nProfile: `{profile}`");
    if let Some(source_name) = source_name {
        markdown.push_str(&format!("\\n\\n**Source:** {source_name}"));
    }
    if let Some(description) = symbol["description"].as_str().filter(|value| !value.is_empty()) {
        markdown.push_str(&format!("\n\n{description}"));
    }
    if let Some(confidence) = symbol["confidence"].as_str() {
        markdown.push_str(&format!("\n\n**Confidence:** {confidence}"));
    }
    if let Some(status) = symbol["availability"]["status"].as_str() {
        markdown.push_str(&format!("\n\n**Availability:** {status}"));
        if let Some(plugins) = symbol["availability"]["pluginSourceIds"].as_array() {
            let names = plugins.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ");
            if !names.is_empty() { markdown.push_str(&format!(" (plugins: {names})")); }
        }
    }
    if let Some(contexts) = symbol["contexts"].as_array() {
        let values = contexts.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ");
        if !values.is_empty() { markdown.push_str(&format!("\n\n**Contexts:** {values}")); }
    }
    if let Some(constraints) = symbol["executionConstraints"].as_object() {
        let mut values = Vec::new();
        for key in ["cps", "sandbox"] {
            if let Some(value) = constraints.get(key).and_then(Value::as_str) {
                values.push(format!("{key}: {value}"));
            }
        }
        if !values.is_empty() { markdown.push_str(&format!("\n\n**Execution constraints:** {}", values.join(", "))); }
    }
    if let Some(provenance) = symbol["provenance"].as_array() {
        let values = provenance.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ");
        if !values.is_empty() { markdown.push_str(&format!("\n\n**Provenance:** {values}")); }
    }
    if let Some(evidence) = symbol["evidence"].as_array() {
        let values = evidence.iter().map(|item| {
            format!("{} ({})", item["kind"].as_str().unwrap_or("evidence"), item["confidence"].as_str().unwrap_or("unknown"))
        }).collect::<Vec<_>>().join(", ");
        if !values.is_empty() { markdown.push_str(&format!("\n\n**Evidence:** {values}")); }
    }
    markdown
}

#[cfg(test)]
fn groovy_hover(index: &WorkspaceIndex, uri: &str, text: &str, line: usize, character: usize) -> Value {
    groovy_hover_with_knowledge(index, uri, text, line, character, true)
}

fn groovy_hover_with_knowledge(
    index: &WorkspaceIndex,
    uri: &str,
    text: &str,
    line: usize,
    character: usize,
    include_knowledge_symbols: bool,
) -> Value {
    let Some(model) = semantic_model(index, uri, text) else { return Value::Null; };
    let byte_offset = position_to_byte(
        text,
        TextPosition { line: line as u32, character: character as u32 },
        PositionEncoding::Utf16,
    );
    if let Some(symbol) = model.declaration_at(byte_offset) {
        return symbol_hover(symbol);
    }
    let Some(reference) = model.reference_at(byte_offset) else { return Value::Null; };
    if include_knowledge_symbols && reference.kind == groovy_analysis::ReferenceKind::Type {
        if let Some(knowledge) = index.knowledge_package() {
            if let Some(symbol) = knowledge.metadata_for_type(&reference.name) {
                return json!({"contents":{"kind":"markdown","value":knowledge_symbol_markdown(symbol, knowledge.profile(), knowledge.source_name_for_symbol(symbol["id"].as_str().unwrap_or_default()))}});
            }
        }
    }
    if let Some(
        groovy_analysis::MemberResolution::Resolved(members)
        | groovy_analysis::MemberResolution::Ambiguous(members),
    ) = &reference.external_resolution {
        if include_knowledge_symbols {
            if let (Some(member), Some(knowledge)) = (members.first(), index.knowledge_package()) {
                let (_, contexts, kinds) = completion_context(text, line, character);
                if knowledge.member_allowed_in_context(member, &contexts, &kinds) {
                    if let Some(symbol) = knowledge.metadata_for_member(member) {
                        return json!({"contents":{"kind":"markdown","value":knowledge_symbol_markdown(symbol, knowledge.profile(), knowledge.source_name_for_symbol(symbol["id"].as_str().unwrap_or_default()))}});
                    }
                }
            }
        }
        if let Some(member) = members.first().filter(|member| is_gdk_extension_member(member)) {
            let signatures = members.iter().map(|member| {
                member.signature.as_deref().unwrap_or(&member.name)
            }).collect::<Vec<_>>().join("\n\n");
            return json!({"contents":{"kind":"markdown","value":format!(
                "**Groovy GDK extension method**\n\nHelper class: {}\n\n{}\n\nResolved from the receiver-first Groovy extension metadata.",
                member.declaring_type, signatures
            )}});
        }
        if let Some(member) = members.first() {
            if workspace_symbol_for_member(index, member).is_some() {
                let signature = member.signature.as_deref().unwrap_or(&member.name);
                let heading = if member.kind.is_callable() {
                    "Groovy method"
                } else {
                    "Groovy property"
                };
                return json!({"contents":{"kind":"markdown","value":format!(
                    "**{}**\n\nDeclared in: `{}`\n\n`{}`",
                    heading, member.declaring_type, signature
                )}});
            }
        }
        if !members.is_empty()
            && index.java_classpath().types().any(|ty| ty.qualified_name == members[0].declaring_type)
        {
            let signatures = members.iter().map(|member| {
                member.signature.as_deref().unwrap_or(&member.name)
            }).collect::<Vec<_>>().join("\n\n");
            return json!({"contents":{"kind":"markdown","value":format!(
                "**Java classpath member**\n\nDeclared in: {}\n\n{}",
                members[0].declaring_type, signatures
            )}});
        }
    }
    if let Some((_, symbol)) = indexed_symbol_for_reference(index, uri, &model, reference) {
        return symbol_hover(&symbol);
    }
    if reference.candidates.len() > 1 {
        let candidates = reference.candidates.iter()
            .filter_map(|id| model.symbol(*id))
            .filter_map(|symbol| symbol.signature.as_deref())
            .collect::<Vec<_>>()
            .join("\n\n");
        return json!({"contents":{"kind":"markdown","value":format!(
            "**Ambiguous Groovy call** {}\n\nMultiple overloads match the available static information:\n\n{}\n\nDynamic dispatch is not inferred.",
            reference.name, candidates
        )}});
    }
    Value::Null
}

fn symbol_hover(symbol: &Symbol) -> Value {
    let signature = symbol.signature.as_deref().unwrap_or(&symbol.name);
    let mut markdown = format!("**Groovy {}**\n\n```groovy\n{}\n```", symbol.kind.as_str(), signature);
    if let Some(type_name) = &symbol.type_name {
        markdown.push_str(&format!("\n\nType: `{type_name}`"));
    }
    if let Some(container) = &symbol.container {
        markdown.push_str(&format!("\n\nDeclared in: `{container}`"));
    }
    json!({"contents":{"kind":"markdown","value":markdown}})
}

#[derive(Clone)]
struct GroovySymbolTarget {
    uri: String,
    symbol: Symbol,
    selection_range: SyntaxRange,
    import_alias: bool,
}

fn is_alias_import(binding: &groovy_analysis::ImportBinding) -> bool {
    binding.name != binding.qualified_name.rsplit('.').next().unwrap_or_default()
}

fn import_binding_for_symbol<'a>(
    model: &'a SemanticModel,
    symbol: &Symbol,
) -> Option<&'a groovy_analysis::ImportBinding> {
    model.imports.iter().find(|binding| {
        binding.range.bytes.start == symbol.range.bytes.start
            && binding.range.bytes.end == symbol.range.bytes.end
    })
}

fn alias_import_symbol_for_reference<'a>(
    model: &'a SemanticModel,
    reference: &groovy_analysis::Reference,
) -> Option<&'a Symbol> {
    if let Some(symbol_id) = reference.resolved_symbol {
        let symbol = model.symbol(symbol_id)?;
        return (symbol.kind == SymbolKind::Import
            && import_binding_for_symbol(model, symbol).is_some_and(is_alias_import))
        .then_some(symbol);
    }
    let binding = model.imports.iter().find(|binding| {
        binding.name == reference.name && is_alias_import(binding)
    })?;
    model.symbols.iter().find(|symbol| {
        symbol.kind == SymbolKind::Import
            && symbol.range.bytes.start == binding.range.bytes.start
            && symbol.range.bytes.end == binding.range.bytes.end
    })
}

fn class_target_for_import(
    index: &WorkspaceIndex,
    binding: &groovy_analysis::ImportBinding,
    selection_range: &SyntaxRange,
) -> Option<GroovySymbolTarget> {
    let classes = index.find_qualified_class(&binding.qualified_name);
    if classes.len() != 1 {
        return None;
    }
    let class = classes.into_iter().next()?;
    Some(GroovySymbolTarget {
        uri: class.uri,
        symbol: class.symbol,
        selection_range: selection_range.clone(),
        import_alias: false,
    })
}

fn groovy_symbol_target_at(
    index: &WorkspaceIndex,
    uri: &str,
    text: &str,
    line: usize,
    character: usize,
) -> Option<GroovySymbolTarget> {
    let model = semantic_model(index, uri, text)?;
    let byte_offset = position_to_byte(
        text,
        TextPosition { line: line as u32, character: character as u32 },
        PositionEncoding::Utf16,
    );

    for binding in &model.imports {
        if binding.target_range.bytes.start <= byte_offset
            && byte_offset < binding.target_range.bytes.end
        {
            return class_target_for_import(index, binding, &binding.target_range);
        }
        if binding.range.bytes.start <= byte_offset && byte_offset < binding.range.bytes.end {
            if is_alias_import(binding) {
                let symbol = model.symbols.iter().find(|symbol| {
                    symbol.kind == SymbolKind::Import
                        && symbol.range.bytes.start == binding.range.bytes.start
                        && symbol.range.bytes.end == binding.range.bytes.end
                })?.clone();
                return Some(GroovySymbolTarget {
                    uri: uri.to_owned(),
                    selection_range: symbol.range.clone(),
                    symbol,
                    import_alias: true,
                });
            }
            return class_target_for_import(index, binding, &binding.range);
        }
    }

    if let Some(symbol) = model.declaration_at(byte_offset) {
        if symbol.kind == SymbolKind::Import {
            if let Some(binding) = import_binding_for_symbol(&model, symbol) {
                if is_alias_import(binding) {
                    return Some(GroovySymbolTarget {
                        uri: uri.to_owned(),
                        symbol: symbol.clone(),
                        selection_range: symbol.range.clone(),
                        import_alias: true,
                    });
                }
                return class_target_for_import(index, binding, &symbol.range);
            }
        }
        return Some(GroovySymbolTarget {
            uri: uri.to_owned(),
            symbol: symbol.clone(),
            selection_range: symbol.range.clone(),
            import_alias: false,
        });
    }

    let reference = model.reference_at(byte_offset)?;
    if let Some(symbol) = alias_import_symbol_for_reference(&model, reference) {
        return Some(GroovySymbolTarget {
            uri: uri.to_owned(),
            symbol: symbol.clone(),
            selection_range: reference.range.clone(),
            import_alias: true,
        });
    }
    let (target_uri, symbol) = indexed_symbol_for_reference(index, uri, &model, reference)?;
    Some(GroovySymbolTarget {
        uri: target_uri,
        symbol,
        selection_range: reference.range.clone(),
        import_alias: false,
    })
}

fn push_reference_location(
    locations: &mut Vec<Value>,
    seen: &mut HashSet<(String, u32, u32, u32, u32)>,
    uri: &str,
    range: &SyntaxRange,
) {
    let key = (
        uri.to_owned(),
        range.start.line,
        range.start.character,
        range.end.line,
        range.end.character,
    );
    if seen.insert(key) {
        locations.push(json!({"uri":uri,"range":lsp_range(range)}));
    }
}

fn is_gdk_extension_member(member: &ExternalMember) -> bool {
    member.declaring_type.starts_with("org.codehaus.groovy.runtime.")
}

fn property_name_for_accessor(name: &str) -> Option<String> {
    let suffix = name
        .strip_prefix("get")
        .or_else(|| name.strip_prefix("is"))
        .or_else(|| name.strip_prefix("set"))?;
    let mut characters = suffix.chars();
    let first = characters.next()?;
    if !first.is_uppercase() {
        return None;
    }
    Some(first.to_lowercase().collect::<String>() + characters.as_str())
}

fn workspace_symbol_for_member(
    index: &WorkspaceIndex,
    member: &ExternalMember,
) -> Option<(String, Symbol)> {
    let property_name = property_name_for_accessor(&member.name);
    for (uri, model) in index.documents() {
        if let Some(symbol) = model.symbols.iter().find(|symbol| {
            symbol.container.as_deref() == Some(member.declaring_type.as_str())
                && symbol.name == member.name
                && symbol.signature == member.signature
        }) {
            return Some((uri.to_owned(), symbol.clone()));
        }
        if let Some(property_name) = property_name.as_deref() {
            if let Some(symbol) = model.symbols.iter().find(|symbol| {
                symbol.container.as_deref() == Some(member.declaring_type.as_str())
                    && symbol.kind == SymbolKind::Property
                    && symbol.name == property_name
            }) {
                return Some((uri.to_owned(), symbol.clone()));
            }
        }
    }
    None
}

fn same_workspace_member(
    index: &WorkspaceIndex,
    left: &ExternalMember,
    right: &ExternalMember,
) -> bool {
    match (
        workspace_symbol_for_member(index, left),
        workspace_symbol_for_member(index, right),
    ) {
        (Some((left_uri, left_symbol)), Some((right_uri, right_symbol))) => {
            left_uri == right_uri && left_symbol.id == right_symbol.id
        }
        _ => same_external_member(left, right),
    }
}

fn workspace_members_for_declaration_at(
    index: &WorkspaceIndex,
    uri: &str,
    text: &str,
    line: usize,
    character: usize,
) -> Option<Vec<ExternalMember>> {
    let model = semantic_model(index, uri, text)?;
    let byte_offset = position_to_byte(
        text,
        TextPosition { line: line as u32, character: character as u32 },
        PositionEncoding::Utf16,
    );
    let symbol = model.declaration_at(byte_offset)?;
    let owner = symbol.container.as_deref()?;
    let target = ExternalMember {
        name: symbol.name.clone(),
        kind: symbol.kind,
        declaring_type: owner.to_owned(),
        type_name: symbol.type_name.clone(),
        signature: symbol.signature.clone(),
        parameters: symbol.parameters.clone(),
        visibility: symbol.visibility,
        is_static: symbol.is_static,
    };
    let members = index.find_type(owner).into_iter()
        .flat_map(|ty| ty.members)
        .filter(|member| same_workspace_member(index, member, &target))
        .collect::<Vec<_>>();
    (!members.is_empty()).then_some(members)
}

fn workspace_members_at(
    index: &WorkspaceIndex,
    uri: &str,
    text: &str,
    line: usize,
    character: usize,
) -> Option<Vec<ExternalMember>> {
    let model = semantic_model(index, uri, text)?;
    let byte_offset = position_to_byte(
        text,
        TextPosition { line: line as u32, character: character as u32 },
        PositionEncoding::Utf16,
    );
    let reference = model.reference_at(byte_offset)?;
    let members = resolved_members(reference.external_resolution.as_ref()?)?;
    let members = members.iter()
        .filter(|member| workspace_symbol_for_member(index, member).is_some())
        .cloned()
        .collect::<Vec<_>>();
    (!members.is_empty()).then_some(members)
}

fn external_member_documentation(index: &WorkspaceIndex, member: &ExternalMember) -> String {
    if is_gdk_extension_member(member) {
        format!(
            "**Groovy GDK extension method**\n\nHelper class: `{}`\n\nThis declaration is exposed as an instance method for compatible receiver types.",
            member.declaring_type
        )
    } else if workspace_symbol_for_member(index, member).is_some() {
        format!("Groovy member declared in `{}`", member.declaring_type)
    } else {
        format!("Java classpath member declared in `{}`", member.declaring_type)
    }
}

fn resolved_members(resolution: &groovy_analysis::MemberResolution) -> Option<&[ExternalMember]> {
    match resolution {
        groovy_analysis::MemberResolution::Resolved(members)
        | groovy_analysis::MemberResolution::Ambiguous(members) => Some(members),
        groovy_analysis::MemberResolution::Unknown => None,
    }
}

fn same_external_member(left: &ExternalMember, right: &ExternalMember) -> bool {
    left.declaring_type == right.declaring_type
        && left.name == right.name
        && left.signature == right.signature
}

fn gdk_members_at(
    index: &WorkspaceIndex,
    uri: &str,
    text: &str,
    line: usize,
    character: usize,
) -> Option<Vec<ExternalMember>> {
    let model = semantic_model(index, uri, text)?;
    let byte_offset = position_to_byte(
        text,
        TextPosition { line: line as u32, character: character as u32 },
        PositionEncoding::Utf16,
    );
    let reference = model.reference_at(byte_offset)?;
    let members = resolved_members(reference.external_resolution.as_ref()?)?;
    let members = members.iter()
        .filter(|member| is_gdk_extension_member(member))
        .cloned()
        .collect::<Vec<_>>();
    (!members.is_empty()).then_some(members)
}

fn groovy_references(
    index: &WorkspaceIndex,
    uri: &str,
    text: &str,
    line: usize,
    character: usize,
    include_declaration: bool,
) -> Value {
    if let Some(target_members) = workspace_members_at(index, uri, text, line, character)
        .or_else(|| workspace_members_for_declaration_at(index, uri, text, line, character))
    {
        let mut locations = Vec::new();
        let mut seen = HashSet::new();
        let mut declarations = Vec::new();
        let mut declaration_ids = HashSet::new();
        for member in &target_members {
            if let Some((declaration_uri, symbol)) = workspace_symbol_for_member(index, member) {
                if declaration_ids.insert((declaration_uri.clone(), symbol.id)) {
                    if include_declaration {
                        push_reference_location(
                            &mut locations,
                            &mut seen,
                            &declaration_uri,
                            &symbol.range,
                        );
                    }
                    declarations.push((declaration_uri, symbol.id));
                }
            }
        }
        for (document_uri, model) in index.documents() {
            for reference in &model.references {
                let local_match = declarations.iter().any(|(declaration_uri, symbol_id)| {
                    declaration_uri == document_uri && reference.resolved_symbol == Some(*symbol_id)
                });
                let external_match = reference
                    .external_resolution
                    .as_ref()
                    .and_then(resolved_members)
                    .is_some_and(|members| {
                        members.iter().any(|candidate| {
                            target_members.iter().any(|target| {
                                same_workspace_member(index, candidate, target)
                            })
                        })
                    });
                if local_match || external_match {
                    push_reference_location(&mut locations, &mut seen, document_uri, &reference.range);
                }
            }
        }
        return json!(locations);
    }
    if let Some(target_members) = gdk_members_at(index, uri, text, line, character) {
        let mut locations = Vec::new();
        let mut seen = HashSet::new();
        if include_declaration {
            for member in &target_members {
                if let Ok(Some((path, line))) = index.materialize_gdk_definition_stub(&java_stub_root(), member) {
                    if let Ok(uri) = url::Url::from_file_path(path) {
                        let key = (uri.to_string(), line, 0, line, 0);
                        if seen.insert(key) {
                            locations.push(json!({"uri":uri.to_string(),"range":{
                                "start":{"line":line,"character":0},
                                "end":{"line":line,"character":0}
                            }}));
                        }
                    }
                }
            }
        }
        for (document_uri, model) in index.documents() {
            for reference in &model.references {
                let Some(members) = reference.external_resolution.as_ref().and_then(resolved_members) else {
                    continue;
                };
                if members.iter().any(|candidate| target_members.iter().any(|target| same_external_member(candidate, target))) {
                    push_reference_location(&mut locations, &mut seen, document_uri, &reference.range);
                }
            }
        }
        return json!(locations);
    }
    let Some(target) = groovy_symbol_target_at(index, uri, text, line, character) else {
        return json!([]);
    };
    let mut locations = Vec::new();
    let mut seen = HashSet::new();

    if target.import_alias {
        if include_declaration {
            push_reference_location(
                &mut locations,
                &mut seen,
                &target.uri,
                &target.symbol.range,
            );
        }
        if let Some(model) = index.model(&target.uri) {
            for reference in &model.references {
                if alias_import_symbol_for_reference(model, reference)
                    .is_some_and(|symbol| symbol.range.bytes.start == target.symbol.range.bytes.start)
                {
                    push_reference_location(
                        &mut locations,
                        &mut seen,
                        &target.uri,
                        &reference.range,
                    );
                }
            }
        }
        return json!(locations);
    }

    if include_declaration {
        push_reference_location(
            &mut locations,
            &mut seen,
            &target.uri,
            &target.symbol.range,
        );
    }

    for (document_uri, document_model) in index.documents() {
        for reference in &document_model.references {
            if alias_import_symbol_for_reference(document_model, reference).is_some() {
                continue;
            }
            let Some((reference_uri, symbol)) =
                indexed_symbol_for_reference(index, document_uri, document_model, reference)
            else {
                continue;
            };
            if reference_uri == target.uri
                && symbol.range.bytes.start == target.symbol.range.bytes.start
            {
                push_reference_location(
                    &mut locations,
                    &mut seen,
                    document_uri,
                    &reference.range,
                );
            }
        }
        if target.symbol.kind == SymbolKind::Class {
            for binding in &document_model.imports {
                let classes = index.find_qualified_class(&binding.qualified_name);
                if classes.len() != 1 {
                    continue;
                }
                let class = &classes[0];
                if class.uri == target.uri
                    && class.symbol.range.bytes.start == target.symbol.range.bytes.start
                {
                    push_reference_location(
                        &mut locations,
                        &mut seen,
                        document_uri,
                        &binding.target_range,
                    );
                }
            }
        }
    }
    json!(locations)
}

fn groovy_document_highlights(
    index: &WorkspaceIndex,
    uri: &str,
    text: &str,
    line: usize,
    character: usize,
) -> Value {
    let Some(model) = semantic_model(index, uri, text) else {
        return json!([]);
    };
    let byte_offset = position_to_byte(
        text,
        TextPosition {
            line: line as u32,
            character: character as u32,
        },
        PositionEncoding::Utf16,
    );
    let target_id = model
        .declaration_at(byte_offset)
        .map(|symbol| symbol.id)
        .or_else(|| model.reference_at(byte_offset).and_then(|reference| reference.resolved_symbol));
    let Some(target_id) = target_id else {
        return json!([]);
    };
    let Some(target) = model.symbol(target_id) else {
        return json!([]);
    };

    let mut highlights = vec![json!({
        "range": lsp_range(&target.range),
        "kind": 3
    })];
    for reference in &model.references {
        if reference.resolved_symbol != Some(target_id) {
            continue;
        }
        highlights.push(json!({
            "range": lsp_range(&reference.range),
            "kind": match reference.access {
                groovy_analysis::ReferenceAccess::Read => 2,
                groovy_analysis::ReferenceAccess::Write => 3,
            }
        }));
    }
    highlights.sort_by_key(|highlight| {
        (
            highlight["range"]["start"]["line"].as_u64().unwrap_or(0),
            highlight["range"]["start"]["character"].as_u64().unwrap_or(0),
        )
    });
    Value::Array(highlights)
}

fn groovy_organize_imports_edit(text: &str, model: &SemanticModel) -> Option<Value> {
    if model.imports.len() < 2 {
        return None;
    }
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut imports = model.imports.iter().collect::<Vec<_>>();
    imports.sort_by_key(|import| import.range.bytes.start);

    let mut lines = Vec::with_capacity(imports.len());
    let mut block_start = None;
    let mut block_end = None;
    for import in imports {
        let start = import.range.bytes.start;
        let line_start = text.get(..start)?.rfind('\n').map_or(0, |offset| offset + 1);
        let newline_at = text.get(start..)?.find('\n').map(|offset| start + offset);
        let line_end = newline_at.map_or(text.len(), |offset| offset + 1);
        let line = text.get(line_start..newline_at.unwrap_or(text.len()))?;
        let line = line.strip_suffix('\r').unwrap_or(line);
        if !line.trim_start().starts_with("import ")
            || line.contains("//")
            || line.contains("/*")
            || line.contains("*/")
        {
            return None;
        }
        if block_end.is_some_and(|previous_end| previous_end != line_start) {
            return None;
        }
        block_start.get_or_insert(line_start);
        block_end = Some(line_end);
        lines.push(line.to_owned());
    }
    let mut sorted = lines.clone();
    sorted.sort();
    if sorted == lines {
        return None;
    }
    let block_start = block_start?;
    let block_end = block_end?;
    let has_trailing_newline = text.get(..block_end)?.ends_with('\n');
    let mut new_text = sorted.join(newline);
    if has_trailing_newline {
        new_text.push_str(newline);
    }
    let start = completion_position(text, block_start);
    let end = completion_position(text, block_end);
    Some(json!({
        "range": {
            "start": {"line": start.line, "character": start.character},
            "end": {"line": end.line, "character": end.character}
        },
        "newText": new_text
    }))
}

fn groovy_code_actions(
    index: &WorkspaceIndex,
    uri: &str,
    text: &str,
    version: Option<i64>,
    params: &Value,
) -> Value {
    let Some(version) = version else {
        return json!([]);
    };
    let Some(model) = semantic_model(index, uri, text) else {
        return json!([]);
    };
    let diagnostics = params
        .pointer("/context/diagnostics")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut actions = Vec::new();
    let mut imported = HashSet::new();
    for diagnostic in diagnostics {
        if diagnostic.get("code").and_then(Value::as_str) != Some("groovy.missing-import") {
            continue;
        }
        let Some(reference) = model.references.iter().find(|reference| {
            reference.kind == groovy_analysis::ReferenceKind::Type
                && lsp_range(&reference.range) == diagnostic["range"]
        }) else {
            continue;
        };
        let classes = index.find_classes(&reference.name);
        if classes.len() != 1 {
            continue;
        }
        let class = &classes[0];
        let Some(qualified_name) = class.symbol.qualified_name.as_deref() else {
            continue;
        };
        if !imported.insert(qualified_name.to_owned()) {
            continue;
        }
        let Some(edit) = groovy_import_edit(text, &model, &class.symbol) else {
            continue;
        };
        actions.push(json!({
            "title": format!("Add import {qualified_name}"),
            "kind": "quickfix",
            "diagnostics": [diagnostic],
            "isPreferred": true,
            "edit": {
                "documentChanges": [{
                    "textDocument": {"uri": uri, "version": version},
                    "edits": [edit]
                }]
            }
        }));
    }

    let only = params
        .pointer("/context/only")
        .and_then(Value::as_array);
    let allow_organize = only.is_none_or(|kinds| {
        kinds.is_empty()
            || kinds.iter().any(|kind| kind.as_str() == Some("source.organizeImports"))
    });
    if allow_organize {
        if let Some(edit) = groovy_organize_imports_edit(text, &model) {
            actions.push(json!({
                "title": "Sort imports",
                "kind": "source.organizeImports",
                "edit": {
                    "documentChanges": [{
                        "textDocument": {"uri": uri, "version": version},
                        "edits": [edit]
                    }]
                }
            }));
        }
    }
    Value::Array(actions)
}

fn groovy_prepare_rename(
    index: &WorkspaceIndex,
    uri: &str,
    text: &str,
    line: usize,
    character: usize,
) -> Value {
    let Some(target) = groovy_symbol_target_at(index, uri, text, line, character) else {
        let Some(members) = workspace_members_at(index, uri, text, line, character) else {
            return Value::Null;
        };
        if members.len() != 1 {
            return Value::Null;
        }
        let Some(model) = semantic_model(index, uri, text) else {
            return Value::Null;
        };
        let byte_offset = position_to_byte(
            text,
            TextPosition { line: line as u32, character: character as u32 },
            PositionEncoding::Utf16,
        );
        let Some(reference) = model.reference_at(byte_offset) else {
            return Value::Null;
        };
        return json!({
            "range": lsp_range(&reference.range),
            "placeholder": members[0].name
        });
    };
    json!({
        "range": lsp_range(&target.selection_range),
        "placeholder": target.symbol.name
    })
}

fn is_valid_groovy_identifier(name: &str) -> bool {
    const KEYWORDS: &[&str] = &[
        "as", "assert", "break", "case", "catch", "class", "const", "continue", "def",
        "default", "do", "else", "enum", "extends", "false", "finally", "for", "goto",
        "if", "implements", "import", "in", "instanceof", "interface", "new", "null",
        "package", "return", "super", "switch", "this", "throw", "throws", "trait",
        "true", "try", "while", "abstract", "boolean", "byte", "char", "double", "final",
        "float", "int", "long", "native", "private", "protected", "public", "short",
        "static", "strictfp", "synchronized", "transient", "void", "volatile",
    ];
    let mut chars = name.chars();
    let Some(first) = chars.next() else { return false; };
    if KEYWORDS.contains(&name) {
        return false;
    }
    (first == '_' || first == '$' || first.is_alphabetic())
        && chars.all(|character| {
            character == '_' || character == '$' || character.is_alphanumeric()
        })
}

fn groovy_rename(
    index: &WorkspaceIndex,
    uri: &str,
    text: &str,
    line: usize,
    character: usize,
    new_name: &str,
) -> Value {
    if !is_valid_groovy_identifier(new_name) {
        return Value::Null;
    }
    let locations = groovy_references(index, uri, text, line, character, true);
    let mut changes = serde_json::Map::new();
    for location in locations.as_array().into_iter().flatten() {
        let Some(target_uri) = location.get("uri").and_then(Value::as_str) else {
            continue;
        };
        let edit = json!({
            "range": location["range"],
            "newText": new_name
        });
        changes.entry(target_uri.to_owned())
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .unwrap()
            .push(edit);
    }
    json!({"changes":changes})
}

#[cfg(test)]
fn groovy_definition(index: &WorkspaceIndex, uri: &str, text: &str, line: usize, character: usize) -> Value {
    groovy_definition_with_knowledge(index, uri, text, line, character, true)
}

fn groovy_definition_with_knowledge(
    index: &WorkspaceIndex,
    uri: &str,
    text: &str,
    line: usize,
    character: usize,
    include_knowledge_symbols: bool,
) -> Value {
    let Some(model) = semantic_model(index, uri, text) else { return Value::Null; };
    let byte_offset = position_to_byte(
        text,
        TextPosition { line: line as u32, character: character as u32 },
        PositionEncoding::Utf16,
    );
    let location = if let Some(symbol) = model.declaration_at(byte_offset) {
        Some((uri.to_owned(), symbol.clone()))
    } else if let Some(reference) = model.reference_at(byte_offset) {
        if include_knowledge_symbols && reference.kind == groovy_analysis::ReferenceKind::Type {
            if let Some(knowledge) = index.knowledge_package() {
                if let Some((path, _, line)) = knowledge.source_for_type(&reference.name) {
                    if let Ok(uri) = url::Url::from_file_path(PathBuf::from(path)) {
                        let line = line.unwrap_or(1).saturating_sub(1) as u32;
                        return json!([{"uri":uri.to_string(),"range":{
                            "start":{"line":line,"character":0},
                            "end":{"line":line,"character":0}
                        }}]);
                    }
                }
            }
        }
        if let Some(
            groovy_analysis::MemberResolution::Resolved(members)
            | groovy_analysis::MemberResolution::Ambiguous(members),
        ) = &reference.external_resolution {
            if include_knowledge_symbols {
                if let (Some(member), Some(knowledge)) = (members.first(), index.knowledge_package()) {
                    let (_, contexts, kinds) = completion_context(text, line, character);
                    if knowledge.member_allowed_in_context(member, &contexts, &kinds) {
                        if let Some((path, _, line)) = knowledge.source_for_member(member) {
                            if let Ok(uri) = url::Url::from_file_path(PathBuf::from(path)) {
                                let line = line.unwrap_or(1).saturating_sub(1) as u32;
                                return json!([{"uri":uri.to_string(),"range":{
                                    "start":{"line":line,"character":0},
                                    "end":{"line":line,"character":0}
                                }}]);
                            }
                        }
                    }
                }
            }
            let mut workspace_locations = members.iter().filter_map(|member| {
                let (symbol_uri, symbol) = workspace_symbol_for_member(index, member)?;
                Some(json!({
                    "uri": symbol_uri,
                    "range": lsp_range(&symbol.range)
                }))
            }).collect::<Vec<_>>();
            workspace_locations.dedup();
            if !workspace_locations.is_empty() {
                return json!(workspace_locations);
            }
            let mut locations = members.iter().filter_map(|member| {
                let root = java_stub_root();
                let stub = index.java_classpath().materialize_definition_stub(
                    &root,
                    &member.declaring_type,
                    &member.name,
                ).ok().flatten().or_else(|| {
                    index.materialize_gdk_definition_stub(&root, member).ok().flatten()
                })?;
                let (path, line) = stub;
                let uri = url::Url::from_file_path(&path).ok()?.to_string();
                Some(json!({
                    "uri": uri,
                    "range": {
                        "start": {"line": line, "character": 0},
                        "end": {"line": line, "character": 0}
                    }
                }))
            }).collect::<Vec<_>>();
            locations.dedup();
            if !locations.is_empty() {
                return json!(locations);
            }
        }
        if let Some(context) = model.closure_context_at(byte_offset) {
            let closure_members =
                resolve_closure_member(index, context, &reference.name, Some(false));
            let members = match closure_members {
                ClosureMemberResolution::Resolved(members)
                | ClosureMemberResolution::Ambiguous(members) => members,
                ClosureMemberResolution::Unknown => Vec::new(),
            };
            let mut locations = members
                .iter()
                .filter_map(|resolved| {
                    let (symbol_uri, symbol) =
                        workspace_symbol_for_member(index, &resolved.member)?;
                    Some(json!({
                        "uri": symbol_uri,
                        "range": lsp_range(&symbol.range)
                    }))
                })
                .collect::<Vec<_>>();
            locations.dedup();
            if !locations.is_empty() {
                return json!(locations);
            }
            let mut stubs = members
                .iter()
                .filter_map(|resolved| {
                    let member = &resolved.member;
                    let root = java_stub_root();
                    let stub = index.java_classpath()
                        .materialize_definition_stub(&root, &member.declaring_type, &member.name)
                        .ok().flatten()
                        .or_else(|| index.materialize_gdk_definition_stub(&root, member).ok().flatten())?;
                    let (path, line) = stub;
                    let uri = url::Url::from_file_path(&path).ok()?.to_string();
                    Some(json!({
                        "uri": uri,
                        "range": {
                            "start": {"line": line, "character": 0},
                            "end": {"line": line, "character": 0}
                        }
                    }))
                })
                .collect::<Vec<_>>();
            stubs.dedup();
            if !stubs.is_empty() {
                return json!(stubs);
            }
        }
        if reference.candidates.len() > 1 {
            return json!([]);
        }
        indexed_symbol_for_reference(index, uri, &model, reference)
    } else {
        None
    };
    let Some((symbol_uri, symbol)) = location else { return Value::Null; };
    json!([{"uri":symbol_uri, "range":lsp_range(&symbol.range)}])
}

fn groovy_type_definition(
    index: &WorkspaceIndex,
    uri: &str,
    text: &str,
    line: usize,
    character: usize,
) -> Value {
    let Some(model) = semantic_model(index, uri, text) else { return json!([]); };
    let byte_offset = position_to_byte(
        text,
        TextPosition { line: line as u32, character: character as u32 },
        PositionEncoding::Utf16,
    );

    let type_name = if let Some(symbol) = model.declaration_at(byte_offset) {
        if symbol.kind == SymbolKind::Class {
            symbol.qualified_name.clone().or_else(|| Some(symbol.name.clone()))
        } else {
            symbol.type_name.clone()
        }
    } else if let Some(reference) = model.reference_at(byte_offset) {
        if reference.kind == groovy_analysis::ReferenceKind::Type {
            Some(reference.name.clone())
        } else if let Some(symbol_id) = reference.resolved_symbol {
            model.symbol(symbol_id).and_then(|symbol| symbol.type_name.clone())
        } else if let Some(
            groovy_analysis::MemberResolution::Resolved(members)
        ) = &reference.external_resolution {
            if members.len() == 1 { members[0].type_name.clone() } else { None }
        } else {
            reference.receiver_type.clone()
        }
    } else {
        None
    };
    let Some(type_name) = type_name else { return json!([]); };
    let normalized = type_name.trim()
        .trim_end_matches("[]")
        .split('<').next().unwrap_or_default()
        .trim()
        .trim_start_matches('?')
        .trim();
    if normalized.is_empty() || matches!(normalized, "def" | "var" | "Object" | "java.lang.Object" | "void" | "null") {
        return json!([]);
    }

    let mut candidates = if normalized.contains('.') {
        index.find_qualified_class(normalized)
    } else if let Some(import) = model.imports.iter().find(|import| import.name == normalized) {
        index.find_qualified_class(&import.qualified_name)
    } else {
        let same_package = model.package_name.as_deref()
            .map(|package| format!("{package}.{normalized}"));
        let mut found = same_package.as_deref()
            .map(|name| index.find_qualified_class(name))
            .unwrap_or_default();
        if found.is_empty() {
            found = index.find_classes(normalized);
        }
        found
    };
    if candidates.len() != 1 { return json!([]); }
    let candidate = candidates.pop().unwrap();
    json!([{
        "uri": candidate.uri,
        "range": lsp_range(&candidate.symbol.range)
    }])
}

fn groovy_workspace_symbols<'a>(
    indexes: impl IntoIterator<Item = &'a WorkspaceIndex>,
    query: &str,
    limit: usize,
) -> Value {
    let query = query.trim().to_lowercase();
    let mut symbols = Vec::new();
    for index in indexes {
        for (uri, model) in index.documents() {
            for symbol in model.document_symbols() {
                let qualified_name = symbol.qualified_name.as_deref().unwrap_or(&symbol.name);
                let searchable = format!(
                    "{} {} {}",
                    symbol.name,
                    qualified_name,
                    symbol.container.as_deref().unwrap_or_default()
                ).to_lowercase();
                if !query.is_empty() && !searchable.contains(&query) { continue; }
                let mut item = json!({
                    "name": symbol.name,
                    "kind": document_symbol_kind(symbol.kind),
                    "location": {"uri": uri, "range": lsp_range(&symbol.range)}
                });
                if let Some(container) = symbol.container.as_deref() {
                    item["containerName"] = json!(container);
                }
                if let Some(qualified_name) = symbol.qualified_name.as_deref() {
                    item["detail"] = json!(qualified_name);
                }
                symbols.push((qualified_name.to_lowercase(), uri.to_owned(), symbol.range.bytes.start, item));
            }
        }
    }
    symbols.sort_by(|left, right| left.0.cmp(&right.0)
        .then_with(|| left.1.cmp(&right.1))
        .then_with(|| left.2.cmp(&right.2)));
    json!(symbols.into_iter().take(limit).map(|(_, _, _, item)| item).collect::<Vec<_>>())
}

fn groovy_document_symbols(index: &WorkspaceIndex, uri: &str, text: &str) -> Value {
    let Some(model) = semantic_model(index, uri, text) else { return json!([]); };
    let symbols = model.document_symbols().into_iter().map(|symbol| {
        let mut item = json!({
            "name":symbol.name,
            "kind":document_symbol_kind(symbol.kind),
            "range":lsp_range(&symbol.full_range),
            "selectionRange":lsp_range(&symbol.range)
        });
        if let Some(detail) = symbol.signature.as_ref().or(symbol.type_name.as_ref()) {
            item["detail"] = json!(detail);
        }
        if let Some(container) = &symbol.container {
            item["containerName"] = json!(container);
        }
        item
    }).collect::<Vec<_>>();
    json!(symbols)
}

#[cfg(test)]
fn completion_for_document(
    runtime: Option<&Runtime>,
    uri: &str,
    text: &str,
    line: usize,
    character: usize,
    workspace_root: Option<&Path>,
) -> Value {
    let roots = workspace_root.into_iter().map(Path::to_path_buf).collect::<Vec<_>>();
    completion_for_document_with_index(
        runtime, uri, text, line, character, &roots, &WorkspaceIndex::default(),
    )
}

fn completion_for_document_with_index(
    runtime: Option<&Runtime>,
    uri: &str,
    text: &str,
    line: usize,
    character: usize,
    workspace_roots: &[PathBuf],
    workspace_index: &WorkspaceIndex,
) -> Value {
    let base = if is_jenkinsfile_uri(uri) {
        completion(runtime, text, line, character)
    } else if is_shared_library_document_in_roots(runtime, uri, workspace_roots) {
        shared_library_completion(runtime, text, line, character)
    } else {
        json!({"isIncomplete": false, "items": []})
    };
    if is_groovy_document_uri(uri) {
        let include_knowledge_symbols =
            is_jenkinsfile_uri(uri) || is_shared_library_document_in_roots(runtime, uri, workspace_roots);
        merge_completion(
            base,
            groovy_completion_with_knowledge(
                workspace_index,
                uri,
                text,
                line,
                character,
                include_knowledge_symbols,
            ),
        )
    } else {
        base
    }
}

fn shared_library_completion(runtime: Option<&Runtime>, text: &str, line: usize, character: usize) -> Value {
    let Some(runtime) = runtime else { return json!({"isIncomplete": false, "items": []}); };
    let prefix = prefix_at(text, line, character);
    let options = SearchOptions {
        prefix: Some(prefix),
        kinds: Some(vec!["global-variable".into(), "method".into(), "class".into(), "property".into(), "constructor".into()]),
        source_kind: Some("shared-library".into()),
        limit: MAX_SEARCH_RESULTS,
        ..SearchOptions::default()
    };
    let page = runtime.search_page(&options, 0).expect("zero offset is valid");
    let mut symbols = page.results;
    symbols.sort_by(|left, right| left["name"].as_str().cmp(&right["name"].as_str())
        .then_with(|| left["id"].as_str().cmp(&right["id"].as_str())));
    symbols.dedup_by(|left, right| left["id"] == right["id"]);
    let items = symbols.iter().map(|symbol| {
        let name = symbol["name"].as_str().unwrap_or_default();
        let kind = symbol["kind"].as_str().unwrap_or_default();
        let lsp_kind = match kind { "class" => 7, "property" => 10, "global-variable" => 6, _ => 2 };
        let signature = symbol["signature"].as_str().unwrap_or_default();
        json!({
            "label": name,
            "kind": lsp_kind,
            "detail": if signature.is_empty() { format!("{kind} · Shared Library") } else { format!("{signature} · Shared Library") },
            "documentation": {"kind":"markdown", "value":symbol_markdown(runtime, symbol)},
            "insertText": name,
            "filterText": name,
            "sortText": format!("{kind}-{name}"),
            "data": {"id":symbol["id"], "profile":runtime.profile()}
        })
    }).collect::<Vec<_>>();
    json!({"isIncomplete": page.has_more, "items": items})
}

fn completion(runtime: Option<&Runtime>, text: &str, line: usize, character: usize) -> Value {
    let Some(runtime) = runtime else { return json!({"isIncomplete": false, "items": []}); };
    let (prefix, contexts, kinds) = completion_context(text, line, character);
    let common = SearchOptions {
        prefix: Some(prefix),
        contexts: Some(contexts),
        limit: MAX_SEARCH_RESULTS,
        ..SearchOptions::default()
    };
    let primary = SearchOptions { kinds: Some(kinds.clone()), ..common.clone() };
    let mut library_kinds = vec!["global-variable".into()];
    let api_kinds = vec!["class".into(), "method".into(), "property".into(), "constructor".into()];
    let include_api_types = kinds.iter().any(|kind| kind == "class");
    if include_api_types { library_kinds.extend(api_kinds.clone()); }
    let library = SearchOptions {
        kinds: Some(library_kinds),
        source_kind: Some("shared-library".into()),
        ..common.clone()
    };
    let mut queries = vec![primary, library];
    if kinds.iter().any(|kind| kind == "step") {
        // Controller GDSL declarations are inherently Pipeline steps, but older
        // Jenkins GDSL responses do not carry explicit context metadata.
        queries.push(SearchOptions {
            kinds: Some(vec!["step".into()]),
            contexts: None,
            source_kind: Some("jenkins-controller".into()),
            ..common.clone()
        });
    }
    if include_api_types {
        queries.push(SearchOptions { kinds: Some(api_kinds.clone()), source_kind: Some("plugin".into()), ..common.clone() });
        queries.push(SearchOptions { kinds: Some(api_kinds.clone()), source_kind: Some("jenkins-core".into()), ..common.clone() });
        queries.push(SearchOptions { kinds: Some(api_kinds), source_kind: Some("jenkins-controller".into()), ..common });
    }
    let pages = queries.into_iter()
        .map(|options| runtime.search_page(&options, 0).expect("zero offset is valid"))
        .collect::<Vec<_>>();
    let mut is_incomplete = pages.iter().any(|page| page.has_more);
    let mut symbols = pages.into_iter().flat_map(|page| page.results).collect::<Vec<_>>();
    symbols.sort_by(|left, right| left["name"].as_str().cmp(&right["name"].as_str())
        .then_with(|| left["id"].as_str().cmp(&right["id"].as_str())));
    symbols.dedup_by(|left, right| left["id"] == right["id"]);
    symbols.retain(supported_symbol);
    is_incomplete |= symbols.len() > MAX_SEARCH_RESULTS;
    symbols.truncate(MAX_SEARCH_RESULTS);

    let items: Vec<Value> = symbols.iter().map(|symbol| {
        let name = symbol["name"].as_str().unwrap_or_default();
        let kind = symbol["kind"].as_str().unwrap_or_default();
        let lsp_kind = match kind {
            "step" => 3,
            "declarative-directive" => 14,
            "global-variable" => 6,
            "class" => 7,
            "property" => 10,
            _ => 2,
        };
        let signature = symbol["signature"].as_str().unwrap_or_default();
        let source = symbol["source"]["name"].as_str()
            .or_else(|| symbol["sourceId"].as_str()).unwrap_or("unknown source");
        json!({
            "label": name,
            "kind": lsp_kind,
            "detail": if signature.is_empty() { format!("{kind} · {source}") } else { format!("{signature} · {source}") },
            "documentation": {"kind": "markdown", "value": symbol_markdown(runtime, symbol)},
            "insertText": name,
            "filterText": name,
            "sortText": format!("{kind}-{name}"),
            "data": {"id": symbol["id"], "profile": runtime.profile()}
        })
    }).collect();
    json!({"isIncomplete": is_incomplete, "items": items})
}

fn collection_outcome(runtime: Option<&Runtime>) -> Value {
    runtime.and_then(Runtime::collection).cloned().unwrap_or_else(|| json!({
        "status": "unknown",
        "sources": [],
        "details": "This package predates explicit collection outcome metadata or no package is loaded"
    }))
}

fn hover(runtime: Option<&Runtime>, word: Option<String>) -> Value {
    let (Some(runtime), Some(word)) = (runtime, word) else { return Value::Null; };
    let options = SearchOptions { query: word.clone(), limit: MAX_SEARCH_RESULTS, ..SearchOptions::default() };
    let mut symbols: Vec<_> = runtime.search_with_options(&options).into_iter()
        .filter(|symbol| supported_symbol(symbol) && symbol["name"].as_str() == Some(word.as_str())).collect();
    symbols.sort_by(|left, right| left["signature"].as_str().cmp(&right["signature"].as_str())
        .then_with(|| left["id"].as_str().cmp(&right["id"].as_str())));
    if symbols.is_empty() { return Value::Null; }
    let sections = symbols.iter().map(|symbol| symbol_markdown(runtime, symbol)).collect::<Vec<_>>().join("\n\n---\n\n");
    json!({"contents": {"kind": "markdown", "value": sections}})
}

fn parse_source_location(value: &str) -> Option<(String, Option<usize>)> {
    let (path, line) = match value.rsplit_once(':') {
        Some((path, suffix)) => match suffix
            .split_whitespace()
            .next()
            .and_then(|line| line.parse::<usize>().ok())
        {
            Some(line) => (path, Some(line)),
            None => (value, None),
        },
        None => (value, None),
    };
    let path = path.trim_start_matches("./");
    let allowed_extension = [".groovy", ".java", ".kt", ".scala"].iter().any(|extension| path.ends_with(extension));
    if !allowed_extension || path.is_empty() || path.starts_with('/') || path.contains('\\')
        || path.split('/').any(|part| part.is_empty() || part == "." || part == "..")
        || !path.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'.' | b'_' | b'-'))
    {
        return None;
    }
    Some((path.to_owned(), line.filter(|line| *line > 0)))
}

fn source_location(symbol: &Value) -> Option<Value> {
    let source = &symbol["source"];
    if !matches!(source["kind"].as_str(), Some("shared-library" | "plugin" | "jenkins-core")) {
        return None;
    }
    let repository = source["url"].as_str()?.trim_end_matches('/').trim_end_matches(".git");
    let repository_path = repository.strip_prefix("https://github.com/")?;
    if repository.contains(['?', '#', '@'])
        || repository_path.split('/').count() != 2
        || repository_path.split('/').any(|part| part.is_empty() || part == "." || part == "..")
    {
        return None;
    }
    let revision = source["revision"].as_str()?;
    if revision.is_empty() || revision.contains(['/', '?', '#', '@']) || revision == "." || revision == ".." {
        return None;
    }
    let location = symbol["evidence"].as_array().into_iter().flatten()
        .filter_map(|item| item["location"].as_str())
        .chain(symbol["provenance"].as_array().into_iter().flatten().filter_map(Value::as_str))
        .find_map(parse_source_location)?;
    let (path, line) = location;
    let mut uri = format!("{repository}/blob/{revision}/{path}");
    if let Some(line) = line { uri.push_str(&format!("#L{line}")); }
    let line = line.unwrap_or(1).saturating_sub(1);
    Some(json!({
        "uri":uri,
        "range":{
            "start":{"line":line,"character":0},
            "end":{"line":line,"character":0}
        }
    }))
}

fn definition(runtime: Option<&Runtime>, word: Option<String>) -> Value {
    let (Some(runtime), Some(word)) = (runtime, word) else { return Value::Null; };
    let options = SearchOptions { query: word.clone(), limit: MAX_SEARCH_RESULTS, ..SearchOptions::default() };
    let locations = runtime.search_with_options(&options).into_iter()
        .filter(|symbol| supported_symbol(symbol) && symbol["name"].as_str() == Some(word.as_str()))
        .filter_map(|symbol| symbol["id"].as_str().and_then(|id| runtime.get(id).ok()))
        .filter_map(|detail| source_location(&detail))
        .collect::<Vec<_>>();
    if locations.is_empty() { Value::Null } else { json!(locations) }
}

fn is_jenkinsfile_uri(uri: &str) -> bool {
    let path = uri.split(['?', '#']).next().unwrap_or(uri);
    let name = path.rsplit('/').next().unwrap_or(path);
    name == "Jenkinsfile" || name.starts_with("Jenkinsfile.") || name.ends_with(".jenkinsfile")
}

fn has_verified_symbol_evidence(symbol: &Value) -> bool {
    symbol["evidence"].as_array().is_some_and(|items| {
        items.iter().any(|item| item["confidence"].as_str() == Some("verified"))
    })
}

fn field_is_verified(symbol: &Value, field: &str) -> bool {
    symbol["fieldEvidence"][field].as_str() == Some("verified")
}

fn verified_declared_contexts(symbol: &Value) -> Vec<String> {
    let mut contexts = Vec::new();
    let candidates = [
        (field_is_verified(symbol, "contexts"), symbol["contexts"].as_array()),
        (field_is_verified(symbol, "executionConstraints"), symbol["executionConstraints"]["contexts"].as_array()),
    ];
    for (verified, values) in candidates {
        if !verified { continue; }
        for value in values.into_iter().flatten().filter_map(Value::as_str) {
            if !contexts.iter().any(|context| context == value) { contexts.push(value.to_owned()); }
        }
    }
    contexts
}

fn diagnostic_for(
    detail: &Value,
    token: &IdentifierOccurrence,
    code: &str,
    severity: u8,
    message: String,
    profile: &str,
) -> Value {
    let source = &detail["source"];
    json!({
        "range":{
            "start":{"line":token.line,"character":token.character},
            "end":{"line":token.line,"character":token.end_character}
        },
        "severity":severity,
        "code":code,
        "source":"Jenkins Knowledge",
        "message":message,
        "data":{
            "symbolId":detail["id"],
            "sourceId":detail["sourceId"],
            "sourceName":source["name"],
            "sourceRevision":source["revision"],
            "sourceProvenance":source["manifestProvenance"],
            "provenance":detail["provenance"],
            "evidence":detail["evidence"],
            "confidence":detail["confidence"],
            "profile":profile
        }
    })
}

fn closure_in_gstring_diagnostics(document: &GroovyDocument) -> Vec<Value> {
    if !document.diagnostics().is_empty() {
        return Vec::new();
    }
    let nodes = document.nodes();
    let mut diagnostics = Vec::new();
    for index in 0..nodes.len() {
        if nodes[index].kind != "gstring_brace_interpolation" {
            continue;
        }
        let Some(value_index) = nodes[index]
            .children
            .iter()
            .copied()
            .find(|child| nodes[*child].field_name.as_deref() == Some("value"))
        else {
            continue;
        };
        let value = &nodes[value_index];
        if value.kind != "closure" {
            continue;
        }
        diagnostics.push(json!({
            "range": lsp_range(&value.range),
            "severity": 2,
            "code": "jenkins.cps.closure-in-gstring",
            "source": "Jenkins Knowledge",
            "message": "A closure literal inside a GString interpolation is not CPS-safe in Jenkins Pipeline."
        }));
    }
    diagnostics
}

fn non_cps_call_diagnostics(document: &GroovyDocument, runtime: Option<&Runtime>) -> Vec<Value> {
    if !document.diagnostics().is_empty() {
        return Vec::new();
    }

    let nodes = document.nodes();
    let source = document.source();
    let mut local_methods = HashMap::<String, Vec<bool>>::new();

    for (index, node) in nodes.iter().enumerate() {
        if node.kind != "method_declaration" {
            continue;
        }
        let Some(name_index) = node.children.iter().copied()
            .find(|child| nodes[*child].field_name.as_deref() == Some("name"))
        else {
            continue;
        };
        let Some(name) = source.get(nodes[name_index].range.bytes.clone()) else {
            continue;
        };
        local_methods.entry(name.to_owned())
            .or_default()
            .push(method_is_non_cps(index, &nodes, source));
    }

    let verified_steps = runtime.map(|runtime| {
        let mut steps = HashMap::<&str, usize>::new();
        for symbol in runtime.symbols() {
            if symbol["kind"] != "step"
                || symbol["confidence"].as_str() != Some("verified")
                || !has_verified_symbol_evidence(symbol)
            {
                continue;
            }
            if let Some(name) = symbol["name"].as_str() {
                *steps.entry(name).or_default() += 1;
            }
        }
        steps
    });

    let mut diagnostics = Vec::new();
    for (index, node) in nodes.iter().enumerate() {
        if node.kind != "method_invocation" {
            continue;
        }
        // Only implicit-receiver calls are provable in this first slice.
        if node.children.iter().any(|child| nodes[*child].field_name.as_deref() == Some("object")) {
            continue;
        }
        let Some(function_index) = node.children.iter().copied()
            .find(|child| nodes[*child].field_name.as_deref() == Some("function"))
        else {
            continue;
        };
        let function = &nodes[function_index];
        if function.kind != "identifier" {
            continue;
        }
        let Some(name) = source.get(function.range.bytes.clone()) else {
            continue;
        };
        let Some(enclosing_method) = enclosing_noncps_method(index, &nodes, source) else {
            continue;
        };

        let local = local_methods.get(name);
        let is_non_cps_call = match local {
            Some(declarations) if declarations.len() == 1 => !declarations[0],
            Some(_) => false,
            None => verified_steps.as_ref()
                .and_then(|steps| steps.get(name))
                .is_some_and(|count| *count == 1),
        };
        if !is_non_cps_call {
            continue;
        }

        diagnostics.push(json!({
            "range": lsp_range(&function.range),
            "severity": 2,
            "code": "jenkins/cps-call-from-noncps",
            "source": "Jenkins Knowledge",
            "message": format!("Non-CPS method '{}' calls '{}' which may be CPS-transformed.", enclosing_method, name)
        }));
    }
    diagnostics
}

fn enclosing_noncps_method(
    node_index: usize,
    nodes: &[SyntaxNode],
    source: &str,
) -> Option<String> {
    let mut parent = nodes[node_index].parent;
    while let Some(index) = parent {
        let node = &nodes[index];
        if node.kind == "closure" {
            return None;
        }
        if node.kind == "method_declaration" {
            if !method_is_non_cps(index, nodes, source) {
                return None;
            }
            let name_index = node.children.iter().copied()
                .find(|child| nodes[*child].field_name.as_deref() == Some("name"))?;
            return source.get(nodes[name_index].range.bytes.clone()).map(str::to_owned);
        }
        parent = node.parent;
    }
    None
}

fn method_is_non_cps(method_index: usize, nodes: &[SyntaxNode], source: &str) -> bool {
    let mut pending = vec![method_index];
    while let Some(index) = pending.pop() {
        let node = &nodes[index];
        if node.kind.contains("annotation") {
            if let Some(text) = source.get(node.range.bytes.clone()) {
                let normalized = text.chars().filter(|character| !character.is_whitespace())
                    .collect::<String>();
                if normalized == "@NonCPS"
                    || normalized == "@groovy.transform.NonCPS"
                    || normalized.ends_with(".NonCPS")
                {
                    return true;
                }
            }
        }
        pending.extend(node.children.iter().copied());
    }
    false
}

fn diagnostics_for_document(runtime: Option<&Runtime>, uri: &str, text: &str) -> Vec<Value> {
    let mut diagnostics = Vec::new();
    let document = if is_groovy_document_uri(uri) && text.len() <= 2 * 1024 * 1024 {
        GroovyDocument::new(text, PositionEncoding::Utf16).ok()
    } else {
        None
    };
    if let Some(document) = &document {
        diagnostics.extend(document.diagnostics().into_iter().map(|diagnostic| json!({
            "range": lsp_range(&diagnostic.range),
            "severity": 1,
            "code": "groovy.syntax",
            "source": "Groovy",
            "message": diagnostic.message
        })));
    }
    if diagnostics.len() >= 200 || !is_jenkinsfile_uri(uri) {
        diagnostics.truncate(200);
        return diagnostics;
    }
    if let Some(document) = &document {
        diagnostics.extend(closure_in_gstring_diagnostics(document));
    }
    if let (Some(document), Some(runtime)) = (&document, runtime) {
        diagnostics.extend(non_cps_call_diagnostics(document, Some(runtime)));
    }
    let Some(runtime) = runtime else { return diagnostics; };
    let Some(tokens) = scan_identifiers(text) else { return diagnostics; };
    let mut by_name: HashMap<&str, Vec<&Value>> = HashMap::new();
    for symbol in runtime.symbols() {
        if let Some(name) = symbol["name"].as_str() { by_name.entry(name).or_default().push(symbol); }
    }
    let mut details = HashMap::<String, Value>::new();
    for token in &tokens {
        let Some(candidates) = by_name.get(token.name.as_str()) else { continue; };
        if candidates.len() != 1 { continue; }
        for symbol in candidates {
            if symbol["confidence"].as_str() != Some("verified") || !has_verified_symbol_evidence(symbol) { continue; }
            let Some(id) = symbol["id"].as_str() else { continue; };
            let detail = details.entry(id.to_owned()).or_insert_with(|| runtime.get(id).unwrap_or_else(|_| (*symbol).clone()));
            let source_name = detail["source"]["name"].as_str()
                .or_else(|| detail["sourceId"].as_str()).unwrap_or("unknown source");
            let revision = detail["source"]["revision"].as_str().unwrap_or("unknown revision");
            let evidence = format!("Source: {source_name} · revision: {revision} · confidence: verified");

            if symbol["kind"] == "declarative-directive" && token.statement_start {
                let contexts = verified_declared_contexts(symbol);
                if !contexts.is_empty() {
                    let current = if token.declarative { token.context.unwrap_or("pipeline") } else { token.context.unwrap_or("scripted") };
                    if !contexts.iter().any(|context| context == current) {
                        diagnostics.push(diagnostic_for(
                            detail, token, "jenkins.declarative.invalid-context", 1,
                            format!("Declarative directive '{}' is not valid in the '{}' context. Known valid contexts: {}. {evidence}",
                                token.name, current, contexts.join(", ")),
                            runtime.profile(),
                        ));
                    }
                }
            }

            let plugin_dependency = detail["source"]["kind"] == "plugin"
                || detail["availability"]["pluginSourceIds"].as_array().is_some_and(|items| !items.is_empty())
                || detail["executionConstraints"]["pluginDependencies"].as_array().is_some_and(|items| !items.is_empty());
            if plugin_dependency && field_is_verified(symbol, "availability")
                && detail["availability"]["status"] == "unavailable" {
                let reason = detail["availability"]["reason"].as_str().unwrap_or("the catalog marks the required plugin as unavailable");
                diagnostics.push(diagnostic_for(
                    detail, token, "jenkins.plugin.unavailable", 2,
                    format!("'{}' depends on an unavailable Jenkins plugin: {reason}. {evidence}", token.name),
                    runtime.profile(),
                ));
            }
            if field_is_verified(symbol, "executionConstraints")
                && detail["executionConstraints"]["cps"] == "incompatible" {
                diagnostics.push(diagnostic_for(
                    detail, token, "jenkins.pipeline.cps-incompatible", 1,
                    format!("'{}' is known to be incompatible with Pipeline CPS. {evidence}", token.name),
                    runtime.profile(),
                ));
            }
            if field_is_verified(symbol, "executionConstraints")
                && detail["executionConstraints"]["sandbox"] == "rejected" {
                diagnostics.push(diagnostic_for(
                    detail, token, "jenkins.pipeline.sandbox-rejected", 1,
                    format!("'{}' is known to be rejected by the Script Security sandbox. {evidence}", token.name),
                    runtime.profile(),
                ));
            }
            if diagnostics.len() >= 200 { return diagnostics; }
        }
    }
    diagnostics
}

fn groovy_missing_import_diagnostics(
    index: &WorkspaceIndex,
    uri: &str,
    text: &str,
) -> Vec<Value> {
    let Some(model) = semantic_model(index, uri, text) else {
        return Vec::new();
    };
    let mut diagnostics = Vec::new();
    let mut seen = HashSet::new();
    for reference in &model.references {
        if reference.kind != groovy_analysis::ReferenceKind::Type
            || reference.resolved_symbol.is_some()
            || !reference.candidates.is_empty()
            || !seen.insert(reference.range.bytes.start)
        {
            continue;
        }
        let classes = index.find_classes(&reference.name);
        if classes.len() != 1 {
            continue;
        }
        let class = &classes[0];
        if class.uri == uri {
            continue;
        }
        let Some(qualified_name) = class.symbol.qualified_name.as_deref() else {
            continue;
        };
        let Some((package_name, _)) = qualified_name.rsplit_once('.') else {
            continue;
        };
        if model.package_name.as_deref() == Some(package_name)
            || model.imports.iter().any(|import| {
                import.name == reference.name
                    || import.qualified_name.strip_suffix(".*") == Some(package_name)
            })
            || model.type_declarations.iter().any(|ty| {
                model
                    .symbol(ty.symbol_id)
                    .is_some_and(|symbol| symbol.name == reference.name)
            })
        {
            continue;
        }
        if groovy_import_edit(text, &model, &class.symbol).is_none() {
            continue;
        }
        diagnostics.push(json!({
            "range": lsp_range(&reference.range),
            "severity": 2,
            "code": "groovy.missing-import",
            "source": "Groovy",
            "message": format!(
                "Type '{}' is available as '{}'; add an import.",
                reference.name, qualified_name
            )
        }));
    }
    diagnostics
}

fn publish_diagnostics(
    connection: &Connection,
    index: &WorkspaceIndex,
    uri: &str,
    runtime: Option<&Runtime>,
    text: &str,
) {
    let mut diagnostics = diagnostics_for_document(runtime, uri, text);
    if is_groovy_document_uri(uri) {
        diagnostics.extend(groovy_missing_import_diagnostics(index, uri, text));
        if text.len() <= 2 * 1024 * 1024 {
            if let Ok(document) = GroovyDocument::new(text, PositionEncoding::Utf16) {
                diagnostics.extend(groovy_analysis::lint::lint(&document).into_iter().filter(|diagnostic| diagnostic.rule_id != "groovy/syntax-error").map(|diagnostic| {
                let severity = match diagnostic.severity {
                    groovy_analysis::lint::LintSeverity::Error => 1,
                    groovy_analysis::lint::LintSeverity::Warning => 2,
                    groovy_analysis::lint::LintSeverity::Information => 3,
                };
                json!({
                    "range": lsp_range(&diagnostic.range),
                    "severity": severity,
                    "code": diagnostic.rule_id,
                    "source": "jenkins-knowledge",
                    "message": diagnostic.message
                })
                }));
            }
        }
    }
    let notification = Notification::new(
        "textDocument/publishDiagnostics".into(),
        json!({"uri":uri,"diagnostics":diagnostics}),
    );
    let _ = connection.sender.send(Message::Notification(notification));
}

fn file_uri_path(uri: &str) -> Option<PathBuf> {
    let decoded = percent_decode_path(uri.strip_prefix("file://")?);
    #[cfg(windows)]
    let decoded = {
        if let Some(path) = decoded.strip_prefix('/').filter(|path| path.as_bytes().get(1) == Some(&b':')) {
            path.to_owned()
        } else if !decoded.starts_with('/') {
            format!("\\\\{}", decoded.replace('/', "\\\\"))
        } else {
            decoded
        }
    };
    Some(PathBuf::from(decoded))
}

fn percent_decode_path(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            if let (Some(high), Some(low)) = ((bytes[index + 1] as char).to_digit(16), (bytes[index + 2] as char).to_digit(16)) {
                decoded.push((high * 16 + low) as u8);
                index += 3;
                continue;
            }
        }
        decoded.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

fn workspace_roots(initialization: &Value) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(folders) = initialization.pointer("/workspaceFolders").and_then(Value::as_array) {
        roots.extend(folders.iter().filter_map(|folder| {
            folder.get("uri").and_then(Value::as_str).and_then(file_uri_path)
        }));
    }
    for root in [
        initialization.pointer("/initializationOptions/workspaceRoot").and_then(Value::as_str).map(PathBuf::from),
        initialization.get("rootPath").and_then(Value::as_str).map(PathBuf::from),
        initialization.get("rootUri").and_then(Value::as_str).and_then(file_uri_path),
    ].into_iter().flatten() {
        if !roots.contains(&root) { roots.push(root); }
    }
    roots
}

fn select_runtime(settings: &Value, runtime: &mut Option<Runtime>, root: Option<&Path>) -> Result<String, String> {
    match open_runtime(settings, root) {
        Ok(next) => {
            let profile = next.profile().to_owned();
            *runtime = Some(next);
            Ok(profile)
        }
        Err(error) => {
            *runtime = None;
            Err(error.to_string())
        }
    }
}

fn path_to_file_uri(path: &Path) -> String {
    let path = path.to_string_lossy().replace('\\', "/");
    let mut uri = if path.starts_with('/') { "file://".to_owned() } else { "file:///".to_owned() };
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b':' | b'-' | b'_' | b'.' | b'~') {
            uri.push(byte as char);
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri
}

#[derive(Clone, Default)]
struct WorkspaceScanConfig {
    max_files: usize,
    max_file_bytes: u64,
    max_total_bytes: u64,
    include: Vec<String>,
    exclude: Vec<String>,
}

impl WorkspaceScanConfig {
    fn from_settings(settings: &Value) -> Self {
        let config = settings.get("workspaceIndex").unwrap_or(&Value::Null);
        let strings = |key: &str| config.get(key).and_then(Value::as_array)
            .into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect::<Vec<_>>();
        Self {
            max_files: config.get("maxFiles").and_then(Value::as_u64).unwrap_or(2_000).clamp(1, 20_000) as usize,
            max_file_bytes: config.get("maxFileBytes").and_then(Value::as_u64).unwrap_or(2 * 1024 * 1024).clamp(1, 16 * 1024 * 1024),
            max_total_bytes: config.get("maxTotalBytes").and_then(Value::as_u64).unwrap_or(64 * 1024 * 1024).clamp(1, 512 * 1024 * 1024),
            include: {
                let configured = strings("include");
                if configured.is_empty() { vec![".groovy".into(), "Jenkinsfile".into()] } else { configured }
            },
            exclude: strings("exclude"),
        }
    }

    fn includes(&self, path: &Path, root: &Path) -> bool {
        let relative = path.strip_prefix(root).unwrap_or(path).to_string_lossy().replace('\\', "/");
        let file_name = path.file_name().and_then(|name| name.to_str()).unwrap_or_default();
        self.include.iter().any(|pattern| relative.ends_with(pattern) || file_name == pattern)
            && !self.exclude.iter().any(|pattern| relative == *pattern || relative.starts_with(&format!("{pattern}/")))
    }
}

type WorkspaceChange = (String, Option<String>);

struct WorkspaceIndexes {
    roots: Vec<PathBuf>,
    indexes: HashMap<PathBuf, WorkspaceIndex>,
    fallback: WorkspaceIndex,
}

impl WorkspaceIndexes {
    fn new(roots: Vec<PathBuf>, runtime: Option<&Runtime>) -> Self {
        let mut indexes = Self {
            roots: Vec::new(),
            indexes: HashMap::new(),
            fallback: WorkspaceIndex::default(),
        };
        indexes.update_roots(roots);
        indexes.configure_knowledge_package(runtime);
        indexes
    }

    fn update_roots(&mut self, roots: Vec<PathBuf>) {
        self.roots = roots;
        self.roots.sort();
        self.roots.dedup();
        self.indexes.retain(|root, _| self.roots.contains(root));
        for root in &self.roots {
            self.indexes.entry(root.clone()).or_default();
        }
    }

    fn root_for_uri(&self, uri: &str) -> Option<&PathBuf> {
        let path = file_uri_path(uri)?;
        self.roots.iter().filter(|root| path.starts_with(root))
            .max_by_key(|root| root.components().count())
    }

    fn for_uri(&self, uri: &str) -> &WorkspaceIndex {
        self.root_for_uri(uri).and_then(|root| self.indexes.get(root)).unwrap_or(&self.fallback)
    }

    fn for_uri_mut(&mut self, uri: &str) -> &mut WorkspaceIndex {
        let root = self.root_for_uri(uri).cloned();
        if let Some(root) = root {
            if let Some(index) = self.indexes.get_mut(&root) { return index; }
        }
        &mut self.fallback
    }

    fn configure_knowledge_package(&mut self, runtime: Option<&Runtime>) {
        for index in self.indexes.values_mut() {
            configure_knowledge_package(index, runtime);
        }
        configure_knowledge_package(&mut self.fallback, runtime);
    }

    fn restore_open_documents(&mut self, documents: &HashMap<String, String>) {
        for (uri, source) in documents {
            let target_root = self.root_for_uri(uri).cloned();
            for (root, index) in &mut self.indexes {
                if target_root.as_ref() != Some(root) { index.remove(uri); }
            }
            if target_root.is_some() { self.fallback.remove(uri); }
            let index = self.for_uri_mut(uri);
            if index.update_source(uri, source, PositionEncoding::Utf16).is_err() {
                index.remove(uri);
            }
        }
    }

    fn document_count(&self) -> usize {
        self.indexes.values().map(WorkspaceIndex::document_count).sum::<usize>()
            + self.fallback.document_count()
    }
}

fn configure_java_classpaths(
    indexes: &mut WorkspaceIndexes,
    settings: &Value,
    connection: &Connection,
) {
    for root in &indexes.roots.clone() {
        if let Some(index) = indexes.indexes.get_mut(root) {
            configure_java_classpath(index, settings, std::slice::from_ref(root), connection);
        }
    }
    configure_java_classpath(&mut indexes.fallback, settings, &[], connection);
}

struct WorkspaceIndexer {
    receiver: Receiver<WorkspaceChange>,
    roots: Arc<Mutex<Vec<PathBuf>>>,
    config: Arc<Mutex<WorkspaceScanConfig>>,
    ready: Arc<AtomicBool>,
    pending: Arc<std::sync::atomic::AtomicUsize>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl WorkspaceIndexer {
    fn start(roots: Vec<PathBuf>, config: WorkspaceScanConfig) -> Self {
        let roots = Arc::new(Mutex::new(roots));
        let stop = Arc::new(AtomicBool::new(false));
        let config = Arc::new(Mutex::new(config));
        let ready = Arc::new(AtomicBool::new(false));
        let pending = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let worker_pending = Arc::clone(&pending);
        let worker_roots = Arc::clone(&roots);
        let worker_config = Arc::clone(&config);
        let worker_ready = Arc::clone(&ready);
        let worker_stop = Arc::clone(&stop);
        let (sender, receiver) = mpsc::channel();
        let worker = thread::spawn(move || {
            let mut known = HashMap::<PathBuf, (u64, SystemTime)>::new();
            let mut previous_roots = Vec::new();
            while !worker_stop.load(Ordering::Relaxed) {
                let mut roots = worker_roots.lock().map(|roots| roots.clone()).unwrap_or_default();
                roots.sort();
                roots.dedup();
                if roots != previous_roots {
                    known.clear();
                    previous_roots = roots.clone();
                }
                let config = worker_config.lock().map(|config| config.clone()).unwrap_or_default();
                let mut seen = HashSet::new();
                let mut scanned = 0usize;
                let mut scanned_bytes = 0u64;
                for root in roots {
                    let mut directories = vec![root.clone()];
                    while let Some(directory) = directories.pop() {
                        if worker_stop.load(Ordering::Relaxed) || scanned >= config.max_files { break; }
                        let Ok(entries) = fs::read_dir(&directory) else { continue; };
                        let mut entries = entries.flatten().collect::<Vec<_>>();
                        entries.sort_by_key(|entry| entry.path());
                        for entry in entries {
                            if worker_stop.load(Ordering::Relaxed) || scanned >= config.max_files { break; }
                            let path = entry.path();
                            let Ok(kind) = entry.file_type() else { continue; };
                            if kind.is_dir() {
                                let name = path.file_name().and_then(|name| name.to_str()).unwrap_or_default();
                                if ![".git", ".gradle", ".idea", ".vscode", "build", "dist", "node_modules", "target", "vendor", ".venv"]
                                    .contains(&name) && !config.exclude.iter().any(|excluded| name == excluded)
                                {
                                    directories.push(path);
                                }
                                continue;
                            }
                            if !kind.is_file() || !config.includes(&path, &root) { continue; }
                            let Ok(metadata) = fs::metadata(&path) else { continue; };
                            if metadata.len() > config.max_file_bytes
                                || scanned_bytes.saturating_add(metadata.len()) > config.max_total_bytes
                            {
                                continue;
                            }
                            let modified = metadata.modified().unwrap_or(UNIX_EPOCH);
                            seen.insert(path.clone());
                            scanned += 1;
                            scanned_bytes += metadata.len();
                            if known.get(&path).is_some_and(|fingerprint| *fingerprint == (metadata.len(), modified)) {
                                continue;
                            }
                            if let Ok(source) = fs::read_to_string(&path) {
                                known.insert(path.clone(), (metadata.len(), modified));
                                worker_pending.fetch_add(1, Ordering::Relaxed);
                                if sender.send((path_to_file_uri(&path), Some(source))).is_err() {
                                    worker_pending.fetch_sub(1, Ordering::Relaxed);
                                    return;
                                }
                            }
                        }
                    }
                }
                worker_ready.store(true, Ordering::Release);
                let removed = known.keys().filter(|path| !seen.contains(*path)).cloned().collect::<Vec<_>>();
                for path in removed {
                    known.remove(&path);
                    worker_pending.fetch_add(1, Ordering::Relaxed);
                    if sender.send((path_to_file_uri(&path), None)).is_err() {
                        worker_pending.fetch_sub(1, Ordering::Relaxed);
                        return;
                    }
                }
                for _ in 0..10 {
                    if worker_stop.load(Ordering::Relaxed) { return; }
                    thread::sleep(Duration::from_millis(100));
                }
            }
        });
        Self { receiver, roots, config, ready, pending, stop, worker: Some(worker) }
    }

}

impl Drop for WorkspaceIndexer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() { let _ = worker.join(); }
    }
}

fn apply_workspace_changes(
    receiver: &Receiver<WorkspaceChange>,
    indexes: &mut WorkspaceIndexes,
    open_documents: &HashMap<String, String>,
    pending: &std::sync::atomic::AtomicUsize,
) {
    for (uri, source) in receiver.try_iter().take(32) {
        pending.fetch_sub(1, Ordering::Relaxed);
        if open_documents.contains_key(&uri) { continue; }
        let index = indexes.for_uri_mut(&uri);
        match source {
            Some(source) if is_groovy_document_uri(&uri) => {
                if index.update_source(&uri, &source, PositionEncoding::Utf16).is_err() {
                    index.remove(&uri);
                }
            }
            _ => { index.remove(&uri); }
        }
    }
}

fn run(connection: Connection, initialization: Value) -> Result<(), Box<dyn Error>> {
    let roots = workspace_roots(&initialization);
    let root = roots.first().cloned();
    let mut runtime = match open_runtime(initialization.get("initializationOptions").unwrap_or(&Value::Null), root.as_deref()) {
        Ok(runtime) => Some(runtime),
        Err(error) => { log(&connection, error.to_string(), 1); None }
    };
    let indexer = WorkspaceIndexer::start(
        roots.clone(),
        WorkspaceScanConfig::from_settings(initialization.get("initializationOptions").unwrap_or(&Value::Null)),
    );
    let mut workspace_indexes = WorkspaceIndexes::new(roots.clone(), runtime.as_ref());
    configure_java_classpaths(
        &mut workspace_indexes,
        initialization.get("initializationOptions").unwrap_or(&Value::Null),
        &connection,
    );
    let mut documents: HashMap<String, String> = HashMap::new();
    let mut document_versions: HashMap<String, i64> = HashMap::new();

    loop {
        apply_workspace_changes(&indexer.receiver, &mut workspace_indexes, &documents, &indexer.pending);
        let message = match connection.receiver.recv_timeout(Duration::from_millis(100)) {
            Ok(message) => message,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        match message {
            Message::Request(request) if request.method == "jenkinsKnowledge/reload" => {
                match select_runtime(settings(&request.params), &mut runtime, root.as_deref()) {
                    Ok(profile) => {
                        log(&connection, format!("Loaded Knowledge Package profile '{profile}'"), 3);
                        workspace_indexes.configure_knowledge_package(runtime.as_ref());
                        for (uri, text) in &documents { publish_diagnostics(&connection, workspace_indexes.for_uri(uri), uri, runtime.as_ref(), text); }
                        connection.sender.send(Message::Response(Response::new_ok(
                            request.id, json!({"status":"loaded","profile":profile})
                        )))?;
                    }
                    Err(error) => {
                        log(&connection, error.clone(), 1);
                        workspace_indexes.configure_knowledge_package(None);
                        for (uri, text) in &documents { publish_diagnostics(&connection, workspace_indexes.for_uri(uri), uri, None, text); }
                        connection.sender.send(Message::Response(Response::new_err(
                            request.id, lsp_server::ErrorCode::InvalidParams as i32, error
                        )))?;
                    }
                }
            }
            Message::Request(request) => {
                let active_roots = indexer.roots.lock().map(|roots| roots.clone()).unwrap_or_default();
                let request_uri = request.params.pointer("/textDocument/uri").and_then(Value::as_str).unwrap_or_default();
                let workspace_index = workspace_indexes.for_uri(request_uri);
                let index_ready = indexer.ready.load(Ordering::Acquire);
                let pending_events = indexer.pending.load(Ordering::Relaxed);
                let indexed_documents = workspace_indexes.document_count();
                handle_request(
                    &connection,
                    request,
                    RequestContext {
                        runtime: runtime.as_ref(),
                        documents: &documents,
                        document_versions: &document_versions,
                        workspace_index,
                        workspace_indexes: &workspace_indexes,
                        workspace_roots: &active_roots,
                        index_ready,
                        pending_events,
                        indexed_documents,
                    },
                )?
            },
            Message::Notification(notification) => match notification.method.as_str() {
                "exit" => break,
                "textDocument/didOpen" => {
                    if let (Some(uri), Some(text)) = (
                        notification.params.pointer("/textDocument/uri").and_then(Value::as_str),
                        notification.params.pointer("/textDocument/text").and_then(Value::as_str),
                    ) {
                        documents.insert(uri.into(), text.into());
                        if let Some(version) = notification.params.pointer("/textDocument/version").and_then(Value::as_i64) {
                            document_versions.insert(uri.into(), version);
                        }
                        if is_groovy_document_uri(uri)
                            && workspace_indexes.for_uri_mut(uri).update_source(uri, text, PositionEncoding::Utf16).is_err()
                        {
                            workspace_indexes.for_uri_mut(uri).remove(uri);
                        }
                        publish_diagnostics(&connection, workspace_indexes.for_uri(uri), uri, runtime.as_ref(), text);
                    }
                }
                "textDocument/didChange" => {
                    if let (Some(uri), Some(text)) = (
                        notification.params.pointer("/textDocument/uri").and_then(Value::as_str),
                        notification.params.pointer("/contentChanges/0/text").and_then(Value::as_str),
                    ) {
                        documents.insert(uri.into(), text.into());
                        if let Some(version) = notification.params.pointer("/textDocument/version").and_then(Value::as_i64) {
                            document_versions.insert(uri.into(), version);
                        }
                        if is_groovy_document_uri(uri)
                            && workspace_indexes.for_uri_mut(uri).update_source(uri, text, PositionEncoding::Utf16).is_err()
                        {
                            workspace_indexes.for_uri_mut(uri).remove(uri);
                        }
                        publish_diagnostics(&connection, workspace_indexes.for_uri(uri), uri, runtime.as_ref(), text);
                    }
                }
                "textDocument/didSave" => {
                    if let Some(uri) = notification.params.pointer("/textDocument/uri").and_then(Value::as_str) {
                        let text = notification.params.pointer("/text")
                            .and_then(Value::as_str)
                            .or_else(|| documents.get(uri).map(String::as_str));
                        if let Some(text) = text {
                            publish_diagnostics(&connection, workspace_indexes.for_uri(uri), uri, runtime.as_ref(), text);
                        }
                    }
                }
                "textDocument/didClose" => {
                    if let Some(uri) = notification.params.pointer("/textDocument/uri").and_then(Value::as_str) {
                        documents.remove(uri);
                        document_versions.remove(uri);
                        if is_groovy_document_uri(uri) {
                            if let Some(path) = file_uri_path(uri) {
                                if let Ok(text) = fs::read_to_string(path) {
                                    if workspace_indexes.for_uri_mut(uri).update_source(uri, &text, PositionEncoding::Utf16).is_err() {
                                        workspace_indexes.for_uri_mut(uri).remove(uri);
                                    }
                                } else {
                                    workspace_indexes.for_uri_mut(uri).remove(uri);
                                }
                            } else {
                                workspace_indexes.for_uri_mut(uri).remove(uri);
                            }
                        }
                        publish_diagnostics(&connection, workspace_indexes.for_uri(uri), uri, None, "");
                    }
                }
                "workspace/didChangeWorkspaceFolders" => {
                    let active_roots = if let Ok(mut roots) = indexer.roots.lock() {
                        indexer.ready.store(false, Ordering::Release);
                        if let Some(removed) = notification.params.pointer("/event/removed").and_then(Value::as_array) {
                            for folder in removed {
                                if let Some(path) = folder.get("uri").and_then(Value::as_str).and_then(file_uri_path) {
                                    roots.retain(|root| root != &path);
                                }
                            }
                        }
                        if let Some(added) = notification.params.pointer("/event/added").and_then(Value::as_array) {
                            for folder in added {
                                if let Some(path) = folder.get("uri").and_then(Value::as_str).and_then(file_uri_path) {
                                    if !roots.contains(&path) { roots.push(path); }
                                }
                            }
                        }
                        Some(roots.clone())
                    } else {
                        None
                    };
                    if let Some(active_roots) = active_roots {
                        workspace_indexes.update_roots(active_roots);
                        workspace_indexes.configure_knowledge_package(runtime.as_ref());
                        workspace_indexes.restore_open_documents(&documents);
                        configure_java_classpaths(
                            &mut workspace_indexes,
                            initialization.get("initializationOptions").unwrap_or(&Value::Null),
                            &connection,
                        );
                    }
                }
                "workspace/didChangeConfiguration" => {
                    if let Ok(mut config) = indexer.config.lock() {
                        *config = WorkspaceScanConfig::from_settings(settings(&notification.params));
                    }
                    configure_java_classpaths(&mut workspace_indexes, settings(&notification.params), &connection);
                    match select_runtime(settings(&notification.params), &mut runtime, root.as_deref()) {
                        Ok(profile) => log(&connection, format!("Loaded Knowledge Package profile '{profile}'"), 3),
                        Err(error) => log(&connection, error, 1),
                    }
                    workspace_indexes.configure_knowledge_package(runtime.as_ref());
                    for (uri, text) in &documents { publish_diagnostics(&connection, workspace_indexes.for_uri(uri), uri, runtime.as_ref(), text); }
                }
                _ => {}
            },
            Message::Response(_) => {}
        }
    }
    Ok(())
}

fn search_options(params: &Value, limit: usize) -> SearchOptions {
    SearchOptions {
        query: params.get("query").and_then(Value::as_str).unwrap_or("").to_owned(),
        kind: params.get("kind").and_then(Value::as_str).map(str::to_owned),
        source: params.get("source").and_then(Value::as_str).map(str::to_owned),
        controller: params.get("controller").and_then(Value::as_str).map(str::to_owned),
        plugin: params.get("plugin").and_then(Value::as_str).map(str::to_owned),
        owner: params.get("owner").and_then(Value::as_str).map(str::to_owned),
        type_name: params.get("type").and_then(Value::as_str).map(str::to_owned),
        confidence: params.get("confidence").and_then(Value::as_str).map(str::to_owned),
        prefix: None,
        contexts: params.get("context").and_then(Value::as_str).map(|value| vec![value.to_owned()]),
        kinds: None,
        source_kind: params.get("sourceKind").and_then(Value::as_str).map(str::to_owned),
        limit,
    }
}

fn dispatch_knowledge_request(runtime: &Runtime, method: &str, params: &Value) -> Result<Value, String> {
    match method {
        "jenkinsKnowledge/list" => {
            let limit = params.get("limit").and_then(Value::as_u64).unwrap_or(50) as usize;
            if !(1..=MAX_SEARCH_RESULTS).contains(&limit) {
                return Err(format!("limit must be between 1 and {MAX_SEARCH_RESULTS}"));
            }
            let offset = params.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize;
            if offset > MAX_SEARCH_OFFSET {
                return Err(format!("offset must be between 0 and {MAX_SEARCH_OFFSET}"));
            }
            let options = search_options(params, limit);
            let page = runtime.search_page(&options, offset).map_err(|error| error.to_string())?;
            let returned = page.results.len();
            let next_offset = if page.has_more { Some(page.offset + returned) } else { None };
            Ok(json!({
                "profile":runtime.profile(),
                "offset":page.offset,
                "limit":page.limit,
                "total":page.total,
                "returned":returned,
                "hasMore":page.has_more,
                "nextOffset":next_offset,
                "results":page.results
            }))
        }
        "jenkinsKnowledge/get" => {
            let name = params.get("nameOrId").or_else(|| params.get("id"))
                .and_then(Value::as_str).filter(|value| !value.is_empty())
                .ok_or_else(|| "nameOrId or id is required".to_string())?;
            runtime.get(name).map_err(|error| error.to_string())
        }
        "jenkinsKnowledge/controller" => Ok(json!({
            "profile":runtime.profile(),
            "controller":runtime.controller_details()
        })),
        "jenkinsKnowledge/plugins" => Ok(json!({
            "profile":runtime.profile(),
            "status":runtime.plugin_inventory_status(),
            "plugins":runtime.plugins()
        })),
        "jenkinsKnowledge/sources" => Ok(json!({
            "profile":runtime.profile(),
            "sources":runtime.source_details()
        })),
        _ => Err(format!("unsupported Knowledge request: {method}")),
    }
}

struct RequestContext<'a> {
    runtime: Option<&'a Runtime>,
    documents: &'a HashMap<String, String>,
    document_versions: &'a HashMap<String, i64>,
    workspace_index: &'a WorkspaceIndex,
    workspace_indexes: &'a WorkspaceIndexes,
    workspace_roots: &'a [PathBuf],
    index_ready: bool,
    pending_events: usize,
    indexed_documents: usize,
}

fn handle_request(
    connection: &Connection,
    request: Request,
    context: RequestContext<'_>,
) -> Result<(), Box<dyn Error>> {
    let RequestContext {
        runtime,
        documents,
        document_versions,
        workspace_index,
        workspace_indexes,
        workspace_roots,
        index_ready,
        pending_events,
        indexed_documents,
    } = context;
    let result = match request.method.as_str() {
        "shutdown" => Value::Null,
        "textDocument/formatting" => {
            let uri = request.params.pointer("/textDocument/uri").and_then(Value::as_str).unwrap_or_default();
            let text = documents.get(uri).map(String::as_str).unwrap_or("");
            if !is_groovy_document_uri(uri) || text.len() > 2 * 1024 * 1024 {
                json!([])
            } else {
                let tab_size = request.params.pointer("/options/tabSize")
                    .and_then(Value::as_u64).unwrap_or(4).clamp(1, 16) as usize;
                let insert_spaces = request.params.pointer("/options/insertSpaces")
                    .and_then(Value::as_bool).unwrap_or(true);
                let options = groovy_syntax::formatter::FormatOptions {
                    indent_width: tab_size,
                    use_tabs: !insert_spaces,
                    crlf: text.contains("\r\n"),
                };
                match groovy_syntax::formatter::format_groovy(text, &options) {
                    Ok(formatted) if formatted != text => {
                        let lines = text.split('\n').collect::<Vec<_>>();
                        let last_line = lines.last().copied().unwrap_or("").trim_end_matches('\r');
                        json!([{
                            "range": {
                                "start": {"line": 0, "character": 0},
                                "end": {
                                    "line": lines.len().saturating_sub(1),
                                    "character": last_line.encode_utf16().count()
                                }
                            },
                            "newText": formatted
                        }])
                    }
                    _ => json!([]),
                }
            }
        },
        "textDocument/completion" => {
            let uri = request.params.pointer("/textDocument/uri").and_then(Value::as_str).unwrap_or_default();
            let line = request.params.pointer("/position/line").and_then(Value::as_u64).unwrap_or(0) as usize;
            let character = request.params.pointer("/position/character").and_then(Value::as_u64).unwrap_or(0) as usize;
            let text = documents.get(uri).map(String::as_str).unwrap_or("");
            completion_for_document_with_index(
                runtime, uri, text, line, character, workspace_roots, workspace_index,
            )
        },
        "jenkinsKnowledge/indexStatus" => json!({
            "status": if index_ready && pending_events == 0 { "ready" } else { "indexing" },
            "indexedDocuments": indexed_documents,
            "pendingEvents": pending_events,
            "workspaceRoots": workspace_roots.len()
        }),
        "jenkinsKnowledge/coverage" => json!({
            "profile": runtime.map(Runtime::profile),
            "coverage": runtime.map(Runtime::coverage).unwrap_or(&[])
        }),
        "jenkinsKnowledge/collection" => collection_outcome(runtime),
        "jenkinsKnowledge/search" => {
            let Some(runtime) = runtime else {
                connection.sender.send(Message::Response(Response::new_err(
                    request.id, lsp_server::ErrorCode::InvalidRequest as i32,
                    "No Knowledge Package is loaded".to_string()
                )))?;
                return Ok(());
            };
            let limit = request.params.get("limit").and_then(Value::as_u64).unwrap_or(50) as usize;
            if !(1..=MAX_SEARCH_RESULTS).contains(&limit) {
                connection.sender.send(Message::Response(Response::new_err(
                    request.id, lsp_server::ErrorCode::InvalidParams as i32,
                    format!("limit must be between 1 and {MAX_SEARCH_RESULTS}")
                )))?;
                return Ok(());
            }
            let options = search_options(&request.params, limit);
            json!({"profile": runtime.profile(), "limit": limit, "results": runtime.search_with_options(&options)})
        },
        "jenkinsKnowledge/list" | "jenkinsKnowledge/get" | "jenkinsKnowledge/controller" | "jenkinsKnowledge/plugins" | "jenkinsKnowledge/sources" => {
            let Some(runtime) = runtime else {
                connection.sender.send(Message::Response(Response::new_err(
                    request.id, lsp_server::ErrorCode::InvalidRequest as i32,
                    "No Knowledge Package is loaded".to_string()
                )))?;
                return Ok(());
            };
            match dispatch_knowledge_request(runtime, &request.method, &request.params) {
                Ok(result) => result,
                Err(error) => {
                    connection.sender.send(Message::Response(Response::new_err(
                        request.id, lsp_server::ErrorCode::InvalidParams as i32, error
                    )))?;
                    return Ok(());
                }
            }
        },
        "textDocument/signatureHelp" => {
            let uri = request.params.pointer("/textDocument/uri").and_then(Value::as_str).unwrap_or_default();
            let line = request.params.pointer("/position/line").and_then(Value::as_u64).unwrap_or(0) as usize;
            let character = request.params.pointer("/position/character").and_then(Value::as_u64).unwrap_or(0) as usize;
            let text = documents.get(uri).map(String::as_str).unwrap_or("");
            let jenkinsfile = is_jenkinsfile_uri(uri);
            let shared_library = !jenkinsfile && is_shared_library_document_in_roots(runtime, uri, workspace_roots);
            if jenkinsfile || shared_library {
                let semantic = groovy_signature_help_with_knowledge(
                    workspace_index, text, line, character, jenkinsfile || shared_library,
                );
                if semantic.is_null() {
                    signature_help(runtime, text, line, character, shared_library)
                } else {
                    semantic
                }
            } else if is_groovy_document_uri(uri) {
                groovy_signature_help_with_knowledge(workspace_index, text, line, character, false)
            } else { Value::Null }
        },
        "textDocument/hover" => {
            let uri = request.params.pointer("/textDocument/uri").and_then(Value::as_str).unwrap_or_default();
            let line = request.params.pointer("/position/line").and_then(Value::as_u64).unwrap_or(0) as usize;
            let character = request.params.pointer("/position/character").and_then(Value::as_u64).unwrap_or(0) as usize;
            let text = documents.get(uri).map(String::as_str).unwrap_or("");
            let include_knowledge_symbols =
                is_jenkinsfile_uri(uri) || is_shared_library_document_in_roots(runtime, uri, workspace_roots);
            let semantic = if is_groovy_document_uri(uri) {
                groovy_hover_with_knowledge(
                    workspace_index, uri, text, line, character, include_knowledge_symbols,
                )
            } else {
                Value::Null
            };
            if !semantic.is_null() {
                semantic
            } else {
                let word = if is_jenkinsfile_uri(uri) || is_shared_library_document_in_roots(runtime, uri, workspace_roots) {
                    documents.get(uri).and_then(|text| word_at(text, line, character))
                } else { None };
                hover(runtime, word)
            }
        }
        "textDocument/codeAction" => {
            let uri = request.params.pointer("/textDocument/uri").and_then(Value::as_str).unwrap_or_default();
            let text = documents.get(uri).map(String::as_str).unwrap_or("");
            if is_groovy_document_uri(uri) {
                groovy_code_actions(
                    workspace_index,
                    uri,
                    text,
                    document_versions.get(uri).copied(),
                    &request.params,
                )
            } else {
                json!([])
            }
        }
        "textDocument/documentHighlight" => {
            let uri = request.params.pointer("/textDocument/uri").and_then(Value::as_str).unwrap_or_default();
            let line = request.params.pointer("/position/line").and_then(Value::as_u64).unwrap_or(0) as usize;
            let character = request.params.pointer("/position/character").and_then(Value::as_u64).unwrap_or(0) as usize;
            let text = documents.get(uri).map(String::as_str).unwrap_or("");
            if is_groovy_document_uri(uri) {
                groovy_document_highlights(workspace_index, uri, text, line, character)
            } else {
                json!([])
            }
        }
        "textDocument/references" => {
            let uri = request.params.pointer("/textDocument/uri").and_then(Value::as_str).unwrap_or_default();
            let line = request.params.pointer("/position/line").and_then(Value::as_u64).unwrap_or(0) as usize;
            let character = request.params.pointer("/position/character").and_then(Value::as_u64).unwrap_or(0) as usize;
            let text = documents.get(uri).map(String::as_str).unwrap_or("");
            if is_groovy_document_uri(uri) {
                groovy_references(
                    workspace_index,
                    uri,
                    text,
                    line,
                    character,
                    request.params.pointer("/context/includeDeclaration")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                )
            } else {
                json!([])
            }
        }
        "textDocument/prepareRename" => {
            let uri = request.params.pointer("/textDocument/uri").and_then(Value::as_str).unwrap_or_default();
            let line = request.params.pointer("/position/line").and_then(Value::as_u64).unwrap_or(0) as usize;
            let character = request.params.pointer("/position/character").and_then(Value::as_u64).unwrap_or(0) as usize;
            let text = documents.get(uri).map(String::as_str).unwrap_or("");
            if is_groovy_document_uri(uri) {
                groovy_prepare_rename(workspace_index, uri, text, line, character)
            } else {
                Value::Null
            }
        }
        "textDocument/rename" => {
            let uri = request.params.pointer("/textDocument/uri").and_then(Value::as_str).unwrap_or_default();
            let line = request.params.pointer("/position/line").and_then(Value::as_u64).unwrap_or(0) as usize;
            let character = request.params.pointer("/position/character").and_then(Value::as_u64).unwrap_or(0) as usize;
            let new_name = request.params.get("newName").and_then(Value::as_str).unwrap_or_default();
            let text = documents.get(uri).map(String::as_str).unwrap_or("");
            if is_groovy_document_uri(uri) {
                groovy_rename(workspace_index, uri, text, line, character, new_name)
            } else {
                Value::Null
            }
        }
        "textDocument/typeDefinition" => {
            let uri = request.params.pointer("/textDocument/uri").and_then(Value::as_str).unwrap_or_default();
            let line = request.params.pointer("/position/line").and_then(Value::as_u64).unwrap_or(0) as usize;
            let character = request.params.pointer("/position/character").and_then(Value::as_u64).unwrap_or(0) as usize;
            let text = documents.get(uri).map(String::as_str).unwrap_or("");
            if is_groovy_document_uri(uri) {
                groovy_type_definition(workspace_index, uri, text, line, character)
            } else {
                json!([])
            }
        }
        "textDocument/definition" => {
            let uri = request.params.pointer("/textDocument/uri").and_then(Value::as_str).unwrap_or_default();
            let line = request.params.pointer("/position/line").and_then(Value::as_u64).unwrap_or(0) as usize;
            let character = request.params.pointer("/position/character").and_then(Value::as_u64).unwrap_or(0) as usize;
            let text = documents.get(uri).map(String::as_str).unwrap_or("");
            let include_knowledge_symbols =
                is_jenkinsfile_uri(uri) || is_shared_library_document_in_roots(runtime, uri, workspace_roots);
            let semantic = if is_groovy_document_uri(uri) {
                groovy_definition_with_knowledge(
                    workspace_index, uri, text, line, character, include_knowledge_symbols,
                )
            } else {
                Value::Null
            };
            if !semantic.is_null() {
                semantic
            } else {
                let word = if is_jenkinsfile_uri(uri) || is_shared_library_document_in_roots(runtime, uri, workspace_roots) {
                    documents.get(uri).and_then(|text| word_at(text, line, character))
                } else { None };
                definition(runtime, word)
            }
        }
        "workspace/symbol" => {
            let query = request.params.get("query").and_then(Value::as_str).unwrap_or("");
            let limit = request.params.get("limit").and_then(Value::as_u64)
                .unwrap_or(200).clamp(1, 1_000) as usize;
            groovy_workspace_symbols(
                workspace_indexes.indexes.values().chain(std::iter::once(&workspace_indexes.fallback)),
                query,
                limit,
            )
        }
        "textDocument/documentSymbol" => {
            let uri = request.params.pointer("/textDocument/uri").and_then(Value::as_str).unwrap_or_default();
            let text = documents.get(uri).map(String::as_str).unwrap_or("");
            if is_groovy_document_uri(uri) {
                groovy_document_symbols(workspace_index, uri, text)
            } else {
                json!([])
            }
        }
        _ => {
            let response = Response::new_err(request.id, lsp_server::ErrorCode::MethodNotFound as i32,
                format!("unsupported method: {}", request.method));
            connection.sender.send(Message::Response(response))?;
            return Ok(());
        }
    };
    connection.sender.send(Message::Response(Response::new_ok(request.id, result)))?;
    Ok(())
}

pub fn serve() -> Result<(), Box<dyn Error>> {
    eprintln!("Jenkins Knowledge LSP v{} started; waiting for client initialization (stdio)", env!("CARGO_PKG_VERSION"));
    let (connection, io_threads) = Connection::stdio();
    let (initialize_id, initialization) = connection.initialize_start()?;
    connection.initialize_finish(initialize_id, json!({
        "capabilities": {
            "textDocumentSync": {"openClose": true, "change": 1},
            "documentFormattingProvider": true,
            "completionProvider": {"resolveProvider": false, "triggerCharacters": ["."]},
            "signatureHelpProvider": {"triggerCharacters": ["(", ","], "retriggerCharacters": [","]},
            "hoverProvider": true,
            "definitionProvider": true,
            "typeDefinitionProvider": true,
            "codeActionProvider": {
                "codeActionKinds": ["quickfix", "source.organizeImports"],
                "resolveProvider": false
            },
            "documentHighlightProvider": true,
            "referencesProvider": true,
            "renameProvider": {"prepareProvider": true},
            "documentSymbolProvider": true,
            "workspaceSymbolProvider": {"resolveProvider": false},
            "workspace": {"workspaceFolders": {"supported": true, "changeNotifications": true}},
            "positionEncoding": "utf-16"
        },
        "serverInfo": {"name": "jenkins-knowledge", "version": env!("CARGO_PKG_VERSION")}
    }))?;
    run(connection, initialization)?;
    io_threads.join()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::Digest;
    use std::fs;

    static NEXT_PACKAGE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    fn fixture_runtime(profile: &str) -> Runtime {
        fixture_runtime_with_symbols(profile, Vec::new())
    }

    fn fixture_package(profile: &str, extra_symbols: Vec<Value>) -> std::path::PathBuf {
        let package = std::env::temp_dir().join(format!(
            "jenkins-knowledge-lsp-test-{}-{}",
            std::process::id(),
            NEXT_PACKAGE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&package);
        fs::create_dir_all(&package).unwrap();
        let mut catalog: Value = serde_json::from_str(include_str!(
            "../../../tests/fixtures/catalog-valid.json"
        )).unwrap();
        if let Some(source) = catalog["sources"].as_array_mut().unwrap().iter_mut()
            .find(|source| source["id"] == "platform-lib")
        {
            source["url"] = json!("https://github.com/example/jenkins-shared-library");
        }
        catalog["symbols"].as_array_mut().unwrap().extend(extra_symbols);
        let catalog_bytes = serde_json::to_vec(&catalog).unwrap();
        fs::write(package.join("catalog.json"), &catalog_bytes).unwrap();
        let checksum = sha2::Sha256::digest(&catalog_bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        let mut source_revisions = serde_json::Map::new();
        let mut provenance = serde_json::Map::new();
        for source in catalog["sources"].as_array().into_iter().flatten() {
            let Some(id) = source["id"].as_str() else { continue; };
            source_revisions.insert(id.into(), source["revision"].clone());
            provenance.insert(id.into(), json!({
                "name": source["name"],
                "kind": source["kind"],
                "revision": source["revision"],
                "url": source.get("url").cloned().unwrap_or(Value::Null)
            }));
        }
        fs::write(package.join("manifest.json"), json!({
            "packageVersion": "1.0.0",
            "catalogSchemaVersion": "1.0.0",
            "profile": profile,
            "createdAt": "2026-01-01T00:00:00Z",
            "catalog": "catalog.json",
            "sourceRevisions": source_revisions,
            "provenance": provenance,
            "checksums": {"catalog.json": checksum},
            "toolVersions": {},
            "collection": {
                "status": "partial",
                "profile": "standard",
                "startedAt": "2026-01-01T00:00:00Z",
                "completedAt": "2026-01-01T00:00:01Z",
                "sources": [{
                    "id": "controller:ci:pipeline-gdsl",
                    "kind": "pipeline-gdsl",
                    "name": "ci",
                    "surface": "pipeline-gdsl",
                    "status": "unavailable",
                    "errorCode": "http-unavailable"
                }]
            }
        }).to_string()).unwrap();
        package
    }

    fn fixture_runtime_with_symbols(profile: &str, extra_symbols: Vec<Value>) -> Runtime {
        let package = fixture_package(profile, extra_symbols);
        let runtime = Runtime::open(&package).unwrap();
        fs::remove_dir_all(package).unwrap();
        runtime
    }


    fn fixture_runtime_with_shared_source() -> (Runtime, PathBuf) {
        let package = fixture_package("shared-source-profile", vec![
            json!({
                "id":"library:deployApp:typed",
                "name":"deployApp",
                "kind":"method",
                "sourceId":"platform-lib",
                "signature":"deployApp(target, options)",
                "parameters":[{"name":"target","type":"String"},{"name":"options"}],
                "confidence":"verified",
                "provenance":["vars/deployApp.groovy:1"]
            }),
            json!({
                "id":"library:deployApp:overload",
                "name":"deployApp",
                "kind":"method",
                "sourceId":"platform-lib",
                "signature":"deployApp(Map config)",
                "parameters":[{"name":"config","type":"Map"}],
                "confidence":"verified",
                "provenance":["vars/deployApp.groovy:5"]
            }),
            json!({
                "id":"library:releaseApp:global",
                "name":"releaseApp",
                "kind":"global-variable",
                "sourceId":"platform-lib",
                "confidence":"verified",
                "provenance":["vars/releaseApp.groovy:1"]
            }),
            json!({
                "id":"library:releaseApp:call",
                "name":"call",
                "kind":"method",
                "namespace":"releaseApp",
                "sourceId":"platform-lib",
                "signature":"call(String target, options)",
                "parameters":[{"name":"target","type":"String"},{"name":"options"}],
                "confidence":"verified",
                "provenance":["vars/releaseApp.groovy:1"]
            })
        ]);
        let catalog: Value = serde_json::from_slice(&fs::read(package.join("catalog.json")).unwrap()).unwrap();
        let source = catalog["sources"].as_array().unwrap().iter()
            .find(|source| source["id"] == "platform-lib").unwrap();
        let repository = source["url"].as_str().unwrap();
        let revision = source["revision"].as_str().unwrap();
        let relative_path = "vars/deployApp.groovy";
        let package_path = "sources/platform-lib/vars/deployApp.groovy";
        let contents = b"def deployApp(String target, options) { return target }\n";
        let payload = package.join(package_path);
        fs::create_dir_all(payload.parent().unwrap()).unwrap();
        fs::write(&payload, contents).unwrap();
        let digest = sha2::Sha256::digest(contents).iter().map(|byte| format!("{byte:02x}")).collect::<String>();
        let manifest_path = package.join("manifest.json");
        let mut manifest: Value = serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
        manifest["sourceFiles"] = json!([{
            "path":package_path,
            "sourceId":"platform-lib",
            "repository":repository,
            "revision":revision,
            "relativePath":relative_path,
            "size":contents.len(),
            "sha256":digest
        }]);
        manifest["checksums"][package_path] = json!(digest);
        fs::write(&manifest_path, serde_json::to_vec_pretty(&manifest).unwrap()).unwrap();
        (Runtime::open(&package).unwrap(), package)
    }

    #[test]
    fn workspace_symbols_search_all_indexes_and_keep_duplicate_qualified_names_distinct() {
        let mut first = WorkspaceIndex::default();
        let mut second = WorkspaceIndex::default();
        first.update_source("file:///workspace/one/Service.groovy",
            "package app.one\nclass Service { String endpoint; void start() {} }",
            PositionEncoding::Utf16).unwrap();
        second.update_source("file:///workspace/two/Service.groovy",
            "package app.two\nclass Service { String endpoint; void stop() {} }",
            PositionEncoding::Utf16).unwrap();

        let all = groovy_workspace_symbols([&first, &second], "", 200);
        let all = all.as_array().unwrap();
        assert!(all.iter().any(|item| item["name"] == "start"));
        assert!(all.iter().any(|item| item["name"] == "stop"));
        let services = all.iter().filter(|item| item["name"] == "Service").collect::<Vec<_>>();
        assert_eq!(services.len(), 2);
        assert_ne!(services[0]["location"]["uri"], services[1]["location"]["uri"]);
        assert!(services.iter().all(|item| item["detail"].as_str().unwrap().starts_with("app.")));

        let partial = groovy_workspace_symbols([&first, &second], "APP.ONE.SER", 200);
        let partial = partial.as_array().unwrap();
        assert!(!partial.is_empty());
        assert!(partial.iter().any(|item| item["name"] == "Service"));
        assert!(partial.iter().all(|item| {
            item["location"]["uri"] == "file:///workspace/one/Service.groovy"
        }));
        assert!(groovy_workspace_symbols([&first, &second], "not-found", 200).as_array().unwrap().is_empty());
    }

    #[test]
    fn workspace_symbols_follow_incremental_updates_and_result_limits() {
        let mut index = WorkspaceIndex::default();
        let first_uri = "file:///workspace/First.groovy";
        let second_uri = "file:///workspace/Second.groovy";
        index.update_source(first_uri, "class First {}", PositionEncoding::Utf16).unwrap();
        index.update_source(second_uri, "class Second {}", PositionEncoding::Utf16).unwrap();

        assert_eq!(groovy_workspace_symbols([&index], "", 1).as_array().unwrap().len(), 1);
        index.update_source(second_uri, "class Renamed {}", PositionEncoding::Utf16).unwrap();
        assert!(groovy_workspace_symbols([&index], "Second", 10).as_array().unwrap().is_empty());
        assert_eq!(groovy_workspace_symbols([&index], "Renamed", 10).as_array().unwrap().len(), 1);
        index.remove(first_uri);
        let remaining = groovy_workspace_symbols([&index], "", 10);
        assert_eq!(remaining.as_array().unwrap().len(), 1);
        assert_eq!(remaining[0]["name"], "Renamed");
    }

    #[test]
    fn generic_groovy_semantics_drive_completion_hover_definition_and_symbols() {
        let uri = "file:///workspace/Service.groovy";
        let text = "class Service {\n    String endpoint\n    String greet(String target) {\n        def local = 'ok'\n        return target\n    }\n}\n";
        let mut index = WorkspaceIndex::default();
        index.update_source(uri, text, PositionEncoding::Utf16).unwrap();

        let completion = completion_for_document_with_index(
            None, uri, text, 4, 0, &[], &index,
        );
        let labels = completion["items"].as_array().unwrap().iter()
            .filter_map(|item| item["label"].as_str())
            .collect::<HashSet<_>>();
        assert!(labels.contains("endpoint"));
        assert!(labels.contains("greet"));
        assert!(labels.contains("target"));
        assert!(labels.contains("local"));

        let reference_character = text.lines().nth(4).unwrap().find("target").unwrap() + 1;
        let hover_result = groovy_hover(&index, uri, text, 4, reference_character);
        assert!(hover_result["contents"]["value"].as_str().unwrap().contains("Groovy parameter"));

        let definition_result = groovy_definition(&index, uri, text, 4, reference_character);
        assert_eq!(definition_result[0]["uri"], uri);
        let declaration_line = text.lines().nth(2).unwrap();
        let declaration_character = declaration_line.find("target").unwrap() as u64;
        assert_eq!(definition_result[0]["range"]["start"]["line"], 2);
        assert_eq!(definition_result[0]["range"]["start"]["character"], declaration_character);

        let document_symbols = groovy_document_symbols(&index, uri, text);
        let names = document_symbols.as_array().unwrap().iter()
            .filter_map(|item| item["name"].as_str())
            .collect::<HashSet<_>>();
        assert!(names.contains("Service"));
        assert!(names.contains("greet"));
        assert!(names.contains("endpoint"));
    }

    #[test]
    fn closure_completion_uses_explicit_delegate_and_resolution_strategy() {
        let owner_uri = "file:///workspace/Owner.groovy";
        let owner = "class Owner {\n void ownerOnly() {}\n void run() {\n  def action = { delegate = new Delegate(); resolveStrategy = Closure.DELEGATE_FIRST; delegateOnly() }\n }\n}\n";
        let delegate_uri = "file:///workspace/Delegate.groovy";
        let delegate = "class Delegate { void delegateOnly() {} }\n";
        let mut index = WorkspaceIndex::default();
        index.update_source(owner_uri, owner, PositionEncoding::Utf16).unwrap();
        index.update_source(delegate_uri, delegate, PositionEncoding::Utf16).unwrap();

        let line = owner.lines().nth(3).unwrap();
        let member_start = line.find("delegateOnly").unwrap();
        let character = member_start + 5;
        let completion =
            groovy_completion_with_knowledge(&index, owner_uri, owner, 3, character, false);
        let labels = completion["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|item| item["label"].as_str())
            .collect::<HashSet<_>>();
        assert!(labels.contains("delegateOnly"));
        assert!(!labels.contains("ownerOnly"));

        let definition = groovy_definition(
            &index,
            owner_uri,
            owner,
            3,
            member_start + 1,
        );
        assert_eq!(definition[0]["uri"], delegate_uri);
    }

    #[test]
    fn document_highlights_are_symbol_aware_and_distinguish_reads_and_writes() {
        let uri = "file:///workspace/Highlights.groovy";
        let source = "class Demo { def run() { def value = 1; value = value + 1; println value; if (true) { def value = 2; println value }; value } }";
        let mut index = WorkspaceIndex::default();
        index.update_source(uri, source, PositionEncoding::Utf16).unwrap();

        let declaration = source.find("value = 1").unwrap();
        let highlights = groovy_document_highlights(&index, uri, source, 0, declaration + 1);
        let highlights = highlights.as_array().unwrap();
        assert_eq!(highlights.len(), 5);
        assert_eq!(
            highlights.iter().filter(|item| item["kind"] == 3).count(),
            2
        );
        assert_eq!(
            highlights.iter().filter(|item| item["kind"] == 2).count(),
            3
        );
        assert!(highlights.iter().all(|item| {
            item["range"]["start"]["line"] == 0
        }));

        let unresolved = "class Demo { def run() { missing } }";
        index.update_source(uri, unresolved, PositionEncoding::Utf16).unwrap();
        let missing = unresolved.find("missing").unwrap();
        assert!(groovy_document_highlights(&index, uri, unresolved, 0, missing + 1)
            .as_array()
            .unwrap()
            .is_empty());
    }

    #[test]
    fn missing_import_code_action_is_versioned_and_preserves_crlf_aliases_and_comments() {
        let library_uri = "file:///workspace/demo/types/Other.groovy";
        let source_uri = "file:///workspace/demo/app/Use.groovy";
        let mut index = WorkspaceIndex::default();
        index.update_source(
            library_uri,
            "package demo.types\r\nclass Other {}\r\n",
            PositionEncoding::Utf16,
        ).unwrap();
        let source = "package demo.app\r\nimport demo.types.Widget as W\r\n\r\n// keep this comment\r\nclass Use { String label = \"😀\"; Other value }\r\n";
        index.update_source(source_uri, source, PositionEncoding::Utf16).unwrap();

        let diagnostics = groovy_missing_import_diagnostics(&index, source_uri, source);
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0]["code"], "groovy.missing-import");
        let use_line = source.lines().nth(4).unwrap();
        let expected_utf16_column = use_line[..use_line.find("Other").unwrap()].encode_utf16().count();
        assert_eq!(
            diagnostics[0]["range"]["start"]["character"],
            expected_utf16_column as u64
        );
        let actions = groovy_code_actions(
            &index,
            source_uri,
            source,
            Some(12),
            &json!({"context":{"diagnostics":diagnostics}}),
        );
        let actions = actions.as_array().unwrap();
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0]["kind"], "quickfix");
        let document_change = &actions[0]["edit"]["documentChanges"][0];
        assert_eq!(document_change["textDocument"]["version"], 12);
        let edit = &document_change["edits"][0];
        assert_eq!(edit["newText"], "import demo.types.Other\r\n");
        assert_eq!(edit["range"]["start"]["line"], 2);
        assert!(source.contains("import demo.types.Widget as W\r\n"));
        assert!(source.contains("// keep this comment\r\n"));
    }

    #[test]
    fn organize_imports_sorts_only_uncommented_contiguous_blocks_and_preserves_crlf() {
        let uri = "file:///workspace/Imports.groovy";
        let source = "// keep this comment\r\nimport zeta.Zed as Z\r\nimport alpha.Alpha\r\nclass Imports {}\r\n";
        let mut index = WorkspaceIndex::default();
        index.update_source(uri, source, PositionEncoding::Utf16).unwrap();
        let actions = groovy_code_actions(
            &index,
            uri,
            source,
            Some(4),
            &json!({"context":{"diagnostics":[],"only":["source.organizeImports"]}}),
        );
        let actions = actions.as_array().unwrap();
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0]["kind"], "source.organizeImports");
        let edit = &actions[0]["edit"]["documentChanges"][0]["edits"][0];
        assert_eq!(
            edit["newText"],
            "import alpha.Alpha\r\nimport zeta.Zed as Z\r\n"
        );
        assert!(source.starts_with("// keep this comment\r\n"));
    }

    #[test]
    fn missing_import_diagnostics_ignore_duplicate_alias_and_ambiguous_types() {
        let uri = "file:///workspace/Use.groovy";
        let mut index = WorkspaceIndex::default();
        index.update_source(
            "file:///workspace/a/Widget.groovy",
            "package a\nclass Widget {}",
            PositionEncoding::Utf16,
        ).unwrap();
        index.update_source(
            "file:///workspace/b/Widget.groovy",
            "package b\nclass Widget {}",
            PositionEncoding::Utf16,
        ).unwrap();
        let ambiguous = "class Use { Widget value }";
        index.update_source(uri, ambiguous, PositionEncoding::Utf16).unwrap();
        assert!(groovy_missing_import_diagnostics(&index, uri, ambiguous).is_empty());

        index.remove("file:///workspace/b/Widget.groovy");
        index.update_source(uri, "import a.Widget as W\nclass Use { Widget value }", PositionEncoding::Utf16).unwrap();
        assert!(groovy_missing_import_diagnostics(
            &index,
            uri,
            "import a.Widget as W\nclass Use { Widget value }"
        ).is_empty());
    }

    #[test]
    fn completion_offers_workspace_imports_and_adds_missing_import_edits() {
        let helper_uri = "file:///workspace/library/Helper.groovy";
        let helper = "package library\nclass Helper {}\n";
        let app_uri = "file:///workspace/app/App.groovy";
        let app = "package app\nclass App { def run() { def HelloLocal = 1; Hel } }\n";
        let mut index = WorkspaceIndex::default();
        index.update_source(helper_uri, helper, PositionEncoding::Utf16).unwrap();
        index.update_source(app_uri, app, PositionEncoding::Utf16).unwrap();

        let cursor = app.lines().nth(1).unwrap().find("Hel").unwrap() + 3;
        let completion = groovy_completion_with_knowledge(
            &index, app_uri, app, 1, cursor, false,
        );
        let item = completion["items"].as_array().unwrap().iter()
            .find(|item| item["label"] == "Helper").expect("workspace class completion");
        assert_eq!(item["additionalTextEdits"][0]["newText"], "import library.Helper\n");
        assert_eq!(item["additionalTextEdits"][0]["range"]["start"]["line"], 1);
        let local = completion["items"].as_array().unwrap().iter()
            .find(|item| item["label"] == "HelloLocal").expect("local variable completion");
        assert!(local["sortText"].as_str().unwrap().starts_with("0-"));
        assert!(item["sortText"].as_str().unwrap().starts_with("2-"));

        let import_source = "package app\nimport library.He";
        let import_cursor = import_source.lines().nth(1).unwrap().encode_utf16().count();
        let import_completion = groovy_completion_with_knowledge(
            &index, app_uri, import_source, 1, import_cursor, false,
        );
        assert!(import_completion["items"].as_array().unwrap().iter().any(|item| {
            item["label"] == "library.Helper" && item["insertText"] == "library.Helper"
        }));

        let already_imported = "package app\nimport library.Helper\nclass App { def run() { Hel } }\n";
        let already_cursor = already_imported.lines().nth(2).unwrap().find("Hel").unwrap() + 3;
        let existing = groovy_completion_with_knowledge(
            &index, app_uri, already_imported, 2, already_cursor, false,
        );
        let existing_item = existing["items"].as_array().unwrap().iter()
            .find(|item| item["label"] == "Helper").expect("existing import completion");
        assert!(existing_item.get("additionalTextEdits").is_none());
    }

    #[test]
    fn groovy_keyword_completion_respects_code_and_member_access_context() {
        let uri = "file:///workspace/Keywords.groovy";
        let mut index = WorkspaceIndex::default();

        let source = "class App { def run() { ret } }";
        index.update_source(uri, source, PositionEncoding::Utf16).unwrap();
        let cursor = source.find("ret").unwrap() + 3;
        let result = groovy_completion_with_knowledge(&index, uri, source, 0, cursor, false);
        assert!(result["items"].as_array().unwrap().iter().any(|item| {
            item["label"] == "return" && item["kind"] == 14
        }));

        let string_source = "class App { def run() { 'ret' } }";
        let string_cursor = string_source.find("ret").unwrap() + 3;
        let in_string = groovy_completion_with_knowledge(
            &index, uri, string_source, 0, string_cursor, false,
        );
        assert!(!in_string["items"].as_array().unwrap().iter().any(|item| item["label"] == "return"));

        let member_source = "class App { def run() { object.ret } }";
        let member_cursor = member_source.rfind("ret").unwrap() + 3;
        let after_member = groovy_completion_with_knowledge(
            &index, uri, member_source, 0, member_cursor, false,
        );
        assert!(!after_member["items"].as_array().unwrap().iter().any(|item| item["label"] == "return"));
    }

    #[test]
    fn imported_workspace_classes_resolve_to_their_source_file() {
        let mut index = WorkspaceIndex::default();
        let class_uri = "file:///workspace/Foo.groovy";
        let class_text = "package demo\nclass Foo {}\n";
        let usage_uri = "file:///workspace/Bar.groovy";
        let usage_text = "package demo\nimport demo.Foo\nclass Bar { Foo item }\n";
        index.update_source(class_uri, class_text, PositionEncoding::Utf16).unwrap();
        index.update_source(usage_uri, usage_text, PositionEncoding::Utf16).unwrap();

        let type_character = usage_text.lines().nth(2).unwrap().find("Foo").unwrap() + 1;
        let definition = groovy_definition(&index, usage_uri, usage_text, 2, type_character);
        assert_eq!(definition[0]["uri"], class_uri);
        let hover_result = groovy_hover(&index, usage_uri, usage_text, 2, type_character);
        assert!(hover_result["contents"]["value"].as_str().unwrap().contains("Groovy class"));

        let class_character = class_text.lines().nth(1).unwrap().find("Foo").unwrap() + 1;
        let references = groovy_references(&index, class_uri, class_text, 1, class_character, true);
        assert_eq!(references.as_array().unwrap().len(), 3);
        let rename = groovy_rename(&index, class_uri, class_text, 1, class_character, "RenamedFoo");
        let import_and_usage = rename["changes"][usage_uri].as_array().unwrap();
        assert_eq!(import_and_usage.len(), 2);
        assert!(import_and_usage.iter().any(|edit| edit["range"]["start"]["line"] == 1));
        assert!(import_and_usage.iter().any(|edit| edit["range"]["start"]["line"] == 2));
    }

    #[test]
    fn external_groovy_members_support_hover_definition_and_references() {
        let client_uri = "file:///workspace/Client.groovy";
        let client_text =
            "package demo\nclass Client { String call(String value) { value } }\n";
        let consumer_uri = "file:///workspace/Consumer.groovy";
        let consumer_text = "package demo\nclass Consumer { Client client; def run() { client.call('x') } }\n";
        let mut index = WorkspaceIndex::default();
        index
            .update_source(client_uri, client_text, PositionEncoding::Utf16)
            .unwrap();
        index
            .update_source(consumer_uri, consumer_text, PositionEncoding::Utf16)
            .unwrap();

        let call_character = consumer_text.lines().nth(1).unwrap().find("call").unwrap() + 1;
        let hover = groovy_hover(&index, consumer_uri, consumer_text, 1, call_character);
        assert!(hover["contents"]["value"].as_str().unwrap().contains("Groovy method"));
        let definition =
            groovy_definition(&index, consumer_uri, consumer_text, 1, call_character);
        assert_eq!(definition[0]["uri"], client_uri);
        assert_eq!(definition[0]["range"]["start"]["line"], 1);

        let declaration_character = client_text.lines().nth(1).unwrap().find("call").unwrap() + 1;
        let references = groovy_references(
            &index,
            client_uri,
            client_text,
            1,
            declaration_character,
            true,
        );
        assert_eq!(references.as_array().unwrap().len(), 2);
        assert!(references
            .as_array()
            .unwrap()
            .iter()
            .any(|location| location["uri"] == consumer_uri));

        let completion_uri = "file:///workspace/CompletionConsumer.groovy";
        let completion_text =
            "package demo\nclass CompletionConsumer { Client client; def run() { client.ca } }\n";
        index
            .update_source(completion_uri, completion_text, PositionEncoding::Utf16)
            .unwrap();
        let completion_character =
            completion_text.lines().nth(1).unwrap().find("ca").unwrap() + 2;
        let completion = groovy_completion(
            &index,
            completion_uri,
            completion_text,
            1,
            completion_character,
        );
        assert!(completion["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["label"] == "call"));
    }

    #[test]
    fn gdk_extensions_support_hover_definition_references_completion_and_signature_help() {
        let uri = "file:///workspace/GdkConsumer.groovy";
        let text = "List<String> names = []\ndef matches = names.findAll { it }\ndef value = 'abc'\ndef reversed = value.reverse()\n";
        let mut index = WorkspaceIndex::default();
        index.update_source(uri, text, PositionEncoding::Utf16).unwrap();

        let find_all_character = text.lines().nth(1).unwrap().find("findAll").unwrap() + 2;
        let hover = groovy_hover(&index, uri, text, 1, find_all_character);
        assert!(hover["contents"]["value"].as_str().unwrap().contains("Groovy GDK extension method"));
        let definition = groovy_definition(&index, uri, text, 1, find_all_character);
        assert!(definition[0]["uri"].as_str().unwrap().contains("DefaultGroovyMethods.java"));

        let references = groovy_references(
            &index,
            uri,
            text,
            1,
            find_all_character,
            true,
        );
        assert_eq!(references.as_array().unwrap().len(), 2);

        let completion_text = "def value = 'abc'\nvalue.re\n";
        let completion_uri = "file:///workspace/GdkCompletion.groovy";
        index.update_source(completion_uri, completion_text, PositionEncoding::Utf16).unwrap();
        let completion_character = completion_text.lines().nth(1).unwrap().len();
        let completion = groovy_completion(
            &index,
            completion_uri,
            completion_text,
            1,
            completion_character,
        );
        assert!(completion["items"].as_array().unwrap().iter().any(|item| item["label"] == "reverse"));

        let call_text = "File file = new File('example.txt')\nfile.getText('UTF-8')\n";
        let signature = groovy_signature_help(
            &index,
            call_text,
            1,
            call_text.lines().nth(1).unwrap().find(')').unwrap(),
        );
        assert!(signature["signatures"].as_array().unwrap().iter().any(|item| {
            item["documentation"]["value"].as_str().unwrap().contains("Groovy GDK extension method")
        }));
    }

    #[test]
    fn trait_members_support_workspace_navigation_references_rename_and_signature_help() {
        let uri = "file:///workspace/Traits.groovy";
        let text = "trait Named { String greet(String who) { who }; String name }\nclass Person implements Named {}\ndef person = new Person()\nperson.greet('Ada')\nperson.name\n";
        let mut index = WorkspaceIndex::default();
        index.update_source(uri, text, PositionEncoding::Utf16).unwrap();

        let greet_character = text.lines().nth(3).unwrap().find("greet").unwrap() + 2;
        let hover = groovy_hover(&index, uri, text, 3, greet_character);
        assert!(hover["contents"]["value"].as_str().unwrap().contains("Groovy method"));
        assert!(hover["contents"]["value"].as_str().unwrap().contains("Named"));

        let definition = groovy_definition(&index, uri, text, 3, greet_character);
        assert_eq!(definition[0]["uri"], uri);
        assert_eq!(definition[0]["range"]["start"]["line"], 0);

        let references = groovy_references(&index, uri, text, 3, greet_character, true);
        assert_eq!(references.as_array().unwrap().len(), 2);

        let prepare = groovy_prepare_rename(&index, uri, text, 3, greet_character);
        assert_eq!(prepare["placeholder"], "greet");
        let rename = groovy_rename(&index, uri, text, 3, greet_character, "welcome");
        assert_eq!(rename["changes"][uri].as_array().unwrap().len(), 2);
        assert!(rename["changes"][uri].as_array().unwrap().iter().all(|edit| edit["newText"] == "welcome"));

        let completion_text = text.to_owned() + "person.gr\n";
        let completion = groovy_completion(
            &index,
            uri,
            &completion_text,
            5,
            completion_text.lines().nth(5).unwrap().len(),
        );
        assert!(completion["items"].as_array().unwrap().iter().any(|item| item["label"] == "greet"));

        let signature = groovy_signature_help(
            &index,
            text,
            3,
            text.lines().nth(3).unwrap().len() - 1,
        );
        assert!(signature["signatures"].as_array().unwrap().iter().any(|item| {
            item["documentation"]["value"].as_str().unwrap().contains("Groovy member declared in")
        }));
    }

    #[test]
    fn exposes_collection_completeness_without_changing_symbol_confidence() {
        let runtime = fixture_runtime("fixture");
        let collection = collection_outcome(Some(&runtime));
        assert_eq!(collection["status"], "partial");
        assert_eq!(collection["sources"][0]["status"], "unavailable");
        assert_eq!(runtime.get("sh").unwrap()["confidence"], "verified");
        assert_eq!(collection_outcome(None)["status"], "unknown");
    }

    #[test]
    fn finds_identifier_at_cursor_using_utf16_columns() {
        assert_eq!(word_at("écho deployApp()", 0, 10).as_deref(), Some("deployApp"));
    }

    #[test]
    fn ignores_punctuation_and_empty_lines() {
        assert_eq!(word_at("sh 'hello world'", 0, 2).as_deref(), Some("sh"));
        assert_eq!(word_at("sh 'hello world'", 0, 3), None);
        assert_eq!(word_at("first\nsecond", 1, 3).as_deref(), Some("second"));
    }


    #[test]
    fn call_context_tracks_nested_arguments_and_ignores_commas_in_strings() {
        let text = "deployApp('a,b', helper(1, 2), ";
        assert_eq!(call_context(text, 0, text.encode_utf16().count()), Some(("deployApp".into(), 2)));
        let text = "deployApp('a,b'";
        assert_eq!(call_context(text, 0, text.encode_utf16().count()), Some(("deployApp".into(), 0)));
        assert_eq!(call_context("def value = 'deployApp('", 0, 23), None);
    }

    #[test]
    fn signature_help_returns_typed_untyped_and_overloaded_library_signatures() {
        let (runtime, package) = fixture_runtime_with_shared_source();
        let text = "deployApp('production', ";
        let result = signature_help(Some(&runtime), text, 0, text.encode_utf16().count(), true);
        let signatures = result["signatures"].as_array().unwrap();
        assert_eq!(signatures.len(), 2);
        assert_eq!(result["activeParameter"], 1);
        assert_eq!(result["activeSignature"], 1);
        let typed = signatures.iter().find(|signature| signature["label"].as_str().unwrap().contains("String target")).unwrap();
        assert_eq!(typed["parameters"][0]["label"], "String target");
        assert_eq!(typed["parameters"][1]["label"], "options");
        let overloaded = signatures.iter().find(|signature| signature["label"] == "deployApp(Map config)").unwrap();
        assert_eq!(overloaded["parameters"][0]["label"], "Map config");
        let global_text = "releaseApp('production', ";
        let global = signature_help(Some(&runtime), global_text, 0, global_text.encode_utf16().count(), true);
        assert_eq!(global["signatures"][0]["label"], "releaseApp(String target, options)");
        assert_eq!(global["activeParameter"], 1);
        assert!(signature_help(Some(&runtime), "unknownFunction(", 0, 16, true).is_null());
        fs::remove_dir_all(package).unwrap();
    }

    #[test]
    fn signature_help_marks_inferred_types_and_keeps_unknown_parameter_names() {
        let runtime = fixture_runtime_with_symbols("signature-evidence", vec![
            json!({
                "id":"plugin:inferredCall",
                "name":"inferredCall",
                "kind":"method",
                "sourceId":"workflow-basic-steps",
                "signature":"inferredCall(value)",
                "parameters":[{"name":"value","type":"String"}],
                "confidence":"inferred",
                "fieldEvidence":{"parameters":"inferred"},
                "provenance":["inferred fixture"]
            }),
            json!({
                "id":"plugin:unknownCall",
                "name":"unknownCall",
                "kind":"method",
                "sourceId":"workflow-basic-steps",
                "parameters":[{"name":"first"},{"name":"second"}],
                "confidence":"unknown",
                "provenance":["unknown fixture"]
            })
        ]);
        let inferred = signature_help(Some(&runtime), "inferredCall(", 0, 13, false);
        assert_eq!(inferred["signatures"][0]["label"], "inferredCall(String value)");
        assert!(inferred["signatures"][0]["parameters"][0]["documentation"].as_str().unwrap().contains("inferred"));
        let unknown = signature_help(Some(&runtime), "unknownCall(", 0, 12, false);
        assert_eq!(unknown["signatures"][0]["label"], "unknownCall(first, second)");
        assert_eq!(unknown["signatures"][0]["parameters"][0]["label"], "first");
    }

    #[test]
    fn shared_library_groovy_documents_require_matching_repository_and_manifest_path() {
        let (runtime, package) = fixture_runtime_with_shared_source();
        let workspace = std::env::temp_dir().join(format!(
            "jenkins-lsp-shared-source-{}",
            NEXT_PACKAGE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        fs::create_dir_all(&workspace).unwrap();
        let git_config = workspace.as_path().join(".git/config");
        fs::create_dir_all(git_config.parent().unwrap()).unwrap();
        fs::write(&git_config, "[remote \"origin\"]\n    url = https://github.com/example/jenkins-shared-library.git\n").unwrap();
        let library_file = workspace.as_path().join("vars/deployApp.groovy");
        fs::create_dir_all(library_file.parent().unwrap()).unwrap();
        fs::write(&library_file, "def deployApp() {}\n").unwrap();
        let uri = format!("file://{}", library_file.to_string_lossy());
        assert!(is_shared_library_document(Some(&runtime), &uri, Some(workspace.as_path())));
        assert!(is_shared_library_document(Some(&runtime), &uri, Some(library_file.parent().unwrap())));
        let completion = completion_for_document(Some(&runtime), &uri, "dep", 0, 3, Some(workspace.as_path()));
        assert!(completion["items"].as_array().unwrap().iter().any(|item| item["label"] == "deployApp"));
        let hover_result = hover(Some(&runtime), Some("deployApp".into()));
        assert!(hover_result["contents"]["value"].as_str().unwrap().contains("deployApp"));
        let definitions = definition(Some(&runtime), Some("deployApp".into()));
        assert!(definitions.as_array().unwrap().iter().any(|location| location["uri"].as_str().unwrap().contains("vars/deployApp.groovy")));

        let unrelated = workspace.as_path().join("src/Other.groovy");
        fs::create_dir_all(unrelated.parent().unwrap()).unwrap();
        fs::write(&unrelated, "class Other {}\n").unwrap();
        let unrelated_uri = format!("file://{}", unrelated.to_string_lossy());
        assert!(!is_shared_library_document(Some(&runtime), &unrelated_uri, Some(workspace.as_path())));
        assert!(completion_for_document(Some(&runtime), &unrelated_uri, "dep", 0, 3, Some(workspace.as_path()))["items"].as_array().unwrap().is_empty());

        fs::write(&git_config, "[remote \"origin\"]\n    url = https://github.com/other/unrelated.git\n").unwrap();
        assert!(!is_shared_library_document(Some(&runtime), &uri, Some(workspace.as_path())));
        fs::remove_dir_all(package).unwrap();
        fs::remove_dir_all(workspace).unwrap();
    }

    fn context_at_end(text: &str) -> (String, Vec<String>, Vec<String>) {
        let line = text.lines().count().saturating_sub(1);
        let character = text.lines().last().unwrap_or_default().encode_utf16().count();
        completion_context(text, line, character)
    }

    #[test]
    fn nested_closures_do_not_close_their_declarative_parent_context() {
        let source = "pipeline {\n stages {\n stage('build') {\n steps {\n script {\n sh 'inside'\n }\n sh";
        let (_, contexts, kinds) = context_at_end(source);
        assert!(contexts.iter().any(|context| context == "pipeline"));
        assert!(contexts.iter().any(|context| context == "stages"));
        assert!(contexts.iter().any(|context| context == "stage"));
        assert!(contexts.iter().any(|context| context == "steps"));
        assert!(!contexts.iter().any(|context| context == "script"));
        assert_eq!(kinds, vec!["step", "global-variable"]);
    }

    #[test]
    fn ignores_block_like_text_in_comments_and_quoted_strings() {
        let source = r#"pipeline {
    // script { steps {
    /* post { stage('fake') { } } */
    stages {
        stage('real') {
            steps {
                def single = 'script { }'
                def double = "post { }"
                def tripleSingle = '''agent { }'''
                def tripleDouble = """environment { }"""
                sh
"#;
        let (_, contexts, _) = context_at_end(source);
        for expected in ["pipeline", "stages", "stage", "steps"] {
            assert!(contexts.iter().any(|context| context == expected), "{contexts:?}");
        }
        for ignored in ["script", "post", "agent", "environment"] {
            assert!(!contexts.iter().any(|context| context == ignored), "{contexts:?}");
        }
    }

    #[test]
    fn escaped_quotes_do_not_end_strings_early() {
        let source = r#"pipeline {
    def double = "steps { \" stage { }"
    def single = 'script { \' post { }'
    steps {
        sh
"#;
        let (_, contexts, _) = context_at_end(source);
        assert!(contexts.iter().any(|context| context == "steps"));
        assert!(!contexts.iter().any(|context| context == "stage"));
        assert!(!contexts.iter().any(|context| context == "script"));
        assert!(!contexts.iter().any(|context| context == "post"));
    }

    #[test]
    fn incomplete_blocks_and_unbalanced_closers_are_handled_safely() {
        let source = "pipeline {\n stages {\n stage('unfinished') {\n steps {\n sh";
        let (_, contexts, kinds) = context_at_end(source);
        assert!(contexts.iter().any(|context| context == "steps"));
        assert_eq!(kinds, vec!["step", "global-variable"]);

        let (_, contexts, _) = context_at_end("}}}} pipeline {");
        assert!(contexts.iter().any(|context| context == "pipeline"));
    }

    #[test]
    fn nested_declarative_contexts_unwind_one_block_at_a_time() {
        let pipeline = "pipeline {\n stages {\n stage('build') {\n steps {\n sh";
        assert_eq!(
            scan_block_contexts(pipeline).unwrap(),
            vec!["pipeline", "stages", "stage", "steps"]
        );
        assert_eq!(
            scan_block_contexts(&format!("{pipeline}\n }}")).unwrap(),
            vec!["pipeline", "stages", "stage"]
        );
        assert_eq!(
            scan_block_contexts(&format!("{pipeline}\n }}\n }}")).unwrap(),
            vec!["pipeline", "stages"]
        );
        assert_eq!(
            scan_block_contexts(&format!("{pipeline}\n }}\n }}\n }}")).unwrap(),
            vec!["pipeline"]
        );
        assert!(scan_block_contexts(&format!("{pipeline}\n }}\n }}\n }}\n }}"))
            .unwrap().is_empty());
    }

    #[test]
    fn context_scan_is_bounded_for_very_large_documents() {
        let source = format!("{}pipeline {{", " ".repeat(MAX_CONTEXT_SCAN_BYTES));
        assert!(scan_block_contexts(&source).is_none());
    }

    #[test]
    fn ignores_directive_text_and_braces_in_slashy_and_dollar_slashy_strings() {
        let source = r#"pipeline {
    stages {
        stage('real') {
            steps {
                def slashy = /script { } stage('fake') { } \/ and \/\/ text/
                def dollar = $/post { } pipeline { } escaped $/ slash and $$ sign /$
                def interpolated = "value @@INTERP@@ [script: { steps { } }] }"
                sh
"#.replace("@@INTERP@@", "\u{24}\u{7b}");
        let (_, contexts, _) = context_at_end(&source);
        for expected in ["pipeline", "stages", "stage", "steps"] {
            assert!(contexts.iter().any(|context| context == expected), "{contexts:?}");
        }
        for ignored in ["script", "post"] {
            assert!(!contexts.iter().any(|context| context == ignored), "{contexts:?}");
        }
    }

    #[test]
    fn map_list_literals_and_method_calls_do_not_open_declarative_contexts() {
        let source = r#"pipeline {
    stages {
        stage('real') {
            steps {
                def map = [stage: { script { } }, nested: [post: { }]]
                def list = [{ agent { } }, [steps: { }]]
                def value = helper(stage: [script: { }])
                helper.stage()
                def result = stage('not a block')
                sh
"#;
        let (_, contexts, _) = context_at_end(source);
        for expected in ["pipeline", "stages", "stage", "steps"] {
            assert!(contexts.iter().any(|context| context == expected), "{contexts:?}");
        }
        for ignored in ["script", "post", "agent"] {
            assert!(!contexts.iter().any(|context| context == ignored), "{contexts:?}");
        }
    }

    #[test]
    fn ordinary_closures_and_script_bodies_do_not_create_declarative_contexts() {
        let source = r#"pipeline {
    stages {
        stage('real') {
            steps {
                def closure = {
                    stage { script { } }
                }
                script {
                    stage { steps { } }
                }
                sh
"#;
        let (_, contexts, _) = context_at_end(source);
        for expected in ["pipeline", "stages", "stage", "steps"] {
            assert!(contexts.iter().any(|context| context == expected), "{contexts:?}");
        }
        assert!(!contexts.iter().any(|context| context == "script"), "{contexts:?}");
    }

    #[test]
    fn nested_completion_keeps_step_symbols_and_excludes_declarative_directives() {
        let runtime = fixture_runtime("fixture");
        let source = "pipeline {\n stages {\n stage('build') {\n steps {\n script {\n sh 'inside'\n }\n sh";
        let result = completion(Some(&runtime), source, 7, 2);
        let labels: Vec<_> = result["items"].as_array().unwrap().iter()
            .filter_map(|item| item["label"].as_str()).collect();
        assert!(labels.contains(&"sh"));
        assert!(!labels.contains(&"agent"));
    }

    #[test]
    fn supported_symbols_include_steps_globals_and_selected_types() {
        assert!(supported_symbol(&json!({"kind":"step"})));
        assert!(supported_symbol(&json!({"kind":"global-variable","source":{"kind":"jenkins-controller"}})));
        assert!(supported_symbol(&json!({"kind":"class","source":{"kind":"plugin"}})));
        assert!(supported_symbol(&json!({"kind":"class","source":{"kind":"jenkins-controller"}})));
        assert!(supported_symbol(&json!({"kind":"method","source":{"kind":"shared-library"}})));
        assert!(!supported_symbol(&json!({"kind":"directive","source":{"kind":"jenkins"}})));
    }

    #[test]
    fn completion_is_restricted_to_jenkinsfile_documents() {
        let runtime = fixture_runtime("fixture");
        let jenkinsfile = completion_for_document(
            Some(&runtime),
            "file:///workspace/Jenkinsfile",
            "node {\n  de",
            1,
            4,
            None,
        );
        assert!(jenkinsfile["items"].as_array().unwrap().iter()
            .any(|item| item["label"] == "deployApp"));

        let groovy = completion_for_document(
            Some(&runtime),
            "file:///workspace/ordinary.groovy",
            "node {\n  de",
            1,
            4,
            None,
        );
        let groovy_labels = groovy["items"].as_array().unwrap().iter()
            .filter_map(|item| item["label"].as_str()).collect::<HashSet<_>>();
        assert!(groovy_labels.contains("def"));
        assert!(groovy_labels.contains("default"));
        assert!(!groovy_labels.contains("deployApp"));
        assert!(!groovy_labels.contains("agent"));
    }

    #[test]
    fn completion_and_hover_use_the_selected_catalog() {
        let runtime = fixture_runtime("fixture");
        let items = completion(Some(&runtime), "", 0, 0);
        let labels: Vec<_> = items["items"].as_array().unwrap().iter()
            .filter_map(|item| item["label"].as_str()).collect();
        assert!(labels.contains(&"sh"));
        assert!(labels.contains(&"deployApp"));
        assert!(!labels.contains(&"agent"));

        let details = hover(Some(&runtime), Some("sh".into()));
        let value = details["contents"]["value"].as_str().unwrap();
        assert!(value.contains("sh(Map args)"));
        assert!(value.contains("Runs a shell command."));
        assert!(value.contains("Jenkins fixture"));
        assert!(value.contains("verified"));
        assert!(value.contains("fixture"));
    }
    #[test]
    fn completion_uses_prefix_and_declarative_or_scripted_context() {
        let runtime = fixture_runtime("fixture");
        let declarative = completion(Some(&runtime), "pipeline {\n  agent ", 1, 8);
        let declarative_labels: Vec<_> = declarative["items"].as_array().unwrap().iter()
            .filter_map(|item| item["label"].as_str()).collect();
        assert!(declarative_labels.contains(&"agent"));

        let scripted = completion(Some(&runtime), "node {\n  sh", 1, 4);
        let scripted_labels: Vec<_> = scripted["items"].as_array().unwrap().iter()
            .filter_map(|item| item["label"].as_str()).collect();
        assert!(scripted_labels.contains(&"sh"));
        assert!(!scripted_labels.contains(&"agent"));
        assert!(scripted_labels.iter().all(|label| label.starts_with("sh")));
    }

    #[test]
    fn completion_finds_prefix_matches_beyond_the_old_global_first_hundred() {
        let mut extra = Vec::new();
        for index in 0..120 {
            extra.push(json!({
                "id": format!("library:aaa-{index:03}"),
                "name": format!("aaa-{index:03}"),
                "kind": "global-variable",
                "sourceId": "platform-lib",
                "contexts": ["pipeline"],
                "confidence": "verified",
                "provenance": ["test"]
            }));
        }
        extra.push(json!({
            "id": "library:zzTarget",
            "name": "zzTarget",
            "kind": "global-variable",
            "sourceId": "platform-lib",
            "contexts": ["pipeline"],
            "confidence": "verified",
            "provenance": ["test"]
        }));
        let runtime = fixture_runtime_with_symbols("fixture", extra);
        let result = completion(Some(&runtime), "node {\n  zz", 1, 4);
        let labels: Vec<_> = result["items"].as_array().unwrap().iter()
            .filter_map(|item| item["label"].as_str()).collect();
        assert!(labels.contains(&"zzTarget"));
        assert_eq!(labels.len(), 1);
        assert_eq!(result["isIncomplete"], false);
    }



    #[test]
    fn lsp_search_options_preserve_controller_context_and_source_filters() {
        let runtime = fixture_runtime("fixture");
        let options = search_options(&json!({
            "controller":"jenkins-ci",
            "sourceKind":"jenkins-controller",
            "context":"steps"
        }), 50);
        let page = runtime.search_page(&options, 0).unwrap();
        assert_eq!(page.total, 1);
        assert_eq!(page.results[0]["name"], "sh");
    }


    #[test]
    fn lsp_read_only_detail_and_list_requests_share_runtime_metadata() {
        let runtime = fixture_runtime("fixture");
        let detail = dispatch_knowledge_request(&runtime, "jenkinsKnowledge/get", &json!({"nameOrId":"sh"})).unwrap();
        assert_eq!(detail["confidence"], "verified");
        assert_eq!(detail["executionConstraintsSummary"]["pluginAvailability"]["status"], "available");

        let list = dispatch_knowledge_request(&runtime, "jenkinsKnowledge/list", &json!({
            "sourceKind":"shared-library", "limit":1, "offset":0
        })).unwrap();
        assert_eq!(list["total"], 1);
        assert_eq!(list["results"][0]["name"], "deployApp");
        assert_eq!(list["results"][0]["source"]["manifestProvenance"]["kind"], "shared-library");

        let controller = dispatch_knowledge_request(&runtime, "jenkinsKnowledge/controller", &json!({})).unwrap();
        let plugins = dispatch_knowledge_request(&runtime, "jenkinsKnowledge/plugins", &json!({})).unwrap();
        let sources = dispatch_knowledge_request(&runtime, "jenkinsKnowledge/sources", &json!({})).unwrap();
        assert_eq!(controller["controller"]["identity"]["id"], "jenkins-ci");
        assert_eq!(plugins["status"], "partial");
        assert!(sources["sources"].as_array().unwrap().iter().any(|source| source["kind"] == "shared-library"));
    }


    #[test]
    fn completion_includes_controller_gdsl_steps_without_context_metadata() {
        let runtime = fixture_runtime_with_symbols("completion-profile", vec![json!({
            "id":"controller:controllerGdslStep:step",
            "name":"controllerGdslStep",
            "kind":"step",
            "sourceId":"controller",
            "signature":"controllerGdslStep()",
            "description":"A step observed from the Jenkins Pipeline GDSL endpoint.",
            "confidence":"verified",
            "provenance":["GET /pipeline-syntax/gdsl"]
        })]);

        let result = completion(Some(&runtime), r#"node {
  controllerGdslStep"#, 1, 20);
        assert!(result["items"].as_array().unwrap().iter()
            .any(|item| item["label"] == "controllerGdslStep"));
    }

    #[test]
    fn completion_includes_controller_globals_and_selected_plugin_types() {
        let runtime = fixture_runtime_with_symbols("completion-profile", vec![
            json!({
                "id":"plugin:jenkinsGlobal:global-variable",
                "name":"jenkinsGlobal",
                "kind":"global-variable",
                "namespace":"org.jenkinsci.plugins.workflow",
                "sourceId":"workflow-basic-steps",
                "signature":"jenkinsGlobal",
                "description":"A plugin-provided Pipeline global.",
                "confidence":"verified",
                "contexts":["pipeline","scripted"],
                "provenance":["plugin:workflow-basic-steps"]
            }),
            json!({
                "id":"plugin:PluginType:class",
                "name":"PluginType",
                "kind":"class",
                "namespace":"org.jenkinsci.plugins.workflow",
                "sourceId":"workflow-basic-steps",
                "signature":"org.jenkinsci.plugins.workflow.PluginType",
                "description":"A selected Jenkins plugin API type.",
                "confidence":"verified",
                "contexts":["pipeline","scripted"],
                "provenance":["plugin:workflow-basic-steps"],
                "typeStatus":"available"
            }),
            json!({
                "id":"controller:ControllerType:class",
                "name":"ControllerType",
                "kind":"class",
                "namespace":"hudson.model",
                "sourceId":"controller",
                "signature":"hudson.model.ControllerType",
                "description":"A type observed on the selected Jenkins controller.",
                "confidence":"verified",
                "contexts":["pipeline","scripted"],
                "provenance":["controller:runtime-snapshot"],
                "typeStatus":"available"
            }),
            json!({
                "id":"plugin:PluginType:run",
                "name":"run",
                "kind":"method",
                "namespace":"org.jenkinsci.plugins.workflow",
                "sourceId":"workflow-basic-steps",
                "signature":"run()",
                "declaringClass":"org.jenkinsci.plugins.workflow.PluginType",
                "description":"Runs the plugin type operation.",
                "confidence":"verified",
                "contexts":["pipeline","scripted"],
                "provenance":["plugin:workflow-basic-steps"]
            })
        ]);
        let global_result = completion(Some(&runtime), "node {\n  jenkinsG", 1, 10);
        let global_labels = global_result["items"].as_array().unwrap().iter()
            .filter_map(|item| item["label"].as_str()).collect::<Vec<_>>();
        assert!(global_labels.contains(&"jenkinsGlobal"));
        let type_result = completion(Some(&runtime), "node {\n  PluginT", 1, 9);
        let type_labels = type_result["items"].as_array().unwrap().iter()
            .filter_map(|item| item["label"].as_str()).collect::<Vec<_>>();
        assert!(type_labels.contains(&"PluginType"));
        let controller_result = completion(Some(&runtime), "node {\n  ControllerT", 1, 13);
        assert!(controller_result["items"].as_array().unwrap().iter().any(|item| item["label"] == "ControllerType"));
        let type_hover = hover(Some(&runtime), Some("PluginType".into()));
        assert!(type_hover["contents"]["value"].as_str().unwrap().contains("Members (available)"));
        assert!(type_hover["contents"]["value"].as_str().unwrap().contains("run()"));
    }

    #[test]
    fn scripted_and_declarative_jenkinsfile_fixtures_keep_context_scopes_distinct() {
        let runtime = fixture_runtime("fixture");
        let scripted = include_str!("../../../tests/fixtures/jenkinsfiles/scripted.Jenkinsfile");
        let step_line = scripted.lines().position(|line| line.contains("sh 'make'")).unwrap();
        let step_column = scripted.lines().nth(step_line).unwrap().find("sh").unwrap() + 2;
        let step_items = completion(Some(&runtime), scripted, step_line, step_column);
        assert!(step_items["items"].as_array().unwrap().iter().any(|item| item["label"] == "sh"));
        let library_line = scripted.lines().position(|line| line.contains("deployApp()")).unwrap();
        let library_column = scripted.lines().nth(library_line).unwrap().find("deployApp").unwrap() + "deployApp".len();
        let library_items = completion(Some(&runtime), scripted, library_line, library_column);
        assert!(library_items["items"].as_array().unwrap().iter().any(|item| item["label"] == "deployApp"));

        let declarative = include_str!("../../../tests/fixtures/jenkinsfiles/declarative.Jenkinsfile");
        let agent_line = declarative.lines().position(|line| line.trim_start().starts_with("agent")).unwrap();
        let agent_column = declarative.lines().nth(agent_line).unwrap().find("agent").unwrap() + "agent".len();
        let agent_items = completion(Some(&runtime), declarative, agent_line, agent_column);
        let agent_labels = agent_items["items"].as_array().unwrap().iter().filter_map(|item| item["label"].as_str()).collect::<Vec<_>>();
        assert!(agent_labels.contains(&"agent"));
        assert!(!agent_labels.contains(&"sh"));
        let steps_line = declarative.lines().position(|line| line.contains("sh 'make'")).unwrap();
        let steps_column = declarative.lines().nth(steps_line).unwrap().find("sh").unwrap() + 2;
        let steps_items = completion(Some(&runtime), declarative, steps_line, steps_column);
        let labels = steps_items["items"].as_array().unwrap().iter().filter_map(|item| item["label"].as_str()).collect::<Vec<_>>();
        assert!(labels.contains(&"sh"));
        assert!(!labels.contains(&"agent"));
    }

    #[test]
    fn hover_reports_overloads_parameters_plugin_source_constraints_and_provenance() {
        let runtime = fixture_runtime_with_symbols("hover-profile", vec![
            json!({
                "id":"plugin:helper:string",
                "name":"helper",
                "kind":"method",
                "namespace":"org.jenkinsci.plugins.workflow",
                "sourceId":"workflow-basic-steps",
                "signature":"helper(String text)",
                "description":"Formats a text value.",
                "parameters":[{"name":"text","type":"java.lang.String","description":"Text to format."}],
                "returnType":"java.lang.String",
                "confidence":"verified",
                "contexts":["pipeline","scripted"],
                "provenance":["plugin:workflow-basic-steps"],
                "availability":{"status":"available","pluginSourceIds":["workflow-basic-steps"]},
                "executionConstraints":{"cps":"compatible","sandbox":"approved","contexts":["pipeline","scripted"],"pluginDependencies":["workflow-basic-steps"]}
            }),
            json!({
                "id":"plugin:helper:map",
                "name":"helper",
                "kind":"method",
                "namespace":"org.jenkinsci.plugins.workflow",
                "sourceId":"workflow-basic-steps",
                "signature":"helper(Map args)",
                "description":"Formats a map value.",
                "parameters":[{"name":"args","type":"java.util.Map","description":"Arguments to format."}],
                "returnType":"java.lang.String",
                "confidence":"verified",
                "contexts":["pipeline","scripted"],
                "provenance":["plugin:workflow-basic-steps"],
                "availability":{"status":"available","pluginSourceIds":["workflow-basic-steps"]},
                "executionConstraints":{"cps":"compatible","sandbox":"approved","contexts":["pipeline","scripted"],"pluginDependencies":["workflow-basic-steps"]}
            })
        ]);
        let result = hover(Some(&runtime), Some("helper".into()));
        let markdown = result["contents"]["value"].as_str().unwrap();
        assert!(markdown.contains("helper(String text)"));
        assert!(markdown.contains("helper(Map args)"));
        assert!(markdown.contains("Text to format."));
        assert!(markdown.contains("workflow-basic-steps"));
        assert!(markdown.contains("2.27"));
        assert!(markdown.contains("CPS:** compatible"));
        assert!(markdown.contains("Sandbox:** approved"));
        assert!(markdown.contains("Confidence:** verified"));
        assert!(markdown.contains("Profile:** hover-profile"));
    }

    #[test]
    fn catalog_language_features_are_limited_to_jenkinsfile_documents() {
        assert!(is_jenkinsfile_uri("file:///workspace/Jenkinsfile"));
        assert!(is_jenkinsfile_uri("file:///workspace/Jenkinsfile.groovy"));
        assert!(is_jenkinsfile_uri("file:///workspace/ci.jenkinsfile"));
        assert!(!is_jenkinsfile_uri("file:///workspace/vars/build.groovy"));
        assert!(!is_jenkinsfile_uri("file:///workspace/src/Library.groovy"));
    }

    #[test]
    fn diagnostics_require_verified_explicit_evidence_and_skip_comments_strings_and_unknowns() {
        let runtime = fixture_runtime_with_symbols("diagnostic-profile", vec![
            json!({
                "id":"plugin:invalidDirective:declarative-directive",
                "name":"invalidDirective","kind":"declarative-directive","namespace":"org.jenkinsci.plugins.workflow",
                "sourceId":"workflow-basic-steps","signature":"invalidDirective","description":"A directive valid only at pipeline level.",
                "confidence":"verified","contexts":["pipeline"],"fieldEvidence":{"contexts":"verified"},"provenance":["plugin:workflow-basic-steps"],
                "evidence":[{"sourceId":"workflow-basic-steps","kind":"controller-observed","confidence":"verified","retrievedAt":"2026-01-01T00:00:00Z","revision":"2.27"}]
            }),
            json!({
                "id":"plugin:unavailableStep:step",
                "name":"unavailableStep","kind":"step","namespace":"org.jenkinsci.plugins.workflow",
                "sourceId":"workflow-basic-steps","signature":"unavailableStep()","description":"Unavailable plugin step.",
                "confidence":"verified","contexts":["pipeline","steps"],"fieldEvidence":{"availability":"verified"},"provenance":["plugin:workflow-basic-steps"],
                "evidence":[{"sourceId":"workflow-basic-steps","kind":"controller-observed","confidence":"verified","retrievedAt":"2026-01-01T00:00:00Z","revision":"2.27","location":"workflow-step:unavailableStep"}],
                "availability":{"status":"unavailable","reason":"Plugin is not installed.","pluginSourceIds":["workflow-basic-steps"]}
            }),
            json!({
                "id":"plugin:cpsBad:step",
                "name":"cpsBad","kind":"step","namespace":"org.jenkinsci.plugins.workflow",
                "sourceId":"workflow-basic-steps","signature":"cpsBad()","description":"CPS-incompatible step.",
                "confidence":"verified","contexts":["pipeline","steps"],"fieldEvidence":{"executionConstraints":"verified"},"provenance":["plugin:workflow-basic-steps"],
                "evidence":[{"sourceId":"workflow-basic-steps","kind":"controller-observed","confidence":"verified","retrievedAt":"2026-01-01T00:00:00Z","revision":"2.27"}],
                "executionConstraints":{"cps":"incompatible","sandbox":"unknown","contexts":["pipeline","steps"]}
            }),
            json!({
                "id":"plugin:sandboxBad:step",
                "name":"sandboxBad","kind":"step","namespace":"org.jenkinsci.plugins.workflow",
                "sourceId":"workflow-basic-steps","signature":"sandboxBad()","description":"Sandbox-rejected step.",
                "confidence":"verified","contexts":["pipeline","steps"],"fieldEvidence":{"executionConstraints":"verified"},"provenance":["plugin:workflow-basic-steps"],
                "evidence":[{"sourceId":"workflow-basic-steps","kind":"controller-observed","confidence":"verified","retrievedAt":"2026-01-01T00:00:00Z","revision":"2.27"}],
                "executionConstraints":{"cps":"unknown","sandbox":"rejected","contexts":["pipeline","steps"]}
            }),
            json!({
                "id":"plugin:unverifiedAvailability:step",
                "name":"unverifiedAvailability","kind":"step","namespace":"org.jenkinsci.plugins.workflow",
                "sourceId":"workflow-basic-steps","signature":"unverifiedAvailability()","description":"Availability has no field-level evidence.",
                "confidence":"verified","contexts":["pipeline","steps"],"provenance":["plugin:workflow-basic-steps"],
                "availability":{"status":"unavailable","reason":"not installed","pluginSourceIds":["workflow-basic-steps"]}
            }),
            json!({
                "id":"plugin:unknownBad:step",
                "name":"unknownBad","kind":"step","namespace":"org.jenkinsci.plugins.workflow",
                "sourceId":"workflow-basic-steps","signature":"unknownBad()","description":"Step with unknown constraints.",
                "confidence":"verified","contexts":["pipeline","steps"],"fieldEvidence":{"availability":"unknown","executionConstraints":"unknown"},"provenance":["plugin:workflow-basic-steps"],
                "availability":{"status":"unknown","pluginSourceIds":["workflow-basic-steps"]},
                "executionConstraints":{"cps":"unknown","sandbox":"not-inspected","contexts":["pipeline","steps"]}
            })
        ]);
        let text = "pipeline {\n  stages {\n    stage('build') {\n      steps {\n        invalidDirective\n        unavailableStep()\n        cpsBad()\n        sandboxBad()\n        unknownBad()\n        unverifiedAvailability()\n        // unavailableStep cpsBad\n        def message = \"sandboxBad\"\n      }\n    }\n  }\n}";
        let diagnostics = diagnostics_for_document(Some(&runtime), "file:///workspace/Jenkinsfile", text);
        assert_eq!(diagnostics.len(), 4, "{diagnostics:?}");
        let codes = diagnostics.iter().filter_map(|item| item["code"].as_str()).collect::<Vec<_>>();
        assert!(codes.contains(&"jenkins.declarative.invalid-context"));
        assert!(codes.contains(&"jenkins.plugin.unavailable"));
        assert!(codes.contains(&"jenkins.pipeline.cps-incompatible"));
        assert!(codes.contains(&"jenkins.pipeline.sandbox-rejected"));
        assert!(diagnostics.iter().all(|item| item["data"]["confidence"] == "verified"));
        assert!(diagnostics.iter().all(|item| item["data"]["profile"] == "diagnostic-profile"));
        assert!(diagnostics.iter().any(|item| item["data"]["sourceRevision"] == "2.27"));
        assert!(diagnostics.iter().any(|item| item["data"]["evidence"].as_array().is_some_and(|evidence| !evidence.is_empty())));
        assert!(diagnostics_for_document(Some(&runtime), "file:///workspace/vars/Library.groovy", text).is_empty());
    }

    #[test]
    fn definition_uses_safe_source_file_evidence_and_revision_pinned_urls() {
        let runtime = fixture_runtime_with_symbols("definition-profile", vec![json!({
            "id":"platform-lib:buildThing:global-variable",
            "name":"buildThing","kind":"global-variable","namespace":"vars","sourceId":"platform-lib",
            "signature":"buildThing","description":"A Shared Library global.","confidence":"verified",
            "contexts":["pipeline","scripted"],"provenance":["vars/buildThing.groovy"],
            "evidence":[{"sourceId":"platform-lib","kind":"source-scanned","confidence":"verified","retrievedAt":"2026-01-01T00:00:00Z","revision":"0123456789abcdef0123456789abcdef01234567","location":"vars/buildThing.groovy:12"}]
        }), json!({
            "id":"platform-lib:annotatedGlobal:global-variable",
            "name":"annotatedGlobal","kind":"global-variable","namespace":"vars","sourceId":"platform-lib",
            "signature":"annotatedGlobal","description":"A global with an annotated source location.","confidence":"verified",
            "contexts":["pipeline","scripted"],"provenance":["vars/example1.groovy:1 (global script)"],
            "evidence":[{"sourceId":"platform-lib","kind":"source-scanned","confidence":"verified","retrievedAt":"2026-01-01T00:00:00Z","revision":"0123456789abcdef0123456789abcdef01234567","location":"vars/example1.groovy:1 (global script)"}]
        })]);
        let locations = definition(Some(&runtime), Some("buildThing".into()));
        assert_eq!(locations.as_array().unwrap().len(), 1);
        let location = &locations[0];
        assert!(location["uri"].as_str().unwrap().contains("/blob/0123456789abcdef0123456789abcdef01234567/vars/buildThing.groovy#L12"));
        assert_eq!(location["range"]["start"]["line"], 11);
        let annotated = definition(Some(&runtime), Some("annotatedGlobal".into()));
        assert!(
            annotated[0]["uri"]
                .as_str()
                .unwrap()
                .ends_with("/vars/example1.groovy#L1")
        );
        assert_eq!(annotated[0]["range"]["start"]["line"], 0);
        assert!(definition(Some(&runtime), Some("sh".into())).is_null());
        assert!(parse_source_location("../secrets.groovy:4").is_none());
    }

    #[test]
    fn explicit_package_reload_replaces_profile_and_discards_stale_runtime_on_failure() {
        let first = fixture_package("profile-a", vec![json!({
            "id":"profile-a:only","name":"profileAOnly","kind":"global-variable","namespace":"vars",
            "sourceId":"platform-lib","signature":"profileAOnly","confidence":"verified","provenance":["vars/profileAOnly.groovy"]
        })]);
        let second = fixture_package("profile-b", vec![json!({
            "id":"profile-b:only","name":"profileBOnly","kind":"step","namespace":"org.jenkinsci.plugins.workflow",
            "sourceId":"workflow-basic-steps","signature":"profileBOnly()","confidence":"verified","contexts":["pipeline","steps"],
            "fieldEvidence":{"availability":"verified"},
            "evidence":[{"sourceId":"workflow-basic-steps","kind":"controller-observed","confidence":"verified","retrievedAt":"2026-01-01T00:00:00Z","revision":"2.27"}],
            "availability":{"status":"unavailable","reason":"not installed","pluginSourceIds":["workflow-basic-steps"]},
            "provenance":["plugin:workflow-basic-steps"]
        })]);
        let mut runtime = Some(Runtime::open(&first).unwrap());
        assert_eq!(runtime.as_ref().unwrap().profile(), "profile-a");
        let root = second.parent().unwrap();
        let relative = second.file_name().unwrap().to_string_lossy();
        let selected = select_runtime(&json!({"packagePath":relative,"profile":"profile-b"}), &mut runtime, Some(root)).unwrap();
        assert_eq!(selected, "profile-b");
        let names = runtime.as_ref().unwrap().symbols().iter().filter_map(|symbol| symbol["name"].as_str()).collect::<Vec<_>>();
        assert!(names.contains(&"profileBOnly"));
        assert!(!names.contains(&"profileAOnly"));
        let completion_result = completion(runtime.as_ref(), "node {\n  profileB", 1, 11);
        assert!(completion_result["items"].as_array().unwrap().iter().any(|item| item["label"] == "profileBOnly"));
        let hover_result = hover(runtime.as_ref(), Some("profileBOnly".into()));
        assert!(hover_result["contents"]["value"].as_str().unwrap().contains("profile-b"));
        let diagnostics = diagnostics_for_document(runtime.as_ref(), "file:///workspace/Jenkinsfile", "node {\n  profileBOnly()\n}");
        assert_eq!(diagnostics.len(), 1);
        assert!(select_runtime(&json!({"packagePath":first.to_string_lossy(),"profile":"wrong-profile"}), &mut runtime, None).is_err());
        assert!(runtime.is_none(), "failed profile selection must not retain stale symbols");
        assert!(completion(runtime.as_ref(), "node {\n  profileB", 1, 11)["items"].as_array().unwrap().is_empty());
        assert!(hover(runtime.as_ref(), Some("profileBOnly".into())).is_null());
        assert!(diagnostics_for_document(runtime.as_ref(), "file:///workspace/Jenkinsfile", "node {\n  profileBOnly()\n}").is_empty());
        fs::remove_dir_all(first).unwrap();
        fs::remove_dir_all(second).unwrap();
    }

    #[test]
    fn closure_in_gstring_diagnostic_is_limited_to_jenkinsfiles() {
        let source = "def message = \"result: ${ { -> echo('x') } }\"";
        let jenkins = diagnostics_for_document(None, "file:///workspace/Jenkinsfile", source);
        assert!(jenkins.iter().any(|item| item["code"] == "jenkins.cps.closure-in-gstring"));
        let ordinary = diagnostics_for_document(None, "file:///workspace/Example.groovy", source);
        assert!(!ordinary
            .iter()
            .any(|item| item["code"] == "jenkins.cps.closure-in-gstring"));
    }

    #[test]
    fn non_cps_methods_report_unqualified_calls_to_unique_local_cps_methods() {
        let source = "class Script { @NonCPS def run() { helper() } def helper() {} }";
        let document = GroovyDocument::new(source, PositionEncoding::Utf16).unwrap();
        let diagnostics = non_cps_call_diagnostics(&document, None);
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0]["code"], "jenkins/cps-call-from-noncps");
        let start = source.find("helper()").unwrap();
        assert_eq!(diagnostics[0]["range"]["start"]["character"], start as u64);
    }

    #[test]
    fn non_cps_calls_skip_annotated_ambiguous_and_dynamic_targets() {
        let source = "class Script { @NonCPS def run() { safe(); overloaded(); steps.echo('x'); ordinary() } @NonCPS def safe() {} def overloaded(String value) {} def overloaded(Integer value) {} def ordinary() {} }";
        let document = GroovyDocument::new(source, PositionEncoding::Utf16).unwrap();
        let diagnostics = non_cps_call_diagnostics(&document, None);
        assert_eq!(diagnostics.len(), 1);
        assert!(diagnostics[0]["message"].as_str().unwrap().contains("'ordinary'"));
    }

    #[test]
    fn non_cps_calls_to_pipeline_steps_require_one_verified_package_symbol() {
        let runtime = fixture_runtime("cps-step-profile");
        let source = "class Script { @groovy.transform.NonCPS def run() { sh('make') } }";
        let document = GroovyDocument::new(source, PositionEncoding::Utf16).unwrap();
        let diagnostics = non_cps_call_diagnostics(&document, Some(&runtime));
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0]["code"], "jenkins/cps-call-from-noncps");

        let without_package = non_cps_call_diagnostics(&document, None);
        assert!(without_package.is_empty());
    }

    #[test]
    fn non_cps_call_diagnostics_ignore_parser_recovery_and_nested_closures() {
        let malformed = GroovyDocument::new(
            "class Script { @NonCPS def run() { helper( } }",
            PositionEncoding::Utf16,
        ).unwrap();
        assert!(non_cps_call_diagnostics(&malformed, None).is_empty());

        let source = "class Script { @NonCPS def run() { def callback = { helper() } } def helper() {} }";
        let document = GroovyDocument::new(source, PositionEncoding::Utf16).unwrap();
        assert!(non_cps_call_diagnostics(&document, None).is_empty());
    }

    #[test]
    fn closure_in_gstring_ignores_regular_interpolation_and_recovery_trees() {
        let ordinary = GroovyDocument::new(
            "def message = \"result: ${echo('x')}\"",
            PositionEncoding::Utf16,
        )
        .unwrap();
        assert!(closure_in_gstring_diagnostics(&ordinary).is_empty());

        let malformed = GroovyDocument::new(
            "def message = \"result: ${ { -> echo('x') }",
            PositionEncoding::Utf16,
        )
        .unwrap();
        assert!(closure_in_gstring_diagnostics(&malformed).is_empty());
    }

    #[test]
    fn groovy_syntax_diagnostics_are_published_without_a_knowledge_package() {
        let source = "// 😀\nclass Broken {";
        let diagnostics = diagnostics_for_document(
            None,
            "file:///workspace/Broken.groovy",
            source,
        );
        assert!(!diagnostics.is_empty(), "syntax errors must not depend on a Knowledge Package");
        assert!(diagnostics.iter().all(|item| item["code"] == "groovy.syntax"));
        assert!(diagnostics.iter().all(|item| item["source"] == "Groovy"));
        assert!(diagnostics.iter().any(|item| item["range"]["start"]["line"] == 1));
    }


    #[test]
    fn groovy_call_context_uses_nested_ast_calls_and_named_arguments() {
        let source = "deployApp('staging', retry(3, 4), options: [:])";
        let document = GroovyDocument::new(source, PositionEncoding::Utf16).unwrap();

        let nested_cursor = source.find("4").unwrap() + 1;
        let nested = groovy_call_context(
            &document, source, 0, source[..nested_cursor].encode_utf16().count(),
        ).unwrap();
        assert_eq!(nested.name, "retry");
        assert_eq!(nested.active_parameter, 1);
        assert_eq!(nested.named_parameter, None);

        let named_cursor = source.find("[:]").unwrap() + 1;
        let outer = groovy_call_context(
            &document, source, 0, source[..named_cursor].encode_utf16().count(),
        ).unwrap();
        assert_eq!(outer.name, "deployApp");
        assert_eq!(outer.active_parameter, 2);
        assert_eq!(outer.named_parameter.as_deref(), Some("options"));
    }

    #[test]
    fn knowledge_package_drives_shared_library_semantics_and_source_definition() {
        let (runtime, package) = fixture_runtime_with_shared_source();
        let uri = "file:///workspace/Jenkinsfile";
        let source = "deployApp('staging', [:])";
        let mut index = WorkspaceIndex::default();
        index.set_knowledge_package(KnowledgePackageIndex::from_runtime(&runtime));
        index.update_source(uri, source, PositionEncoding::Utf16).unwrap();

        let completion = groovy_completion(&index, uri, source, 0, 0);
        assert!(completion["items"].as_array().unwrap().iter()
            .any(|item| item["label"] == "deployApp"));

        let hover = groovy_hover(&index, uri, source, 0, 2);
        let hover_text = hover["contents"]["value"].as_str().unwrap();
        assert!(hover_text.contains("Jenkins Knowledge method"), "unexpected hover: {hover_text}");
        assert!(hover_text.contains("verified"));
        assert!(hover_text.contains("vars/deployApp.groovy"));

        let definition = groovy_definition(&index, uri, source, 0, 2);
        let definition_uri = definition[0]["uri"].as_str().unwrap();
        assert!(definition_uri.ends_with("/sources/platform-lib/vars/deployApp.groovy"));

        let signature = groovy_signature_help(&index, source, 0, 20);
        assert!(signature["signatures"].as_array().is_some_and(|items| !items.is_empty()));

        fs::remove_dir_all(package).unwrap();
    }

    #[test]
    fn workspace_roots_collect_multiple_folders_and_deduplicate_legacy_roots() {
        let initialization = json!({
            "workspaceFolders": [
                {"uri":"file:///workspace/one"},
                {"uri":"file:///workspace/two"}
            ],
            "rootUri":"file:///workspace/one",
            "initializationOptions":{"workspaceRoot":"/workspace/three"}
        });
        let roots = workspace_roots(&initialization);
        assert_eq!(roots, vec![
            PathBuf::from("/workspace/one"),
            PathBuf::from("/workspace/two"),
            PathBuf::from("/workspace/three"),
        ]);
    }

    #[test]
    fn workspace_scan_config_applies_file_size_and_path_filters() {
        let config = WorkspaceScanConfig {
            max_files: 10,
            max_file_bytes: 128,
            max_total_bytes: 1024,
            include: vec![".groovy".into(), "Jenkinsfile".into()],
            exclude: vec!["generated".into()],
        };
        let root = Path::new("/workspace");
        assert!(config.includes(Path::new("/workspace/src/Build.groovy"), root));
        assert!(config.includes(Path::new("/workspace/Jenkinsfile"), root));
        assert!(!config.includes(Path::new("/workspace/src/Build.java"), root));
        assert!(!config.includes(Path::new("/workspace/generated/Build.groovy"), root));
    }

    #[test]
    fn workspace_indexer_publishes_added_and_deleted_disk_files() {
        let root = std::env::temp_dir().join(format!(
            "jenkins-knowledge-workspace-indexer-{}-{}",
            std::process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();
        let source = root.join("Example.groovy");
        fs::write(&source, "class Example {}").unwrap();
        let indexer = WorkspaceIndexer::start(
            vec![root.clone()],
            WorkspaceScanConfig {
                max_files: 10,
                max_file_bytes: 1024,
                max_total_bytes: 4096,
                include: vec![".groovy".into(), "Jenkinsfile".into()],
                exclude: Vec::new(),
            },
        );
        let uri = path_to_file_uri(&source);
        let mut added = false;
        for _ in 0..10 {
            if let Ok((event_uri, Some(text))) = indexer.receiver.recv_timeout(Duration::from_millis(500)) {
                if event_uri == uri {
                    assert_eq!(text, "class Example {}");
                    added = true;
                    break;
                }
            }
        }
        assert!(added, "initial disk scan did not publish the source file");
        fs::remove_file(&source).unwrap();
        let mut removed = false;
        for _ in 0..10 {
            if let Ok((event_uri, None)) = indexer.receiver.recv_timeout(Duration::from_millis(500)) {
                if event_uri == uri {
                    removed = true;
                    break;
                }
            }
        }
        assert!(removed, "workspace indexer did not publish the deleted source file");
        drop(indexer);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn disk_index_updates_do_not_override_open_unsaved_buffers() {
        let uri = "file:///workspace/Example.groovy";
        let mut indexes = WorkspaceIndexes::new(vec![PathBuf::from("/workspace")], None);
        indexes.for_uri_mut(uri).update_source(uri, "class InMemory {}", PositionEncoding::Utf16).unwrap();
        let open_documents = HashMap::from([(uri.to_owned(), "class InMemory {}".to_owned())]);
        let (sender, receiver) = mpsc::channel();
        sender.send((uri.to_owned(), Some("class OnDisk {}".to_owned()))).unwrap();
        apply_workspace_changes(&receiver, &mut indexes, &open_documents, &std::sync::atomic::AtomicUsize::new(1));
        assert_eq!(indexes.for_uri(uri).find_classes("InMemory").len(), 1);
        assert!(indexes.for_uri(uri).find_classes("OnDisk").is_empty());
    }

    #[test]
    fn workspace_roots_keep_semantic_indexes_isolated() {
        let first = "file:///workspace/one/src/Service.groovy";
        let second = "file:///workspace/two/src/Consumer.groovy";
        let mut indexes = WorkspaceIndexes::new(
            vec![PathBuf::from("/workspace/one"), PathBuf::from("/workspace/two")],
            None,
        );
        indexes.for_uri_mut(first)
            .update_source(first, "class Service {}", PositionEncoding::Utf16).unwrap();
        indexes.for_uri_mut(second)
            .update_source(second, "class Consumer {}", PositionEncoding::Utf16).unwrap();

        assert_eq!(indexes.for_uri(first).find_classes("Service").len(), 1);
        assert!(indexes.for_uri(second).find_classes("Service").is_empty());
        assert_eq!(indexes.for_uri(second).find_classes("Consumer").len(), 1);
        assert!(indexes.for_uri(first).find_classes("Consumer").is_empty());
    }

    #[test]
    fn workspace_indexer_rescans_files_when_root_scope_changes() {
        let root = std::env::temp_dir().join(format!(
            "jenkins-knowledge-workspace-roots-{}-{}",
            std::process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()
        ));
        let child = root.join("child");
        fs::create_dir_all(&child).unwrap();
        let source = child.join("Example.groovy");
        fs::write(&source, "class Example {}").unwrap();
        let uri = path_to_file_uri(&source);
        let indexer = WorkspaceIndexer::start(
            vec![child],
            WorkspaceScanConfig {
                max_files: 10,
                max_file_bytes: 1024,
                max_total_bytes: 4096,
                include: vec![".groovy".into()],
                exclude: Vec::new(),
            },
        );
        let mut initially_indexed = false;
        for _ in 0..10 {
            if let Ok((event_uri, Some(_))) = indexer.receiver.recv_timeout(Duration::from_millis(500)) {
                if event_uri == uri {
                    initially_indexed = true;
                    break;
                }
            }
        }
        assert!(initially_indexed, "initial child-root scan did not publish the source");

        *indexer.roots.lock().unwrap() = vec![root.clone()];
        let mut rescanned = false;
        for _ in 0..10 {
            if let Ok((event_uri, Some(text))) = indexer.receiver.recv_timeout(Duration::from_millis(500)) {
                if event_uri == uri {
                    assert_eq!(text, "class Example {}");
                    rescanned = true;
                    break;
                }
            }
        }
        assert!(rescanned, "expanded root scope did not republish existing sources");
        drop(indexer);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn references_and_rename_respect_shadowed_nested_and_closure_symbols() {
        let uri = "file:///workspace/Scopes.groovy";
        let source = "class Scopes {\n def run() {\n  def value = 1\n  def closure = { value }\n  if (true) { def value = 2; value }\n  value\n }\n}\n";
        let mut index = WorkspaceIndex::default();
        index.update_source(uri, source, PositionEncoding::Utf16).unwrap();

        let outer_character = source.lines().nth(2).unwrap().find("value").unwrap() + 2;
        let outer = groovy_references(&index, uri, source, 2, outer_character, true);
        let mut outer_lines = outer.as_array().unwrap().iter()
            .map(|location| location["range"]["start"]["line"].as_u64().unwrap())
            .collect::<Vec<_>>();
        outer_lines.sort();
        assert_eq!(outer_lines, vec![2, 3, 5]);

        let inner_line = source.lines().nth(4).unwrap();
        let inner_character = inner_line.find("value").unwrap() + 2;
        let inner = groovy_references(&index, uri, source, 4, inner_character, true);
        let mut inner_lines = inner.as_array().unwrap().iter()
            .map(|location| location["range"]["start"]["line"].as_u64().unwrap())
            .collect::<Vec<_>>();
        inner_lines.sort();
        assert_eq!(inner_lines, vec![4, 4]);
    }

    #[test]
    fn rename_updates_overload_specific_calls_across_workspace_files() {
        let service_uri = "file:///workspace/Service.groovy";
        let service = "package demo\nclass Service { void deploy(String value) {} void deploy(Integer value) {} }\n";
        let client_uri = "file:///workspace/Client.groovy";
        let client = "package demo\nclass Client { def run(Service service) { service.deploy('x'); service.deploy(1) } }\n";
        let mut index = WorkspaceIndex::default();
        index.update_source(service_uri, service, PositionEncoding::Utf16).unwrap();
        index.update_source(client_uri, client, PositionEncoding::Utf16).unwrap();

        let declaration_line = service.lines().nth(1).unwrap();
        let method_character = declaration_line.find("deploy").unwrap() + 2;
        let references = groovy_references(&index, service_uri, service, 1, method_character, true);
        assert_eq!(references.as_array().unwrap().len(), 2);

        let rename = groovy_rename(&index, service_uri, service, 1, method_character, "publish");
        let client_edits = rename["changes"][client_uri].as_array().unwrap();
        assert_eq!(client_edits.len(), 1);
        assert_eq!(client_edits[0]["newText"], "publish");
        assert!(groovy_rename(&index, service_uri, service, 1, method_character, "class").is_null());
    }

    #[test]
    fn class_and_import_alias_renames_are_separate_and_utf16_safe() {
        let class_uri = "file:///workspace/Foo.groovy";
        let class_source = "package demo\nclass Foo {}\n";
        let usage_uri = "file:///workspace/Bar.groovy";
        let usage_source = "package consumer\nimport demo.Foo as Alias\nclass Bar { Alias value; def run() { def Alias = 1; Alias } }\n";
        let mut index = WorkspaceIndex::default();
        index.update_source(class_uri, class_source, PositionEncoding::Utf16).unwrap();
        index.update_source(usage_uri, usage_source, PositionEncoding::Utf16).unwrap();

        let class_character = class_source.lines().nth(1).unwrap().find("Foo").unwrap() + 1;
        let class_rename = groovy_rename(&index, class_uri, class_source, 1, class_character, "Renamed");
        let class_edits = class_rename["changes"][usage_uri].as_array().unwrap();
        assert_eq!(class_edits.len(), 1);
        assert_eq!(class_edits[0]["newText"], "Renamed");
        assert_eq!(class_edits[0]["range"]["start"]["line"], 1);

        let alias_character = usage_source.lines().nth(1).unwrap().find("Alias").unwrap() + 2;
        let alias_rename = groovy_rename(&index, usage_uri, usage_source, 1, alias_character, "ShortName");
        let alias_edits = alias_rename["changes"][usage_uri].as_array().unwrap();
        assert_eq!(alias_edits.len(), 2);
        assert!(alias_edits.iter().all(|edit| edit["newText"] == "ShortName"));
        assert!(!alias_rename["changes"].get(class_uri).is_some());
        assert_eq!(
            groovy_prepare_rename(&index, usage_uri, usage_source, 1, alias_character)["placeholder"],
            "Alias"
        );

        let unicode_uri = "file:///workspace/Unicode.groovy";
        let unicode_source = "class Unicode { def café = 1; def run() { \"😀\"; café } }\n";
        index.update_source(unicode_uri, unicode_source, PositionEncoding::Utf16).unwrap();
        let line = unicode_source.lines().next().unwrap();
        let byte_start = line.rfind("café").unwrap();
        let character = line[..byte_start].encode_utf16().count();
        let rename = groovy_rename(&index, unicode_uri, unicode_source, 0, character, "变量");
        let edits = rename["changes"][unicode_uri].as_array().unwrap();
        assert_eq!(edits.len(), 2);
        assert!(edits.iter().any(|edit| edit["range"]["start"]["character"] == character as u64));
    }

    #[test]
    fn type_definition_navigates_declared_workspace_types_and_rejects_unknowns() {
        let service_uri = "file:///workspace/Service.groovy";
        let service = "package demo\nclass Service {}\n";
        let client_uri = "file:///workspace/Client.groovy";
        let client = "package demo\nclass Client {\n  Service field\n  Service create(Service input) {\n    def local = input\n    local\n  }\n}\n";
        let mut index = WorkspaceIndex::default();
        index.update_source(service_uri, service, PositionEncoding::Utf16).unwrap();
        index.update_source(client_uri, client, PositionEncoding::Utf16).unwrap();

        let local_line = client.lines().nth(4).unwrap();
        let local_character = local_line.find("local").unwrap() + 2;
        let local = groovy_type_definition(&index, client_uri, client, 4, local_character);
        assert_eq!(local[0]["uri"], service_uri);

        let parameter_line = client.lines().nth(3).unwrap();
        let parameter_character = parameter_line.find("input").unwrap() + 2;
        let parameter = groovy_type_definition(&index, client_uri, client, 3, parameter_character);
        assert_eq!(parameter[0]["uri"], service_uri);

        let unknown = groovy_type_definition(&index, client_uri, client, 5, 0);
        assert!(unknown.as_array().unwrap().is_empty());
    }


    #[test]
    fn groovy_lsp_parity_corpus_asserts_capability_expectations() {
        let manifest: Value = serde_json::from_str(include_str!(
            "../../../tests/groovy-lsp-parity/cases.json"
        ))
        .unwrap();
        assert_eq!(manifest["schemaVersion"], 1);
        assert_eq!(manifest["groovyVersion"], "4.0");
        assert!(manifest["normalization"]["preserveSymbolNames"].as_bool().unwrap());

        let fixture_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join("tests/groovy-lsp-parity/sources");
        let mut sources = HashMap::new();
        let mut index = WorkspaceIndex::default();
        for path in manifest["sources"].as_array().unwrap() {
            let path = path.as_str().unwrap();
            let source = fs::read_to_string(fixture_root.join(path))
                .unwrap_or_else(|error| panic!("cannot read parity fixture {path}: {error}"));
            let uri = format!("file:///groovy-lsp-parity/{}", path);
            index
                .update_source(&uri, &source, PositionEncoding::Utf16)
                .unwrap_or_else(|error| panic!("cannot index parity fixture {path}: {error}"));
            sources.insert(path.to_owned(), (uri, source));
        }

        for case in manifest["cases"].as_array().unwrap() {
            let id = case["id"].as_str().unwrap();
            let path = case["source"].as_str().unwrap();
            let (uri, source) = sources
                .get(path)
                .unwrap_or_else(|| panic!("case {id} references missing source {path}"));
            let line = case["cursor"]["line"].as_u64().unwrap() as usize;
            let character = case["cursor"]["character"].as_u64().unwrap() as usize;
            let upstream = &case["upstream"];
            assert!(
                upstream["status"].as_str().is_some_and(|status| {
                    matches!(status, "not-run" | "comparable" | "incomparable")
                }),
                "case {id} must state upstream comparison status"
            );
            if upstream["status"] == "not-run" || upstream["status"] == "incomparable" {
                assert!(
                    upstream["reason"].as_str().is_some_and(|reason| !reason.is_empty()),
                    "case {id} must explain why upstream comparison is unavailable"
                );
            }

            let actual = match case["operation"].as_str().unwrap() {
                "completion" => groovy_completion_with_knowledge(
                    &index, uri, source, line, character, false,
                ),
                "hover" => groovy_hover(&index, uri, source, line, character),
                "definition" => groovy_definition(&index, uri, source, line, character),
                "typeDefinition" => {
                    groovy_type_definition(&index, uri, source, line, character)
                }
                "references" => {
                    groovy_references(&index, uri, source, line, character, true)
                }
                "rename" => groovy_rename(
                    &index,
                    uri,
                    source,
                    line,
                    character,
                    case["newName"].as_str().unwrap(),
                ),
                "signatureHelp" => groovy_signature_help(&index, source, line, character),
                "workspaceSymbols" => groovy_workspace_symbols(
                    [&index],
                    case["query"].as_str().unwrap_or_default(),
                    200,
                ),
                "highlights" => {
                    groovy_document_highlights(&index, uri, source, line, character)
                }
                "missingImport" => json!(groovy_missing_import_diagnostics(
                    &index, uri, source,
                )),
                "codeActions" => {
                    let diagnostics = groovy_missing_import_diagnostics(&index, uri, source);
                    let params = json!({"context": {"diagnostics": diagnostics}});
                    groovy_code_actions(&index, uri, source, Some(1), &params)
                }
                "parse" => {
                    let document = GroovyDocument::new(source, PositionEncoding::Utf16)
                        .unwrap_or_else(|error| panic!("case {id} failed to parse: {error}"));
                    assert!(
                        !document.has_errors(),
                        "case {id} has syntax errors: {:?}",
                        document.diagnostics()
                    );
                    json!({"source": source})
                }
                operation => panic!("case {id} uses unsupported operation {operation}"),
            };

            let serialized = actual.to_string();
            for expected in case["expected"].as_array().unwrap() {
                let expected = expected.as_str().unwrap();
                assert!(
                    serialized.contains(expected),
                    "parity case {id} ({}) did not contain {expected:?}; actual: {serialized}",
                    case["capability"].as_str().unwrap()
                );
            }
        }
    }

}
