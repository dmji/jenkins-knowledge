//! Tree-sitter-backed Groovy syntax frontend.
//!
//! This crate deliberately exposes owned syntax metadata rather than Tree-sitter
//! types so semantic analysis can evolve independently of the parser backend.

pub mod formatter;

use std::ops::Range;

use dekobon_tree_sitter_groovy::LANGUAGE;
use tree_sitter::{InputEdit, Parser, Point, Tree};

/// LSP position encoding negotiated with the client.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum PositionEncoding {
    /// UTF-16 code units (the LSP default).
    #[default]
    Utf16,
    /// UTF-8 code units.
    Utf8,
    /// Unicode scalar values.
    Utf32,
}

/// A zero-based line and character position.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TextPosition {
    pub line: u32,
    pub character: u32,
}

/// A half-open source range, measured in UTF-8 bytes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SyntaxRange {
    pub bytes: Range<usize>,
    pub start: TextPosition,
    pub end: TextPosition,
}

/// Owned information about one syntax node.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SyntaxNode {
    pub kind: String,
    pub range: SyntaxRange,
    pub named: bool,
    pub error: bool,
    pub missing: bool,
    /// Index of the parent in the preorder node list.
    pub parent: Option<usize>,
    /// Indices of direct children in the preorder node list.
    pub children: Vec<usize>,
    /// Grammar field name assigned by the parent, when present.
    pub field_name: Option<String>,
}

/// A recoverable parser diagnostic.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SyntaxDiagnostic {
    pub message: String,
    pub range: SyntaxRange,
}

/// A parsed Groovy document with incremental edit support.
pub struct GroovyDocument {
    source: String,
    tree: Tree,
    encoding: PositionEncoding,
}

impl GroovyDocument {
    /// Parse a new document using the selected LSP position encoding.
    pub fn new(source: impl Into<String>, encoding: PositionEncoding) -> Result<Self, String> {
        let source = source.into();
        let tree = parse_tree(&source, None)?;
        Ok(Self {
            source,
            tree,
            encoding,
        })
    }

    /// Current source text.
    pub fn source(&self) -> &str {
        &self.source
    }

    /// Replace the complete document.
    pub fn replace(&mut self, source: impl Into<String>) -> Result<(), String> {
        let source = source.into();
        self.tree = parse_tree(&source, None)?;
        self.source = source;
        Ok(())
    }

    /// Apply a UTF-8 byte-range edit and incrementally reparse the document.
    ///
    /// Both offsets must be valid UTF-8 character boundaries.
    pub fn edit(&mut self, range: Range<usize>, replacement: &str) -> Result<(), String> {
        if range.start > range.end
            || range.end > self.source.len()
            || !self.source.is_char_boundary(range.start)
            || !self.source.is_char_boundary(range.end)
        {
            return Err("edit range is not a valid UTF-8 byte range".into());
        }

        let start_position = point_for_byte(&self.source, range.start);
        let old_end_position = point_for_byte(&self.source, range.end);
        let new_end_position = advance_point(start_position, replacement);
        let new_end_byte = range.start + replacement.len();

        self.tree.edit(&InputEdit {
            start_byte: range.start,
            old_end_byte: range.end,
            new_end_byte,
            start_position,
            old_end_position,
            new_end_position,
        });

        self.source.replace_range(range, replacement);
        self.tree = parse_tree(&self.source, Some(&self.tree))?;
        Ok(())
    }

    /// Flatten the syntax tree in preorder into stable, owned node metadata.
    pub fn nodes(&self) -> Vec<SyntaxNode> {
        let root = self.tree.root_node();
        let mut result = vec![syntax_node(self, root, None, None)];
        let mut stack = vec![(root, 0usize)];
        while let Some((node, parent_index)) = stack.pop() {
            let mut children = Vec::new();
            for child_index in 0..node.child_count() {
                let Some(child) = node.child(child_index) else {
                    continue;
                };
                let index = result.len();
                let field_name = node.field_name_for_child(child_index).map(str::to_owned);
                result.push(syntax_node(self, child, Some(parent_index), field_name));
                children.push(index);
                stack.push((child, index));
            }
            result[parent_index].children = children;
        }
        result
    }

    /// Return parser errors and missing-token diagnostics without rejecting the tree.
    pub fn diagnostics(&self) -> Vec<SyntaxDiagnostic> {
        let mut diagnostics = Vec::new();
        let mut stack = vec![self.tree.root_node()];
        while let Some(node) = stack.pop() {
            if node.is_error() || node.is_missing() {
                diagnostics.push(SyntaxDiagnostic {
                    message: if node.is_missing() {
                        format!("missing {}", node.kind())
                    } else {
                        "unexpected syntax".into()
                    },
                    range: self.range(node.byte_range()),
                });
                // An ERROR node can contain several recovered descendants. Reporting
                // only the outer range avoids producing a diagnostic storm.
                continue;
            }
            for index in (0..node.child_count()).rev() {
                if let Some(child) = node.child(index) {
                    stack.push(child);
                }
            }
        }
        diagnostics
    }

    /// Whether the root syntax node contains parser recovery errors.
    pub fn has_errors(&self) -> bool {
        self.tree.root_node().has_error()
    }

    fn range(&self, bytes: Range<usize>) -> SyntaxRange {
        SyntaxRange {
            start: byte_to_position(&self.source, bytes.start, self.encoding),
            end: byte_to_position(&self.source, bytes.end, self.encoding),
            bytes,
        }
    }

    #[cfg(test)]
    fn debug_tree(&self) -> String {
        self.tree.root_node().to_sexp()
    }
}

fn syntax_node(
    document: &GroovyDocument,
    node: tree_sitter::Node<'_>,
    parent: Option<usize>,
    field_name: Option<String>,
) -> SyntaxNode {
    SyntaxNode {
        kind: node.kind().to_owned(),
        range: document.range(node.byte_range()),
        named: node.is_named(),
        error: node.is_error(),
        missing: node.is_missing(),
        parent,
        children: Vec::new(),
        field_name,
    }
}

fn parse_tree(source: &str, old_tree: Option<&Tree>) -> Result<Tree, String> {
    let mut parser = Parser::new();
    parser
        .set_language(&LANGUAGE.into())
        .map_err(|error| error.to_string())?;
    parser
        .parse(source, old_tree)
        .ok_or_else(|| "Groovy parser cancelled".to_owned())
}

fn point_for_byte(source: &str, byte: usize) -> Point {
    let prefix = &source[..byte];
    let row = prefix.bytes().filter(|byte| *byte == b'\n').count();
    let column = prefix.rsplit('\n').next().unwrap_or("").len();
    Point::new(row, column)
}

fn advance_point(start: Point, text: &str) -> Point {
    let lines = text.split('\n').collect::<Vec<_>>();
    if lines.len() == 1 {
        Point::new(start.row, start.column + text.len())
    } else {
        Point::new(start.row + lines.len() - 1, lines.last().unwrap().len())
    }
}

/// Convert a UTF-8 byte offset into the negotiated LSP position.
pub fn byte_to_position(source: &str, byte: usize, encoding: PositionEncoding) -> TextPosition {
    let byte = byte.min(source.len());
    let boundary = (0..=byte)
        .rev()
        .find(|index| source.is_char_boundary(*index))
        .unwrap_or(0);
    let prefix = &source[..boundary];
    let line = prefix.bytes().filter(|value| *value == b'\n').count();
    let line_text = prefix.rsplit('\n').next().unwrap_or("");
    let character = match encoding {
        PositionEncoding::Utf8 => line_text.len(),
        PositionEncoding::Utf16 => line_text.encode_utf16().count(),
        PositionEncoding::Utf32 => line_text.chars().count(),
    };
    TextPosition {
        line: line as u32,
        character: character as u32,
    }
}

/// Convert an LSP position into a UTF-8 byte offset. Out-of-range positions clamp to line end.
pub fn position_to_byte(source: &str, position: TextPosition, encoding: PositionEncoding) -> usize {
    let line_start = if position.line == 0 {
        0
    } else {
        source
            .match_indices('\n')
            .nth((position.line - 1) as usize)
            .map(|(index, _)| index + 1)
            .unwrap_or(source.len())
    };
    let line_end = source[line_start..]
        .find('\n')
        .map(|offset| line_start + offset)
        .unwrap_or(source.len());
    let line = &source[line_start..line_end];
    let mut units = 0u32;
    for (offset, character) in line.char_indices() {
        if units >= position.character {
            return line_start + offset;
        }
        units += match encoding {
            PositionEncoding::Utf8 => character.len_utf8() as u32,
            PositionEncoding::Utf16 => character.len_utf16() as u32,
            PositionEncoding::Utf32 => 1,
        };
        if units > position.character {
            return line_start + offset;
        }
    }
    line_end
}

#[cfg(test)]
mod tests {
    use super::*;

    const JENKINSFILE: &str =
        include_str!("../../../tests/fixtures/groovy-parser-spike/Jenkinsfile");
    const SHARED_LIBRARY: &str =
        include_str!("../../../tests/fixtures/groovy-parser-spike/SharedLibrary.groovy");
    const INCOMPLETE: &str =
        include_str!("../../../tests/fixtures/groovy-parser-spike/incomplete-buffer.groovy");

    #[test]
    fn complete_fixtures_parse_without_recovery_errors() {
        for source in [JENKINSFILE, SHARED_LIBRARY] {
            let document = GroovyDocument::new(source, PositionEncoding::Utf16).unwrap();
            assert!(!document.has_errors(), "{}", document.debug_tree());
            assert!(document.diagnostics().is_empty());
        }
    }

    #[test]
    fn incomplete_buffer_keeps_a_useful_tree_and_ranges() {
        let document = GroovyDocument::new(INCOMPLETE, PositionEncoding::Utf16).unwrap();
        assert!(!document.nodes().is_empty());
        assert!(!document.diagnostics().is_empty());
        assert!(document
            .nodes()
            .iter()
            .all(|node| node.range.bytes.end <= INCOMPLETE.len()));
    }

    #[test]
    fn position_encodings_round_trip_non_ascii_text() {
        let source = "a😀é\nsecond";
        let byte = "a😀".len();
        let utf16 = byte_to_position(source, byte, PositionEncoding::Utf16);
        let utf8 = byte_to_position(source, byte, PositionEncoding::Utf8);
        let utf32 = byte_to_position(source, byte, PositionEncoding::Utf32);
        assert_eq!(utf16.character, 3);
        assert_eq!(utf8.character, 5);
        assert_eq!(utf32.character, 2);
        assert_eq!(
            position_to_byte(source, utf16, PositionEncoding::Utf16),
            byte
        );
        assert_eq!(position_to_byte(source, utf8, PositionEncoding::Utf8), byte);
        assert_eq!(
            position_to_byte(source, utf32, PositionEncoding::Utf32),
            byte
        );
        let second_line = TextPosition {
            line: 1,
            character: 3,
        };
        assert_eq!(
            position_to_byte(source, second_line, PositionEncoding::Utf16),
            source.find("ond").unwrap()
        );
    }

    #[test]
    fn syntax_nodes_expose_exact_byte_and_lsp_ranges() {
        let source = "def name = 'x'\n";
        let document = GroovyDocument::new(source, PositionEncoding::Utf16).unwrap();
        let name = document
            .nodes()
            .into_iter()
            .find(|node| node.kind == "identifier" && &source[node.range.bytes.clone()] == "name")
            .expect("name identifier");
        assert_eq!(name.range.bytes, 4..8);
        assert_eq!(
            name.range.start,
            TextPosition {
                line: 0,
                character: 4
            }
        );
        assert_eq!(
            name.range.end,
            TextPosition {
                line: 0,
                character: 8
            }
        );
    }

    #[test]
    fn incremental_edit_matches_fresh_parse() {
        let mut incremental =
            GroovyDocument::new("def name = 'old'\nprintln name\n", PositionEncoding::Utf16)
                .unwrap();
        let start = incremental.source().find("old").unwrap();
        incremental.edit(start..start + 3, "new").unwrap();
        let fresh = GroovyDocument::new(incremental.source(), PositionEncoding::Utf16).unwrap();
        assert_eq!(incremental.debug_tree(), fresh.debug_tree());
    }

    #[test]
    fn invalid_utf8_edit_range_is_rejected() {
        let mut document = GroovyDocument::new("def value = 'é'", PositionEncoding::Utf16).unwrap();
        assert!(document.edit(13..14, "x").is_err());
    }
}
