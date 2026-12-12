# CodeNarc generic, comments, serialization, and unnecessary rules

This page records the remaining general-purpose CodeNarc groups that can be assessed without assuming Grails, JDBC, JUnit, or Spock. Several groups are configurable governance rules or style preferences, not universally valid diagnostics.

## Generic rules

CodeNarc's Generic rules are intentionally inactive until the user supplies policy configuration. They are templates for project-specific constraints rather than a portable default ruleset.

| Upstream rule | Intent | Native assessment |
|---|---|---|
| IllegalClassMember | Restrict or allow field/property/method modifiers for selected classes/files. | Implement as configurable policy over declarations; requires explicit target selectors and modifier sets. |
| IllegalClassReference | Prohibit references to configured fully qualified class names. | Contextual; needs import/type resolution and glob matching. |
| IllegalPackageReference | Prohibit references to configured packages. | Contextual; needs resolved package/type identity. |
| IllegalRegex | Prohibit configured regular-expression patterns in source. | Optional policy; token-aware matching and regex syntax support required. |
| IllegalString | Prohibit configured string values/patterns. | Optional policy; match literal values, not arbitrary source text. |
| IllegalSubclass | Prohibit extending configured class names. | Contextual; requires resolved superclass identity. |
| RequiredRegex | Require configured regex patterns in source. | Optional governance policy; token-aware and file-scoped. |
| RequiredString | Require configured literal text in a source file. | Optional governance policy; file-based and not a semantic rule. |
| StatelessClass | Require selected classes to avoid mutable non-final fields. | Contextual; requires explicit class/file selectors and field type/mutability reasoning. |

**Implementation note:** generic rules should be modeled as user-supplied policy, not hard-coded recommended lint defaults. Configuration must make target scope and matching semantics explicit.

## Comments rules

| Upstream rule | Intent | Native assessment |
|---|---|---|
| ClassJavadoc | Require Javadoc before selected class/interface declarations. | Optional documentation policy; account for script classes and multiple top-level declarations. |
| JavadocConsecutiveEmptyLines | Remove repeated empty lines inside Javadoc. | Formatter. |
| JavadocEmptyAuthorTag | Flag empty @author tags. | Optional documentation quality check. |
| JavadocEmptyExceptionTag | Flag empty @throws/@exception descriptions. | Optional documentation quality check. |
| JavadocEmptyFirstLine | Flag Javadoc whose first content line is empty. | Formatter. |
| JavadocEmptyLastLine | Flag Javadoc whose last content line is empty. | Formatter. |
| JavadocEmptyParamTag | Flag @param tags with no description. | Optional documentation quality check. |
| JavadocEmptyReturnTag | Flag @return tags with no description. | Optional documentation quality check. |
| JavadocEmptySeeTag | Flag @see tags with no target/description. | Optional documentation quality check. |
| JavadocEmptySinceTag | Flag @since tags with no value. | Optional documentation quality check. |
| JavadocEmptyThrowsTag | Flag @throws/@exception tags with no exception type. | Optional documentation quality check. |
| JavadocEmptyVersionTag | Flag @version tags with no value. | Optional documentation quality check. |
| JavadocMissingExceptionDescription | Require descriptions on exception tags. | Optional documentation quality check. |
| JavadocMissingParamDescription | Require descriptions on parameter tags. | Optional documentation quality check. |
| JavadocMissingThrowsDescription | Require descriptions on throws tags. | Optional documentation quality check. |
| SpaceAfterCommentDelimiter | Require a space after line/block comment delimiters where applicable. | Formatter; preserve comment syntax and URLs. |
| SpaceBeforeCommentDelimiter | Enforce configured spacing before comment delimiters. | Formatter/style policy. |

Comment checks should never rewrite comment content automatically beyond safe whitespace normalization. Documentation requirements are opt-in because many Jenkinsfiles and small scripts intentionally have minimal Javadoc.

## Serialization rules

| Upstream rule | Intent | Native assessment |
|---|---|---|
| EnumCustomSerializationIgnored | Detect serialization hooks/fields on enums that the JVM ignores. | Contextual; requires enum declaration and exact hook/member names. |
| NonSerializableFieldInSerializableClass | Find non-serializable fields in Serializable classes. | Contextual; requires type hierarchy/classpath evidence. |
| SerialPersistentFields | Require serialPersistentFields to be private static final ObjectStreamField[]. | Implement when the class and field type are resolved. |
| SerialVersionUID | Require serialVersionUID to have the expected private static final long shape. | Implement as a declaration check with exact type/modifiers. |
| SerializableClassMustDefineSerialVersionUID | Require explicit serialVersionUID on Serializable classes. | Contextual policy; verify actual Serializable inheritance and generated/enum exceptions. |

Serialization checks overlap with Jenkins CPS rules but are not identical. Generic Java serialization applies to Serializable classes; CPS serialization applies to values retained by Pipeline continuations and may include local variables/parameters. Keep the two diagnostic domains separate.

## Unnecessary rules

These rules mostly suggest simplifications. They should not automatically produce errors, and automated fixes must prove equivalence for Groovy truthiness, operator overloading, evaluation order, and dynamic dispatch.

| Upstream rule | Intent | Native assessment |
|---|---|---|
| AddEmptyString | Avoid concatenating an empty string solely to coerce another value to String. | Optional; type and overload semantics matter. |
| ConsecutiveLiteralAppends | Combine chained append calls with literal arguments. | Optional; preserve builder/writer overload behavior. |
| ConsecutiveStringConcatenation | Collapse adjacent literal string concatenations. | Formatter/optional; preserve GString interpolation and evaluation order. |
| UnnecessaryBigDecimalInstantiation | Prefer decimal literals to trivial BigDecimal construction. | Optional; scale/precision and constructor overloads matter. |
| UnnecessaryBigIntegerInstantiation | Prefer integer literals to trivial BigInteger construction. | Optional; preserve numeric type and range. |
| UnnecessaryBooleanExpression | Remove redundant boolean operations with constants/literals. | Implement only for provably constant expressions; Groovy truthiness is not Java boolean conversion. |
| UnnecessaryBooleanInstantiation | Avoid redundant Boolean constructors/valueOf calls for constants. | Contextual; exact constructor/method resolution. |
| UnnecessaryCallForLastElement | Replace verbose last-element indexing with idiomatic last()/negative index. | Optional; arrays/lists and custom getAt semantics differ. |
| UnnecessaryCallToSubstring | Detect substring calls that can be expressed more simply. | Optional; require exact argument/value proof. |
| UnnecessaryCast | Remove casts that do not change the type/value. | Contextual; dynamic dispatch and coercion casts must be preserved. |
| UnnecessaryCatchBlock | Remove catch blocks that only rethrow the original exception. | Implement for exact rethrow structure and no intervening behavior. |
| UnnecessaryCollectCall | Replace simple collect calls with spread operator syntax. | Optional; requires receiver/closure equivalence. |
| UnnecessaryCollectionCall | Remove collection calls whose result/effect is provably redundant. | Implement only for exact self-argument patterns and known collection behavior. |
| UnnecessaryConstructor | Remove empty public no-argument constructors that only call super(). | Optional; annotations/framework construction hooks may make them meaningful. |
| UnnecessaryDefInFieldDeclaration | Remove redundant def when a field already has modifiers or a type. | Implement as syntax simplification. |
| UnnecessaryDefInMethodDeclaration | Remove redundant def in method/constructor declarations. | Implement as syntax simplification. |
| UnnecessaryDefInVariableDeclaration | Remove redundant def when modifiers/type already specify the declaration. | Implement as syntax simplification. |
| UnnecessaryDotClass | Remove .class when a class literal is already represented by the class name. | Contextual; distinguish class expressions from instance expressions. |
| UnnecessaryDoubleInstantiation | Replace trivial Double construction with a numeric literal. | Optional; preserve exact numeric type/precision. |
| UnnecessaryElseStatement | Remove else after a branch that unconditionally returns/throws. | Implement only with control-flow proof. |
| UnnecessaryFinalOnPrivateMethod | Remove final from private methods that cannot be overridden. | Implement for exact private method declarations. |
| UnnecessaryFloatInstantiation | Replace trivial Float construction with a numeric literal. | Optional; preserve exact numeric type/precision. |
| UnnecessaryGString | Replace GStrings with ordinary strings when no interpolation is present. | Implement for token-proven non-interpolated GStrings. |
| UnnecessaryGetter | Replace direct trivial getter calls with property access. | Optional; property/method dispatch and API compatibility matter. |
| UnnecessaryIfStatement | Simplify if statements that only return boolean constants or equivalent expressions. | Implement only for proven control-flow equivalence. |
| UnnecessaryInstanceOfCheck | Detect instanceof checks that are always true/false from expression type. | Contextual; requires type resolution. |
| UnnecessaryInstantiationToGetClass | Replace construction solely for getClass() with a class literal. | Contextual; constructor side effects must be ruled out. |
| UnnecessaryIntegerInstantiation | Replace trivial Integer construction with an integer literal. | Optional; preserve boxing and numeric type. |
| UnnecessaryLongInstantiation | Replace trivial Long construction with a long literal. | Optional; preserve boxing and numeric type. |
| UnnecessaryModOne | Flag modulo-one expressions that always produce zero. | Implement for exact numeric operator semantics; overloaded mod may differ. |
| UnnecessaryNullCheck | Remove provably redundant null checks or use safe navigation. | Contextual; evaluation order and repeated expression side effects matter. |
| UnnecessaryNullCheckBeforeInstanceOf | Remove null check before instanceof, which is false for null. | Implement for exact expression pattern. |
| UnnecessaryObjectReferences | Suggest with/identity when many consecutive statements repeat the same receiver. | Optional readability heuristic. |\n| UnnecessaryPackageReference | Remove explicit package qualification for Groovy default imports or already imported classes. | Contextual; requires Groovy-version-aware default imports and import resolution. |
| UnnecessaryOverridingMethod | Remove an override that only delegates to the same superclass method. | Contextual; annotations, visibility, and side effects must be checked. |
| UnnecessaryParenthesesForMethodCallWithClosure | Omit call parentheses when the only argument is an inline closure. | Formatter/style policy. |
| UnnecessaryPublicModifier | Remove redundant public modifiers in Groovy declarations. | Implement as syntax simplification, respecting parser limitations. |
| UnnecessaryReturnKeyword | Remove return from the final expression of a method/closure. | Implement only with clear final-expression semantics; mutually exclusive with ImplicitReturnStatement policy. |
| UnnecessarySafeNavigationOperator | Remove safe navigation from expressions proven non-null. | Contextual; type/constant proof required. |
| UnnecessarySelfAssignment | Flag assignments where both sides resolve to the same symbol/property. | Implement when binding identity is certain. |
| UnnecessarySemicolon | Remove statement-ending semicolons where Groovy grammar permits. | Formatter. |
| UnnecessarySetter | Replace a conventional setter call with property assignment. | Optional; setter may have side effects or return meaningful values. |
| UnnecessaryStringInstantiation | Replace new String(literal) with the literal. | Implement for the exact constructor/literal pattern. |
| UnnecessaryTernaryExpression | Simplify ternary expressions whose branches reduce to a simpler expression. | Optional; Groovy truthiness and evaluation count must be preserved. |
| UnnecessaryToString | Remove redundant toString calls when the target is already a String. | Contextual; resolve target type and method identity. |
| UnnecessaryTransientModifier | Remove transient from fields where serialization semantics make it redundant. | Contextual; requires serialization model. |

## Configuration and parity implications

- Generic rules need explicit user-supplied selectors and policy values; they should not be enabled as defaults.
- Javadoc and naming conventions are project policy, not correctness.
- Serialization rules need type evidence; Jenkins CPS serialization must remain a separate domain.
- Unnecessary rules should be grouped by safe-fix confidence: syntax-only normalization, semantic simplification, and suggestions that must never auto-fix by default.
- Rule configuration should permit mutually exclusive policies, notably ImplicitReturnStatement versus UnnecessaryReturnKeyword.

## Sources

- [CodeNarc Generic rules](https://codenarc.org/codenarc-rules-generic.html)
- [CodeNarc Comments rules](https://codenarc.org/codenarc-rules-comments.html)
- [CodeNarc Serialization rules](https://codenarc.org/codenarc-rules-serialization.html)
- [CodeNarc Unnecessary rules](https://codenarc.org/codenarc-rules-unnecessary.html)
- [CodeNarc rule index](https://codenarc.org/codenarc-rule-index.html)
