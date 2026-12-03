# Groovy semantic model

A conservative static semantic layer over `groovy-syntax`. It builds lexical scopes, declarations, imports, source-ranged references, basic literal/constructor types, and overload candidates. It never executes Groovy. Dynamic and unresolved symbols remain unknown; ambiguous matches are represented explicitly.

Current limitations: type propagation is intentionally shallow, overload selection is candidate generation by arity rather than dynamic dispatch, and workspace-wide indexing is supplied by the LSP host rather than this crate.
