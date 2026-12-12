# Basic CodeNarc rules

This page summarizes the upstream Basic rules and evaluates whether their intent can be reproduced by a non-executing Rust analyzer. The upstream category contains 44 rules in the reviewed index. Names below are upstream identifiers; descriptions are concise paraphrases, not copied rule text.

Legend: **Implement** = syntax/local-flow evidence is usually enough; **Contextual** = requires stronger semantic/type evidence; **Defer** = not safe as a default diagnostic without additional evidence.

| Upstream rule | Intent | Scope / evidence | Assessment |
|---|---|---|---|
| `AssertWithinFinallyBlock` | Avoid an assertion masking an exception already propagating from a `try` block. | groovy / syntax | **Implement**; flag assertion statements inside finally blocks. |
| `AssignmentInConditional` | Catch accidental assignment where a boolean comparison was probably intended. | groovy / syntax | **Implement**; distinguish assignment expressions from equality operators and allow intentional idioms only through configuration. |
| `BigDecimalInstantiation` | Prefer Groovy's concise decimal literal syntax over explicit construction. | groovy / syntax | **Optional**; stylistic and sometimes required for explicit scale/constructor behavior. |
| `BitwiseOperatorInConditional` | Detect bitwise operators used where boolean operators may have been intended. | groovy / syntax + types | **Contextual**; Groovy coercion and overloaded operators make a syntax-only warning unreliable. |
| `BooleanGetBoolean` | Detect confusion between parsing a boolean string and reading a JVM system property. | groovy / symbols | **Implement** when the exact standard-library call is resolved; do not match arbitrary methods by name alone. |
| `BrokenNullCheck` | Catch null checks whose operator/operand arrangement cannot test the intended value. | groovy / syntax | **Implement** for structurally certain patterns. |
| `BrokenOddnessCheck` | Detect a common incorrect bitwise-based odd/even test. | groovy / syntax | **Implement** for exact recognized expression shapes. |
| `ClassForName` | Highlight reflective class loading, often undesirable or avoidable. | groovy / symbols | **Optional**; reflection may be intentional and class-loading risks depend on inputs. |
| `ComparisonOfTwoConstants` | Identify comparisons whose operands are both compile-time constants. | groovy / syntax | **Implement** for literals and provably constant expressions. |
| `ComparisonWithSelf` | Identify comparisons where both sides resolve to the same value/symbol. | groovy / symbols | **Implement** only when symbol identity is certain; do not compare text alone. |
| `ConstantAssertExpression` | Flag assertions whose condition is always true or false. | groovy / syntax + local flow | **Implement** for literal/constant expressions; do not evaluate arbitrary Groovy. |
| `ConstantIfExpression` | Flag conditional branches controlled by a constant condition. | groovy / syntax + local flow | **Implement** for provable constants; preserve compile-time and dynamic semantics. |
| `ConstantTernaryExpression` | Flag ternaries with a constant condition. | groovy / syntax + local flow | **Implement** for provable constants. |
| `DeadCode` | Find statements that cannot be reached after unconditional control flow. | groovy / control flow | **Implement** after a conservative control-flow model; avoid assuming dynamic calls throw/return. |
| `DoubleNegative` | Simplify redundant double negation. | groovy / syntax | **Optional**; readability/style preference and overloaded truth semantics need care. |
| `DuplicateCaseStatement` | Detect repeated case labels in one switch. | groovy / syntax + constants | **Implement** when labels are statically comparable; unknown expressions must not be conflated. |
| `DuplicateMapKey` | Detect repeated literal keys in a map literal, where later entries overwrite earlier ones. | groovy / syntax + constants | **Implement** for equivalent literal keys; computed keys need semantic evaluation and should be skipped. |
| `DuplicateSetValue` | Detect repeated literal values in a set literal. | groovy / syntax + constants | **Implement** only for statically equivalent literal values. |
| `EmptyCatchBlock` | Flag catch blocks that discard the caught exception and perform no action. | groovy / syntax | **Implement**; allow intentional suppression through comments/configuration. |
| `EmptyClass` | Flag class declarations with no meaningful members. | groovy / syntax | **Optional**; marker classes and generated framework types may be intentional. |
| `EmptyElseBlock` | Flag empty else branches. | groovy / syntax | **Implement**; low-risk structural check. |
| `EmptyFinallyBlock` | Flag finally blocks with no statements. | groovy / syntax | **Implement**; low-risk structural check. |
| `EmptyForStatement` | Flag loops with an empty body. | groovy / syntax | **Implement**; comments alone do not make a body meaningful. |
| `EmptyIfStatement` | Flag if branches with empty bodies. | groovy / syntax | **Implement**; distinguish an intentionally empty branch from parser recovery. |
| `EmptyInstanceInitializer` | Flag empty instance initializer blocks. | groovy / syntax | **Optional**; unusual construct, low priority. |
| `EmptyMethod` | Flag methods with no executable body. | groovy / syntax | **Optional**; abstract/native declarations and framework hooks require exclusions. |
| `EmptyStaticInitializer` | Flag empty static initializer blocks. | groovy / syntax | **Optional**; low priority. |
| `EmptySwitchStatement` | Flag switch statements with no cases or meaningful body. | groovy / syntax | **Implement**; ignore malformed/recovery trees. |
| `EmptySynchronizedStatement` | Flag synchronized blocks with no body. | groovy / syntax | **Implement**; low-risk structural check. |
| `EmptyTryBlock` | Flag try blocks that contain no statements. | groovy / syntax | **Implement**; a catch/finally-only construct should be assessed structurally. |
| `EmptyWhileStatement` | Flag while loops with empty bodies. | groovy / syntax | **Implement**; do not infer intent from comments. |
| `EqualsAndHashCode` | Check that equality and hash-code overrides are implemented consistently. | groovy / symbols + types | **Contextual**; requires recognizing overrides and comparing member behavior. |
| `EqualsOverloaded` | Catch an `equals` method overload that does not override the canonical object method. | groovy / symbols + types | **Contextual**; parameter type resolution is required. |
| `ExplicitGarbageCollection` | Flag explicit requests for garbage collection. | groovy / symbols | **Optional**; recognize exact `System.gc()`, but deployment-specific use may be intentional. |
| `ForLoopShouldBeWhileLoop` | Suggest replacing a for-loop whose update/condition shape is equivalent to while. | groovy / control flow | **Optional**; style-only transformation, not a correctness defect. |
| `HardCodedWindowsFileSeparator` | Flag Windows-specific path separators in source literals. | groovy / literals | **Optional**; paths may intentionally target Windows agents. |
| `HardCodedWindowsRootDirectory` | Flag hard-coded Windows drive roots. | groovy / literals | **Optional**; Jenkins agents may be platform-pinned. |
| `IntegerGetInteger` | Detect use of a system-property lookup API where integer parsing may have been intended. | groovy / symbols | **Contextual**; resolve the exact JDK method to avoid false positives. |
| `MultipleUnaryOperators` | Flag adjacent unary operators that are difficult to read or likely accidental. | groovy / syntax | **Optional**; Groovy operator overloading and valid constructs need examples before enabling. |
| `ParameterAssignmentInFilterClosure` | Catch reassignment of a filter closure parameter, which can obscure predicate intent. | groovy / syntax + symbols | **Contextual**; requires binding closure parameters and distinguishing shadowing. |
| `RandomDoubleCoercedToZero` | Detect a random floating-point value converted to an integer too early, yielding a constant zero in common cases. | groovy / symbols + types | **Contextual**; only report when the source method and coercion are resolved. |
| `RemoveAllOnSelf` | Detect collection removal using the same collection as the removal argument, which empties it. | groovy / symbols | **Contextual**; requires proving receiver/argument identity. |
| `ReturnFromFinallyBlock` | Flag return statements from finally blocks that suppress earlier returns/exceptions. | groovy / syntax | **Implement**; structurally reliable. |
| `ThrowExceptionFromFinallyBlock` | Flag throws from finally blocks that replace an exception already in flight. | groovy / syntax | **Implement**; structurally reliable. |

## Native implementation status

The initial implementation batches add these conservative diagnostics in `groovy-analysis::lint`:

- `groovy/duplicate-map-key` — duplicate exact literal keys within one map literal.
- `groovy/duplicate-switch-case` — duplicate exact literal labels within one switch block.
- `groovy/assignment-in-condition` — assignment expressions in if/while/do-while/for condition slots; for-loop init/update clauses are excluded.
- `groovy/constant-condition` — literal boolean conditions in if and ternary expressions; loop conditions are intentionally excluded.
- `groovy/unreachable-statement` — statements following direct return/throw/break/continue within the same block.
- `groovy/empty-catch` — catch clauses with no executable statements, including comment-only bodies.

Duplicate rules skip dynamic expressions and parser-recovery trees. Literal identity uses exact source spelling; numeric coercion and semantically equivalent alternate spellings are not inferred. Assignment checks report the operator token and skip closure bodies nested inside conditions. Constant-condition checks only recognize literal `true` and `false`; they do not model Groovy truthiness or evaluate expressions. Unreachable-statement analysis is block-local and does not infer exits from conditionals, switch branches, try/finally, or method calls. Empty-catch checks require only the catch body structure and do not assume that logging or rethrowing is always required.

## Recommended native rule IDs

The remaining IDs below are proposals, not implemented compatibility aliases:

- `groovy/assignment-in-condition`
- `groovy/duplicate-map-key`
- `groovy/duplicate-switch-case`
- `groovy/empty-catch`
- `groovy/dead-code`
- `groovy/return-from-finally`
- `groovy/throw-from-finally`
- `groovy/constant-condition`

Keep upstream names in metadata (for example `upstream: CodeNarc.AssignmentInConditional`) so rule mapping survives native ID evolution.

## Jenkins-specific caveats

- `HardCodedWindowsFileSeparator` and `HardCodedWindowsRootDirectory` should not be enabled as universal Jenkins warnings: agent operating systems are deployment-specific.
- A Pipeline `sh`/ `bat` step's script argument is not Groovy source. Do not lint shell/batch text as Groovy.
- Empty Pipeline closures can be deliberate extension points; generic empty-block rules must be scoped carefully.
- Groovy's truthiness, operator overloading, dynamic properties, and GString interpolation limit what can be proved without type/runtime information.

## Sources

- [CodeNarc Basic rules](https://codenarc.org/codenarc-rules-basic.html)
- [CodeNarc category index](https://codenarc.org/codenarc-rule-index.html)
