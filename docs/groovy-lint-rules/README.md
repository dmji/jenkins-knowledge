# Groovy lint rule catalog

This directory tracks upstream [CodeNarc](https://codenarc.org/) as a requirements and comparison source for the native Rust linter. It is not a promise of compatibility and does not introduce a CodeNarc/JVM dependency.

## Upstream baseline

- References: [CodeNarc Rule Index](https://codenarc.org/codenarc-rule-index.html) and [alphabetical index](https://codenarc.org/codenarc-rule-index-by-name.html).
- Snapshot reviewed: 2026-12-12; the listed rule set corresponds to the CodeNarc 4.0.0-era published index.
- The upstream index reports **406 rules**. The catalog now accounts for all 406 identifiers in the published category/name indexes; this is not the number implemented by jenkins-knowledge.
- CodeNarc's own descriptions and configurable behavior remain authoritative; this catalog paraphrases rule intent and adds implementation assessments.

The upstream index groups rules into Basic, Braces, Comments, Concurrency, Convention, Design, DRY, Enhanced, Exceptions, Formatting, Generic, Grails, Groovyism, Imports, JDBC, Jenkins, JUnit/Spock, Logging, Naming, Security, Serialization, Size/Complexity, Unnecessary, and Unused. Jenkins contains CPS- and serialization-related checks that generic Groovy lint tools cannot replace with ordinary syntax rules. The CodeNarc 4.1.0 changelog is still marked TODO and lists additional planned rules; those are tracked separately and are not included in this 4.0.0-era inventory.

## Rule group documents

- [Basic rules](basic.md) — likely defects, suspicious constructs, and correctness checks.
- [Imports and unused-code rules](imports-unused.md) — imports, dead declarations, and symbol-use analysis.
- [Formatting, convention, and naming rules](style.md) — formatter responsibilities and configurable style policy.
- [Jenkins CPS rules](jenkins-cps.md) — Jenkins-specific continuation-passing and serialization constraints.
- [Security, concurrency, and exception rules](risk-rules.md) — risky APIs, synchronization, and exception-handling patterns.
- [Design, Groovyism, logging, and complexity rules](design-groovyism.md) — design smells, Groovy idioms, logging conventions, and source metrics.
- [Generic, comments, serialization, and unnecessary rules](generic-comments-serialization.md) — configurable governance, documentation quality, serialization contracts, and safe simplifications.
- [Grails, JDBC, JUnit, and Spock rules](framework-rules.md) — framework-specific checks and explicit activation requirements.

The first documentation pass covers the high-value source-analysis groups and explicitly separates Jenkins CPS from general Groovy semantics. The remaining catalog work is lower-priority or depends on external framework/metric inputs.\n\nRemaining upstream groups to assess: Braces (covered by formatting), Comments, Design, DRY, Enhanced, Generic, Grails, Groovyism, JDBC, JUnit/Spock, Logging, Serialization, Size/Complexity, and Unnecessary. Some are framework-specific, depend on bytecode/coverage/classpath, or need further rule-by-rule review before an implementation commitment.

## Classification vocabulary

Each rule is assessed using these dimensions:

- **Scope**: `groovy` (any Groovy source), `jenkinsfile` (Pipeline script), `shared-library` (verified library source), or `framework` (JUnit/Spock/Grails/JDBC-specific).
- **Evidence**: `syntax` (AST/token pattern), `symbols` (local declarations/references), `types` (resolved types or signatures), `package` (selected Knowledge Package), or `external` (runtime, bytecode, coverage, or framework metadata).
- **Disposition**:
  - **Implement** — reliable with syntax/local semantic evidence.
  - **Contextual** — useful only with resolved types, Jenkins metadata, or a verified package.
  - **Formatter** — belongs to formatting rather than lint diagnostics.
  - **Optional** — subjective convention, configurable policy, or framework-specific rule.
  - **Defer** — requires evidence unavailable to the static analyzer or is too prone to false positives.

## Implementation principles

1. Preserve uncertainty. Dynamic dispatch, metaprogramming, runtime-generated methods, and unresolved receiver types must not become definite errors.
2. Keep generic Groovy rules separate from Jenkins rules. Ordinary `.groovy` files must not receive Pipeline/CPS diagnostics merely because the parser recognizes Groovy.
3. Treat Jenkins CPS as its own analysis domain. CPS checks require call-graph and serialization reasoning, and some findings depend on Jenkins/plugin versions; they must not be approximated as generic Groovy rules.
4. Separate diagnostics from automatic fixes. A rule is not auto-fixable merely because a textual replacement looks plausible. Fixes must preserve semantics and be tested for idempotence.
5. Give native rules stable IDs independent of CodeNarc class names. Keep an explicit upstream mapping so parity progress remains measurable.
6. Do not silently import CodeNarc defaults. Presets and rule severities are user policy; the native tool should document its own defaults and configuration.

## Initial high-confidence implementation order

1. Parser diagnostics (already part of the Groovy syntax layer).
2. Duplicate map keys and duplicate switch cases where equality is syntactically obvious.
3. Assignment in conditional expressions.
4. Constant conditions and unreachable/dead statements only where control flow is locally provable.
5. Empty catch blocks and suspicious exception swallowing.
6. Duplicate/unused imports and unused local declarations, with conservative scope resolution.
7. Formatting and whitespace checks through the shared formatter, not duplicate lint diagnostics.
8. Jenkins CPS checks only after Jenkins source scoping, method resolution, and package/type metadata are available.

The ordering intentionally favors low-false-positive checks over matching the full upstream rule count.

## Upstream references

- [Rule index by category](https://codenarc.org/codenarc-rule-index.html)
- [Rule index by name](https://codenarc.org/codenarc-rule-index-by-name.html)
- [Configuring rules, suppressions, and properties](https://codenarc.org/codenarc-configuring-rules.html)
- [Creating custom rules and rulesets](https://codenarc.org/codenarc-creating-rule.html)
- [npm-groovy-lint](https://github.com/nvuillam/npm-groovy-lint)
