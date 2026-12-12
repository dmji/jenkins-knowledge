# Groovy LSP parity fixtures

The curated corpus lives in `tests/groovy-lsp-parity/`. Its `cases.json` manifest is the source of truth for:

- Groovy version and source fixture paths;
- capability, operation, and zero-based UTF-16 cursor position;
- stable expected semantic tokens for the local server;
- upstream comparison status and an explanation whenever upstream output is not available;
- normalization rules for a future protocol-to-protocol comparison.

Fixtures cover completion, hover, definition, type definition, references, rename, signature help, workspace symbols, document highlights, imports/code actions, closures, inheritance, generics, traits, extension-method syntax, organize-imports syntax, Jenkinsfiles, and Shared Library source.

## Run locally

From the repository root:

```sh
cargo test --locked -p jenkins-knowledge groovy_lsp_parity_corpus_asserts_capability_expectations -- --nocapture
```

The normal `sh scripts/validate.sh` workflow runs this test as part of the workspace test suite, so pull requests receive the same deterministic checks in CI.

The test indexes fixture files as static Groovy documents and invokes the same semantic feature handlers used by the LSP. It never evaluates Groovy code, launches Jenkins, or executes project scripts.

## Upstream comparison status

The upstream server is not installed or provisioned in the default CI environment. Each case is therefore explicitly marked `not-run` with a reason; that state is not represented as a successful upstream comparison. Cases and expected local behavior remain active regression tests.

When a pinned upstream executable becomes available, an opt-in differential runner can consume the same manifest. It should normalize only unstable transport details (workspace URI roots, URI schemes, absolute offsets, and unordered collections). It must preserve symbol names, types, signatures, line/character positions, and semantic mismatches. Upstream-unavailable and incomparable cases must remain visible in reports rather than being silently skipped.
