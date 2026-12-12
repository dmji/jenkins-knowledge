# Groovy syntax frontend

This crate provides a parser-only Groovy frontend for Jenkins Knowledge. It does not execute Groovy, start a JVM, compile scripts, or provide debugging.

## Backend

The parser uses `dekobon-tree-sitter-groovy` 0.7.0 with Tree-sitter 0.27.2. The grammar is Apache-2.0 licensed. The grammar is a syntax frontend, not a complete versioned Groovy compiler; callers should treat parser recovery nodes as diagnostics and retain Jenkins-specific semantic checks separately.

## API

`GroovyDocument` owns source text and an incremental syntax tree. It exposes owned `SyntaxNode` and `SyntaxDiagnostic` values, so Tree-sitter types do not leak into semantic analysis. Edits use UTF-8 byte ranges; LSP conversion helpers support UTF-8, UTF-16, and UTF-32 position encodings.

Incomplete editor buffers are retained as syntax trees. Parser errors and missing tokens are returned as recoverable diagnostics.

## Formatting

The `formatter` module exposes `format_groovy(source, &FormatOptions)`. It formats complete Groovy documents without executing them, preserves token text (including comments and string literals), and rejects parser-recovery trees instead of rewriting malformed source. Options control indentation width, tabs, and LF/CRLF output. The formatter is shared by the CLI and LSP; callers should keep formatting opt-in and avoid replacing files unless the user explicitly requests it.
