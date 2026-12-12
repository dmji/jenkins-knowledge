# CodeNarc formatting, convention, and naming rules

These upstream rule groups primarily encode configurable style policy. They matter for npm-groovy-lint parity, but they should not all become default diagnostics: teams differ on naming, explicit types, brace layout, whitespace, and preferred Groovy idioms.

## Braces rules

These four upstream rules require braces around control-flow bodies. They are structural lint rules rather than whitespace-only formatting checks; adding braces automatically is safe only when the parser can prove statement boundaries and dangling-else behavior.

| Upstream rule | Intent | Native assessment |
|---|---|---|
| ElseBlockBraces | Require braces around else-branch statements. | Optional lint policy; safe fix only for an unambiguous single statement. |
| ForStatementBraces | Require braces around for-loop bodies. | Optional lint policy; preserve loop body scope and labels. |
| IfStatementBraces | Require braces around if/else branch bodies. | Optional lint policy; preserve dangling-else binding. |
| WhileStatementBraces | Require braces around while-loop bodies. | Optional lint policy; preserve loop body scope and labels. |

## Formatting rules

The formatting rules should be implemented through the shared formatter wherever possible. A formatter should own transformations; lint should report a style violation only for check-only workflows or when a source pattern cannot safely be rewritten.

| Upstream rule | Intent | Native responsibility |
|---|---|---|
| BlankLineBeforePackage | No blank lines before the package declaration. | Formatter |
| BlockEndsWithBlankLine | Remove empty lines immediately before block-closing braces. | Formatter |
| BlockStartsWithBlankLine | Remove empty lines immediately after block-opening braces. | Formatter |
| BracesForClass | Configure class opening-brace placement. | Formatter |
| BracesForForLoop | Configure opening-brace placement for for loops. | Formatter |
| BracesForIfElse | Configure if/else brace placement and optional else placement. | Formatter |
| BracesForMethod | Configure method/constructor opening-brace placement. | Formatter |
| BracesForTryCatchFinally | Configure try/catch/finally opening-brace placement. | Formatter |
| ClassEndsWithBlankLine | Configure blank line before a class closing brace. | Formatter |
| ClassStartsWithBlankLine | Configure blank line after a class opening brace. | Formatter |
| ClosureStatementOnOpeningLineOfMultipleLineClosure | Move the first statement of a multiline closure below its parameter arrow. | Formatter |
| ConsecutiveBlankLines | Collapse repeated blank lines. | Formatter; must not modify multiline string contents |
| FileEndsWithoutNewline | Ensure the source file ends with a newline. | Formatter |
| Indentation | Enforce configured indentation width and tabs/spaces policy. | Formatter |
| LineLength | Enforce a configured maximum source-line width. | Lint policy; do not hard-wrap automatically |
| MissingBlankLineAfterImports | Require separation between imports and following declarations. | Formatter |
| MissingBlankLineAfterPackage | Require separation after the package declaration. | Formatter |
| MissingBlankLineBeforeAnnotatedField | Require a blank line before annotated fields. | Formatter |
| SpaceAfterCatch | Require whitespace between catch and its parameter list. | Formatter |
| SpaceAfterClosingBrace | Require whitespace after a closing brace where tokens would otherwise run together. | Formatter |
| SpaceAfterComma | Require a space after commas. | Formatter |
| SpaceAfterFor | Require whitespace between for and its control expression. | Formatter |
| SpaceAfterIf | Require whitespace between if and its condition. | Formatter |
| SpaceAfterMethodCallName | Configure spacing between a method name and call parentheses. | Formatter |
| SpaceAfterMethodDeclarationName | Configure spacing between a method declaration name and parameter parentheses. | Formatter |
| SpaceAfterNotOperator | Enforce spacing after the logical not operator. | Formatter; verify token/operator context |
| SpaceAfterOpeningBrace | Require whitespace after an opening brace in configured cases. | Formatter |
| SpaceAfterSemicolon | Require whitespace after semicolons. | Formatter |
| SpaceAfterSwitch | Require whitespace between switch and its expression. | Formatter |
| SpaceAfterWhile | Require whitespace between while and its condition. | Formatter |
| SpaceAroundClosureArrow | Require spacing around the closure parameter arrow. | Formatter |
| SpaceAroundMapEntryColon | Configure spaces around map-entry colons. | Formatter |
| SpaceAroundOperator | Configure spacing around operators. | Formatter; token-aware, never string rewriting |
| SpaceBeforeClosingBrace | Configure spacing before closing braces. | Formatter |
| SpaceBeforeOpeningBrace | Configure spacing before opening braces. | Formatter |
| SpaceInsideParentheses | Configure whitespace inside parentheses. | Formatter |
| TrailingWhitespace | Remove trailing spaces and tabs from lines. | Formatter |

### Formatter parity notes

A parity checklist must distinguish the existence of an upstream rule from the ability to provide a safe automatic edit. Some checks are pure whitespace normalization; others (line length and declaration ordering) are policy diagnostics and should not be rewritten automatically.

- The formatter must be idempotent and preserve comments, string literals, GStrings, regex literals, and line-ending policy.
- Rules with configuration (brace placement, indentation, line length, blank lines, operator spacing) should map to formatter options, not independent lint implementations.
- Some upstream formatting checks are file-based and can misread multiline strings. Token-aware formatting is required.
- LineLength is a policy diagnostic. Automatic wrapping of Groovy expressions and Jenkins Pipeline DSL is unsafe without syntax-aware layout decisions.
- Formatting must not rewrite malformed/parser-recovery regions. A safe no-op is preferable to a lossy edit.

## Convention rules

| Upstream rule | Intent | Assessment |
|---|---|---|
| CompileStatic | Require selected static-compilation annotations on classes. | Optional/contextual; Pipeline scripts rely on dynamic DSL and should not receive this by default. |
| ConfusingTernary | Prefer a positive, easier-to-read ternary condition. | Optional style preference. |
| CouldBeElvis | Suggest Elvis syntax for a simple fallback assignment. | Optional; Groovy truthiness and side effects must be preserved. |
| CouldBeSwitchStatement | Suggest switch for a chain of equality/instanceof branches. | Optional; refactoring may affect branch order and dynamic dispatch. |
| FieldTypeRequired | Require explicit declared field types instead of def. | Optional; conflicts with idiomatic dynamic Groovy and generated DSL properties. |
| HashtableIsObsolete | Discourage the legacy Hashtable collection type. | Contextual; resolve the actual type, not a same-named local class. |
| IfStatementCouldBeTernary | Suggest ternary syntax for simple return-only branches. | Optional; expression evaluation order and side effects matter. |
| ImplicitClosureParameter | Discourage implicit/explicit use of closure parameter it. | Optional; common and idiomatic Groovy syntax. |
| ImplicitReturnStatement | Require explicit return statements in methods. | Optional; implicit return is a language feature. |
| InvertedCondition | Prefer a variable/expression on the left side of a comparison. | Optional; readability convention. |
| InvertedIfElse | Prefer non-negated conditions with branches in conventional order. | Optional; must not reorder side effects. |
| LongLiteralWithLowerCaseL | Prefer uppercase L suffix for long literals. | Implement as a token-level style rule or formatter option. |
| MethodParameterTypeRequired | Require explicit parameter types rather than dynamic types. | Optional; incompatible with dynamic APIs and Pipeline closures. |
| MethodReturnTypeRequired | Require explicit return types rather than dynamic return types. | Optional; dynamic return is intentional in Groovy. |
| NoDef | Prohibit def in favor of explicit types. | Optional; team policy, not correctness. |
| NoDouble | Discourage float/double types where exact decimal arithmetic is needed. | Contextual/optional; cannot infer monetary intent from a type alone. |
| NoFloat | Discourage float types. | Contextual/optional; same policy limitation as NoDouble. |
| NoJavaUtilDate | Discourage construction of java.util.Date. | Contextual; type resolution avoids false positives for another Date class. |
| NoTabCharacter | Prohibit tab characters in source. | Formatter/configuration; may conflict with editor indentation settings. |
| ParameterReassignment | Discourage assigning a new value to a method/closure parameter. | Implement when binding identity is known; configurable severity. |
| PublicMethodsBeforeNonPublicMethods | Group public methods before protected/private methods. | Optional ordering policy; formatter must not reorder declarations. |
| StaticFieldsBeforeInstanceFields | Place static fields before instance fields. | Optional ordering policy; no automatic reordering. |
| StaticMethodsBeforeInstanceMethods | Place static methods before instance methods within visibility groups. | Optional ordering policy; no automatic reordering. |
| TernaryCouldBeElvis | Suggest Elvis syntax when ternary branches repeat the condition expression. | Optional; repeated expressions may have side effects and call-count differences. |
| TrailingComma | Require trailing commas in multiline list/map literals. | Formatter; only where the Groovy grammar/version supports it. |
| VariableTypeRequired | Require explicit types instead of def for variables. | Optional; conflicts with dynamic Groovy idioms. |
| VectorIsObsolete | Discourage the legacy Vector collection type. | Contextual; resolve the actual type. |

## Naming rules

Naming rules are regex-driven policy checks. They should be configurable and disabled or neutral by default unless the project selects a naming profile. Do not treat upstream defaults as universal Groovy conventions.

| Upstream rule | Intent | Assessment |
|---|---|---|
| AbstractClassName | Apply a configured regex to abstract class names. | Optional; only active with an explicit regex. |
| ClassName | Validate class names against a configured naming pattern. | Optional. |
| ClassNameSameAsFilename | Require a sole top-level class/interface/enum to match the file name. | Contextual; scripts and files with multiple declarations need exclusions. |
| ClassNameSameAsSuperclass | Warn when a class shares its simple name with its superclass. | Contextual; requires resolving the superclass. |
| ConfusingMethodName | Detect method names differing only by case or colliding confusingly with fields. | Contextual; requires member symbol tables. |
| FactoryMethodName | Enforce one configured factory-method naming convention. | Optional. |
| FieldName | Validate field names, with separate patterns for static/final modifiers. | Optional; distinguish fields from Groovy properties. |
| InterfaceName | Apply a configured regex to interface names. | Optional; only active with an explicit regex. |
| InterfaceNameSameAsSuperInterface | Warn when an interface shares its simple name with a super-interface. | Contextual; requires type resolution. |
| MethodName | Validate method names against a configured pattern. | Optional; preserve script entry points and overrides. |
| ObjectOverrideMisspelledMethodName | Catch likely misspellings of equals/hashCode/toString overrides. | Contextual; match signatures, not names alone. |
| PackageName | Validate package declarations and optionally require a package. | Optional. |
| PackageNameMatchesFilePath | Require package path segments to match source file layout. | Optional/contextual; depends on configured source roots/group ID. |
| ParameterName | Validate method, constructor, and closure parameter names. | Optional; closure parameters may be dictated by external APIs. |
| PropertyName | Validate Groovy property names, including modifier-specific patterns. | Optional; keep separate from explicitly declared fields. |
| VariableName | Validate local variable names against a configured pattern. | Optional. |

## Recommended configuration model

- Keep formatter options (indentation, braces, spaces, line endings, blank lines, trailing commas) separate from semantic lint rule configuration.
- Support project-level regex and allow/ignore patterns for naming conventions.
- Mark policy rules as opt-in or assign them an explicit non-error severity by default.
- Never auto-reorder declarations or convert ternaries/if statements as part of a safe formatter pass.
- A Quick Fix for a convention rule must be separately reviewed for semantic preservation.

## Sources

- [CodeNarc Formatting rules](https://codenarc.org/codenarc-rules-formatting.html)
- [CodeNarc Convention rules](https://codenarc.org/codenarc-rules-convention.html)
- [CodeNarc Naming rules](https://codenarc.org/codenarc-rules-naming.html)
- [CodeNarc rule index](https://codenarc.org/codenarc-rule-index.html)
