//! Conservative, syntax-aware Groovy source formatting.
//!
//! The formatter operates on Tree-sitter leaf tokens and never evaluates source.
//! It refuses parser-recovery trees rather than risking changes to malformed code.

use crate::{GroovyDocument, PositionEncoding};

/// Formatting options shared by CLI and editor integrations.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FormatOptions {
    /// Number of spaces per indentation level.
    pub indent_width: usize,
    /// Use tabs instead of spaces.
    pub use_tabs: bool,
    /// Use CRLF instead of LF for generated line breaks.
    pub crlf: bool,
}

impl Default for FormatOptions {
    fn default() -> Self {
        Self {
            indent_width: 4,
            use_tabs: false,
            crlf: false,
        }
    }
}

/// Format a syntactically complete Groovy document.
pub fn format_groovy(source: &str, options: &FormatOptions) -> Result<String, String> {
    let document = GroovyDocument::new(source, PositionEncoding::Utf16)?;
    if document.has_errors() {
        return Err("cannot format Groovy source with syntax errors".into());
    }

    let mut tokens = document
        .nodes()
        .into_iter()
        .filter(|node| node.children.is_empty() && node.range.bytes.start < node.range.bytes.end)
        .collect::<Vec<_>>();
    tokens.sort_by_key(|node| node.range.bytes.start);

    let newline = if options.crlf { "\r\n" } else { "\n" };
    let unit = if options.use_tabs {
        "\t".to_owned()
    } else {
        " ".repeat(options.indent_width)
    };
    let mut output = String::with_capacity(source.len());
    let mut depth = 0usize;
    let mut parens = 0usize;
    let mut previous = "";
    let mut previous_end = 0usize;
    let mut line_start = true;

    for (index, token) in tokens.iter().enumerate() {
        let text = &source[token.range.bytes.clone()];
        let next = tokens
            .get(index + 1)
            .map(|node| &source[node.range.bytes.clone()])
            .unwrap_or("");
        if text.is_empty() {
            continue;
        }

        let gap = &source[previous_end..token.range.bytes.start];
        if !line_start && text != "}" && (gap.contains('\n') || gap.contains('\r')) {
            push_newline(&mut output, newline);
            line_start = true;
        }

        if is_line_comment(text) {
            if !line_start {
                push_space(&mut output);
            }
            write_indent(&mut output, depth, &unit, &mut line_start);
            output.push_str(text);
            push_newline(&mut output, newline);
            line_start = true;
            previous = text;
            previous_end = token.range.bytes.end;
            continue;
        }
        if is_block_comment(text) {
            if !line_start && !ends_with_space(&output) {
                push_space(&mut output);
            }
            write_indent(&mut output, depth, &unit, &mut line_start);
            output.push_str(text);
            push_space(&mut output);
            line_start = false;
            previous = text;
            previous_end = token.range.bytes.end;
            continue;
        }

        match text {
            "{" => {
                if !line_start
                    && !ends_with_space(&output)
                    && !matches!(previous, "(" | "[" | ".")
                {
                    push_space(&mut output);
                }
                write_indent(&mut output, depth, &unit, &mut line_start);
                output.push('{');
                push_newline(&mut output, newline);
                depth += 1;
                line_start = true;
            }
            "}" => {
                trim_spaces(&mut output);
                if !line_start {
                    push_newline(&mut output, newline);
                }
                depth = depth.saturating_sub(1);
                write_indent(&mut output, depth, &unit, &mut line_start);
                output.push('}');
                line_start = false;
                if !matches!(next, ")" | "]" | "," | "." | ";" | "") {
                    push_newline(&mut output, newline);
                    line_start = true;
                }
            }
            "(" => {
                if is_control_keyword(previous) && !line_start {
                    push_space(&mut output);
                }
                write_indent(&mut output, depth, &unit, &mut line_start);
                output.push('(');
                parens += 1;
            }
            ")" => {
                trim_spaces(&mut output);
                output.push(')');
                parens = parens.saturating_sub(1);
                line_start = false;
            }
            "[" => {
                write_indent(&mut output, depth, &unit, &mut line_start);
                output.push('[');
            }
            "]" => {
                trim_spaces(&mut output);
                output.push(']');
                line_start = false;
            }
            "." | "?." | "*." | ".@" => {
                trim_spaces(&mut output);
                output.push_str(text);
                line_start = false;
            }
            "," => {
                trim_spaces(&mut output);
                output.push(',');
                if !next.is_empty() && next != "]" && next != "}" {
                    push_space(&mut output);
                }
                line_start = false;
            }
            ";" => {
                trim_spaces(&mut output);
                output.push(';');
                if parens == 0 {
                    push_newline(&mut output, newline);
                    line_start = true;
                } else {
                    push_space(&mut output);
                    line_start = false;
                }
            }
            ":" => {
                trim_spaces(&mut output);
                output.push(':');
                push_space(&mut output);
                line_start = false;
            }
            _ if is_operator(text) => {
                trim_spaces(&mut output);
                push_space(&mut output);
                output.push_str(text);
                push_space(&mut output);
                line_start = false;
            }
            _ => {
                if needs_word_separator(previous, text) && !line_start {
                    push_space(&mut output);
                }
                write_indent(&mut output, depth, &unit, &mut line_start);
                output.push_str(text);
                line_start = false;
            }
        }
        previous = text;
        previous_end = token.range.bytes.end;
    }

    trim_spaces(&mut output);
    while output.ends_with('\n') || output.ends_with('\r') {
        output.pop();
    }
    if !output.is_empty() {
        output.push_str(newline);
    }
    Ok(output)
}

fn is_line_comment(text: &str) -> bool {
    text.starts_with("//")
}

fn is_block_comment(text: &str) -> bool {
    text.starts_with("/*")
}

fn is_control_keyword(value: &str) -> bool {
    matches!(
        value,
        "if" | "for" | "while" | "switch" | "catch" | "synchronized"
    )
}

fn is_operator(value: &str) -> bool {
    matches!(
        value,
        "="
            | "+"
            | "-"
            | "*"
            | "/"
            | "%"
            | "=="
            | "!="
            | "==="
            | "!=="
            | "<"
            | ">"
            | "<="
            | ">="
            | "&&"
            | "||"
            | "!"
            | "?"
            | "?:="
            | "+="
            | "-="
            | "*="
            | "/="
            | "->"
            | "as"
            | "in"
            | "|>"
            | "&"
            | "|"
            | "^"
            | "<<"
            | ">>"
            | ">>>"
            | "??"
    )
}

fn needs_word_separator(previous: &str, current: &str) -> bool {
    if previous.is_empty() {
        return false;
    }
    let previous_word = previous.chars().last().is_some_and(is_word_char);
    let current_word = current.chars().next().is_some_and(is_word_char);
    (previous_word && current_word)
        || (matches!(previous, ")" | "]") && current_word)
        || (previous == "}" && current_word)
}

fn is_word_char(character: char) -> bool {
    character.is_alphanumeric() || character == '_' || character == '$' || character == '\''
}

fn write_indent(output: &mut String, depth: usize, unit: &str, line_start: &mut bool) {
    if *line_start {
        for _ in 0..depth {
            output.push_str(unit);
        }
        *line_start = false;
    }
}

fn push_space(output: &mut String) {
    if !output.is_empty()
        && !ends_with_space(output)
        && !output.ends_with('\n')
        && !output.ends_with('\r')
    {
        output.push(' ');
    }
}

fn push_newline(output: &mut String, newline: &str) {
    trim_spaces(output);
    if !output.is_empty() && !output.ends_with('\n') && !output.ends_with('\r') {
        output.push_str(newline);
    }
}

fn trim_spaces(output: &mut String) {
    while output.ends_with(' ') || output.ends_with('\t') {
        output.pop();
    }
}

fn ends_with_space(output: &str) -> bool {
    output.ends_with(' ') || output.ends_with('\t')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_blocks_and_is_idempotent() {
        let source = "pipeline{agent any\nstages{stage('Build'){steps{sh 'make'}}}}";
        let formatted = format_groovy(source, &FormatOptions::default()).unwrap();
        assert!(formatted.contains("pipeline {\n"));
        assert!(formatted.contains("    agent any"));
        assert_eq!(
            format_groovy(&formatted, &FormatOptions::default()).unwrap(),
            formatted
        );
    }

    #[test]
    fn preserves_statement_line_breaks() {
        let formatted =
            format_groovy("def first = 1\ndef second = 2", &FormatOptions::default()).unwrap();
        assert!(formatted.contains("1\n"));
        assert!(formatted.contains("def second"));
    }

    #[test]
    fn preserves_comments_and_string_literals() {
        let source = "def text='a  b' // keep spacing\nprintln text\n";
        let formatted = format_groovy(source, &FormatOptions::default()).unwrap();
        assert!(formatted.contains("'a  b'"));
        assert!(formatted.contains("// keep spacing"));
    }

    #[test]
    fn malformed_source_is_not_rewritten() {
        assert!(format_groovy("def value = (", &FormatOptions::default()).is_err());
    }

    #[test]
    fn supports_tabs_and_crlf() {
        let formatted = format_groovy(
            "class Example{void run(){println 'ok'}}",
            &FormatOptions {
                indent_width: 2,
                use_tabs: true,
                crlf: true,
            },
        )
        .unwrap();
        assert!(formatted.contains("\r\n\t"));
    }
}
