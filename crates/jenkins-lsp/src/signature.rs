use jenkins_runtime::{Runtime, SearchOptions, MAX_SEARCH_RESULTS};
use serde_json::{json, Value};

#[derive(Debug, Clone, PartialEq, Eq)]
struct CallContext {
    name: String,
    active_parameter: usize,
}

#[derive(Debug, Clone)]
struct Parameter {
    label: String,
    documentation: Option<String>,
}

fn evidence(symbol: &Value, field: &str) -> Option<&str> {
    symbol["fieldEvidence"][field].as_str()
}

fn evidence_has_types(value: Option<&str>) -> bool {
    matches!(value, Some("verified" | "inferred"))
}

fn byte_offset_at_position(text: &str, line: usize, character: usize) -> Option<usize> {
    let mut line_start = 0;
    for (line_index, raw_line_text) in text.split('\n').enumerate() {
        if line_index == line {
            let line_text = raw_line_text.strip_suffix('\r').unwrap_or(raw_line_text);
            let mut units = 0;
            let mut byte_column = 0;
            for (index, ch) in line_text.char_indices() {
                if units + ch.len_utf16() > character {
                    break;
                }
                units += ch.len_utf16();
                byte_column = index + ch.len_utf8();
            }
            return Some(line_start + byte_column);
        }
        line_start += raw_line_text.len() + 1;
    }
    None
}

fn identifier_before(bytes: &[u8], offset: usize) -> Option<String> {
    let mut end = offset;
    while end > 0 && bytes[end - 1].is_ascii_whitespace() {
        end -= 1;
    }
    let mut start = end;
    while start > 0
        && (bytes[start - 1].is_ascii_alphanumeric() || matches!(bytes[start - 1], b'_' | b'$'))
    {
        start -= 1;
    }
    (start < end).then(|| String::from_utf8_lossy(&bytes[start..end]).into_owned())
}

fn call_context(text: &str, line: usize, character: usize) -> Option<CallContext> {
    let cursor = byte_offset_at_position(text, line, character)?;
    let bytes = text.as_bytes();
    let mut index = 0;
    let mut delimiters = Vec::new();
    let mut calls: Vec<(Option<String>, usize)> = Vec::new();

    while index < cursor {
        if index + 1 < cursor && bytes[index] == b'/' && bytes[index + 1] == b'/' {
            while index < cursor && bytes[index] != b'\n' {
                index += 1;
            }
            continue;
        }
        if index + 1 < cursor && bytes[index] == b'/' && bytes[index + 1] == b'*' {
            index += 2;
            while index + 1 < cursor && !(bytes[index] == b'*' && bytes[index + 1] == b'/') {
                index += 1;
            }
            index = (index + 2).min(cursor);
            continue;
        }
        if bytes[index] == b'\'' || bytes[index] == b'"' {
            index = crate::skip_quoted_string(bytes, index).min(cursor);
            continue;
        }
        if bytes[index] == b'$' && index + 1 < cursor && bytes[index + 1] == b'/' {
            index = crate::skip_dollar_slashy_string(bytes, index).min(cursor);
            continue;
        }
        if bytes[index] == b'/' && crate::slashy_string_can_start(bytes, index) {
            index = crate::skip_slashy_string(bytes, index).min(cursor);
            continue;
        }

        match bytes[index] {
            b'(' => {
                calls.push((identifier_before(bytes, index), 0));
                delimiters.push(b'(');
            }
            b')' => {
                if delimiters.last() == Some(&b'(') {
                    delimiters.pop();
                    calls.pop();
                }
            }
            b'[' | b'{' => delimiters.push(bytes[index]),
            b']' if delimiters.last() == Some(&b'[') => {
                delimiters.pop();
            }
            b'}' if delimiters.last() == Some(&b'{') => {
                delimiters.pop();
            }
            b',' if delimiters.last() == Some(&b'(') => {
                if let Some((_, active_parameter)) = calls.last_mut() {
                    *active_parameter += 1;
                }
            }
            _ => {}
        }
        index += 1;
    }

    calls.iter().rev().find_map(|(name, active_parameter)| {
        name.as_ref().map(|name| CallContext {
            name: name.clone(),
            active_parameter: *active_parameter,
        })
    })
}

fn split_parameters(signature: &str) -> Option<Vec<&str>> {
    let open = signature.find('(')?;
    let close = signature.rfind(')')?;
    if close < open {
        return None;
    }
    let contents = &signature[open + 1..close];
    if contents.trim().is_empty() {
        return Some(Vec::new());
    }

    let mut parts = Vec::new();
    let mut start = 0;
    let mut depth = 0usize;
    for (index, ch) in contents.char_indices() {
        match ch {
            '<' | '[' | '(' | '{' => depth += 1,
            '>' | ']' | ')' | '}' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                parts.push(contents[start..index].trim());
                start = index + ch.len_utf8();
            }
            _ => {}
        }
    }
    parts.push(contents[start..].trim());
    Some(parts)
}

fn parsed_parameter(value: &str, index: usize, include_types: bool) -> Parameter {
    let value = value
        .split_once('=')
        .map(|(before, _)| before.trim())
        .unwrap_or(value.trim());
    let (name, ty) = if let Some((name, ty)) = value.split_once(':') {
        (name.trim(), Some(ty.trim()))
    } else if let Some((ty, name)) = value.rsplit_once(' ') {
        let name = name.trim();
        if !name.is_empty()
            && name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$'))
        {
            (name, Some(ty.trim()))
        } else {
            (value, None)
        }
    } else {
        (value, None)
    };
    let name = if name.is_empty() || name.contains(' ') {
        format!("arg{index}")
    } else {
        name.to_owned()
    };
    let label = match (include_types, ty.filter(|ty| !ty.is_empty())) {
        (true, Some(ty)) => format!("{ty} {name}"),
        _ => name.clone(),
    };
    Parameter {
        label,
        documentation: None,
    }
}

fn catalog_parameters(
    symbol: &Value,
    signature: Option<&str>,
    evidence_field: &str,
) -> Vec<Parameter> {
    let parameter_evidence = evidence(symbol, "parameters");
    let signature_evidence = evidence(symbol, "signature");
    if evidence_field == "parameters"
        && !evidence_has_types(parameter_evidence)
        && evidence_has_types(signature_evidence)
    {
        return split_parameters(signature.unwrap_or_default())
            .unwrap_or_default()
            .into_iter()
            .enumerate()
            .map(|(index, value)| parsed_parameter(value, index, true))
            .collect();
    }

    let type_evidence = evidence(symbol, evidence_field);
    let include_types = evidence_has_types(type_evidence);
    if evidence_field == "parameters" {
        if let Some(parameters) = symbol["parameters"]
            .as_array()
            .filter(|items| !items.is_empty())
        {
            return parameters
                .iter()
                .enumerate()
                .map(|(index, parameter)| {
                    let name = if parameter["namePresent"] == false {
                        format!("arg{index}")
                    } else {
                        parameter["name"].as_str().unwrap_or("arg").to_owned()
                    };
                    let ty = parameter["type"].as_str().or_else(|| {
                        (parameter["genericTypeStatus"] == "available")
                            .then(|| parameter["genericType"].as_str())
                            .flatten()
                    });
                    let label = match (include_types, ty) {
                        (true, Some(ty)) if !ty.is_empty() => format!("{ty} {name}"),
                        _ => name.clone(),
                    };
                    let mut docs = Vec::new();
                    if let Some(description) = parameter["description"].as_str() {
                        docs.push(description.to_owned());
                    }
                    if type_evidence == Some("inferred") {
                        if let Some(ty) = ty {
                            docs.push(format!("Inferred type: {ty} (confidence: inferred)."));
                        }
                    }
                    Parameter {
                        label,
                        documentation: (!docs.is_empty()).then(|| docs.join("\n\n")),
                    }
                })
                .collect();
        }
    }

    split_parameters(signature.unwrap_or_default())
        .unwrap_or_default()
        .into_iter()
        .enumerate()
        .map(|(index, value)| parsed_parameter(value, index, include_types))
        .collect()
}

fn signature_information(
    symbol: &Value,
    signature: Option<&str>,
    evidence_field: &str,
    use_catalog_parameters: bool,
) -> Value {
    let name = symbol["name"].as_str().unwrap_or("unknown");
    let parameters = if use_catalog_parameters {
        catalog_parameters(symbol, signature, evidence_field)
    } else {
        split_parameters(signature.unwrap_or_default())
            .unwrap_or_default()
            .into_iter()
            .enumerate()
            .map(|(index, value)| {
                parsed_parameter(value, index, evidence_has_types(evidence(symbol, evidence_field)))
            })
            .collect()
    };
    let parameters: Vec<Value> = parameters
        .iter()
        .map(|parameter| {
            let mut info = json!({"label": parameter.label.clone()});
            if let Some(documentation) = parameter.documentation.as_ref() {
                info["documentation"] = json!({"kind":"markdown","value":documentation});
            }
            info
        })
        .collect();

    let parameter_labels = parameters
        .iter()
        .filter_map(|parameter| parameter["label"].as_str())
        .collect::<Vec<_>>();
    let has_parameter_list = signature.and_then(split_parameters).is_some();
    let mut label = if has_parameter_list || !parameter_labels.is_empty() {
        format!("{name}({})", parameter_labels.join(", "))
    } else {
        format!("{name}(...)")
    };
    let return_evidence = evidence(symbol, "returnType");
    if evidence_has_types(return_evidence) {
        if let Some(return_type) = symbol["returnType"].as_str() {
            label.push_str(&format!(": {return_type}"));
        }
    }

    let mut docs = Vec::new();
    if let Some(description) = symbol["description"].as_str() {
        docs.push(description.to_owned());
    }
    if let Some(source) = symbol["source"]["name"].as_str() {
        docs.push(format!("Source: {source}."));
    }
    if let Some(confidence) = symbol["confidence"].as_str() {
        docs.push(format!("Symbol confidence: {confidence}."));
    }
    let type_evidence = if evidence_has_types(evidence(symbol, evidence_field)) {
        evidence(symbol, evidence_field)
    } else if evidence_field == "parameters" {
        evidence(symbol, "signature")
    } else {
        None
    };
    if type_evidence == Some("inferred") {
        docs.push("Parameter types are inferred; treat them as best-effort.".into());
    }
    if return_evidence == Some("inferred") {
        docs.push("Return type is inferred; treat it as best-effort.".into());
    }
    if parameters.is_empty() && !has_parameter_list {
        docs.push("A callable symbol is known, but its signature metadata is unavailable.".into());
    }
    json!({
        "label": label,
        "documentation": {"kind":"markdown","value":docs.join("\n\n")},
        "parameters": parameters
    })
}

pub fn display_signatures(symbol: &Value) -> Vec<String> {
    let has_signature = symbol["signature"]
        .as_str()
        .is_some_and(|value| !value.is_empty());
    let has_parameters = symbol["parameters"]
        .as_array()
        .is_some_and(|items| !items.is_empty());
    let has_overloads = symbol["overloads"]
        .as_array()
        .is_some_and(|items| !items.is_empty());
    if !has_signature && !has_parameters && !has_overloads {
        return Vec::new();
    }
    let mut seen = std::collections::HashSet::new();
    symbol_signatures(symbol)
        .iter()
        .filter_map(|signature| signature["label"].as_str().map(str::to_owned))
        .filter(|label| seen.insert(label.clone()))
        .collect()
}

pub fn display_signature(symbol: &Value) -> Option<String> {
    let mut label = display_signatures(symbol).into_iter().next()?;
    let has_primary = symbol["signature"]
        .as_str()
        .is_some_and(|value| !value.is_empty())
        || symbol["parameters"]
            .as_array()
            .is_some_and(|items| !items.is_empty());
    let inferred = if has_primary {
        ["parameters", "signature", "returnType"]
            .iter()
            .any(|field| evidence(symbol, field) == Some("inferred"))
    } else {
        evidence(symbol, "overloads") == Some("inferred")
    };
    if inferred {
        label.push_str(" (inferred)");
    }
    Some(label)
}

fn symbol_signatures(symbol: &Value) -> Vec<Value> {
    let mut signatures = Vec::new();
    let primary = symbol["signature"]
        .as_str()
        .filter(|value| !value.is_empty());
    let parameters = symbol["parameters"]
        .as_array()
        .is_some_and(|items| !items.is_empty());
    let overloads = symbol["overloads"].as_array().cloned().unwrap_or_default();

    if primary.is_some() || parameters || overloads.is_empty() {
        signatures.push(signature_information(symbol, primary, "parameters", true));
    }
    for overload in overloads.iter().filter_map(Value::as_str) {
        signatures.push(signature_information(
            symbol,
            Some(overload),
            "overloads",
            false,
        ));
    }
    signatures
}

pub fn signature_help(
    runtime: &Runtime,
    text: &str,
    line: usize,
    character: usize,
    source_kind: Option<&str>,
    include_shared_library: bool,
) -> Value {
    let Some(call) = call_context(text, line, character) else {
        return Value::Null;
    };
    let options = SearchOptions {
        query: call.name.clone(),
        source_kind: source_kind.map(str::to_owned),
        limit: MAX_SEARCH_RESULTS,
        ..SearchOptions::default()
    };
    let mut symbols = runtime
        .search_with_options(&options)
        .into_iter()
        .filter(|symbol| {
            symbol["name"].as_str() == Some(call.name.as_str())
                && matches!(
                    symbol["kind"].as_str(),
                    Some("step" | "global-variable" | "method" | "constructor")
                )
                && (include_shared_library || symbol["source"]["kind"] != "shared-library")
        })
        .collect::<Vec<_>>();
    symbols.sort_by(|left, right| {
        left["signature"]
            .as_str()
            .cmp(&right["signature"].as_str())
            .then_with(|| left["id"].as_str().cmp(&right["id"].as_str()))
    });

    let mut signatures = Vec::new();
    for summary in symbols {
        let detail = summary["id"]
            .as_str()
            .and_then(|id| runtime.get(id).ok())
            .unwrap_or(summary);
        signatures.extend(symbol_signatures(&detail));
    }
    let mut seen = std::collections::HashSet::new();
    signatures.retain(|signature| {
        signature["label"]
            .as_str()
            .is_some_and(|label| seen.insert(label.to_owned()))
    });
    if signatures.is_empty() {
        return Value::Null;
    }

    let active_signature = signatures
        .iter()
        .position(|signature| {
            signature["parameters"]
                .as_array()
                .is_some_and(|parameters| call.active_parameter < parameters.len())
        })
        .unwrap_or(0);
    let max_parameters = signatures
        .iter()
        .filter_map(|signature| signature["parameters"].as_array())
        .map(Vec::len)
        .max()
        .unwrap_or(0);
    let active_parameter = call
        .active_parameter
        .min(max_parameters.saturating_sub(1));
    json!({
        "signatures": signatures,
        "activeSignature": active_signature,
        "activeParameter": active_parameter
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_active_call_and_parameter_through_nested_expressions() {
        let source = "helper(\"text, value\", nested(a, b), [1, 2], ";
        let call = call_context(source, 0, source.encode_utf16().count()).unwrap();
        assert_eq!(call.name, "helper");
        assert_eq!(call.active_parameter, 3);
    }

    #[test]
    fn handles_crlf_documents_and_utf16_positions() {
        let source = "helper(\r\n  'text',\r\n  ";
        let call = call_context(source, 2, 2).unwrap();
        assert_eq!(call.name, "helper");
        assert_eq!(call.active_parameter, 1);
    }

    #[test]
    fn ignores_calls_in_comments_and_strings() {
        assert!(call_context("// helper(", 0, 9).is_none());
        assert!(call_context("def text = \"helper(\"", 0, 20).is_none());
    }

    #[test]
    fn display_signature_requires_type_evidence_and_marks_inference() {
        let unknown = json!({
            "name": "helper",
            "signature": "helper(String value)"
        });
        assert_eq!(display_signature(&unknown).as_deref(), Some("helper(value)"));

        let inferred = json!({
            "name": "helper",
            "signature": "helper(String value)",
            "fieldEvidence": {"signature": "inferred"}
        });
        assert_eq!(
            display_signature(&inferred).as_deref(),
            Some("helper(String value) (inferred)")
        );
    }

    #[test]
    fn parses_generic_and_named_parameters() {
        let parsed =
            split_parameters("helper(Map<String, Object> args, script: String, count = 1)")
                .unwrap();
        assert_eq!(
            parsed,
            vec![
                "Map<String, Object> args",
                "script: String",
                "count = 1"
            ]
        );
        assert_eq!(
            parsed_parameter(parsed[0], 0, true).label,
            "Map<String, Object> args"
        );
        assert_eq!(parsed_parameter(parsed[1], 1, true).label, "String script");
        assert_eq!(parsed_parameter(parsed[2], 2, false).label, "count");
    }
}
