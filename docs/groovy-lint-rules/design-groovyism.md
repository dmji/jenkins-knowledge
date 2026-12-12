# CodeNarc design, Groovyism, logging, and complexity rules

This page covers four additional upstream groups. Most are useful as optional quality checks, but they have different evidence requirements. Idiom/style suggestions should not be confused with semantic defects, and complexity metrics should remain configurable rather than treated as universal quality scores.

## Design rules

| Upstream rule | Intent | Assessment |
|---|---|---|
| AbstractClassWithPublicConstructor | Flag public constructors on abstract classes. | Implement; declaration modifiers are explicit. |
| AbstractClassWithoutAbstractMethod | Identify abstract classes with no abstract members. | Optional; abstract base classes may be intentional. |
| AssignmentToStaticFieldFromInstanceMethod | Flag instance methods mutating static state. | Contextual; resolve field binding and writes. |
| BooleanMethodReturnsNull | Flag boolean-returning methods that return null. | Implement for explicit null returns; account for dynamic return types. |
| BuilderMethodWithSideEffects | Require builder/factory-named methods to return a constructed value. | Optional; naming conventions and builder APIs vary. |
| CloneableWithoutClone | Flag Cloneable implementations without a clone method. | Contextual; resolve inherited implementations and interface identity. |
| CloseWithoutCloseable | Flag close methods on types not implementing Closeable. | Contextual; requires type hierarchy. |
| CompareToWithoutComparable | Flag compareTo methods without Comparable implementation. | Contextual; requires signature and interface resolution. |
| ConstantsOnlyInterface | Discourage interfaces used only as constant containers. | Optional design policy. |
| EmptyMethodInAbstractClass | Suggest abstract declarations instead of empty concrete methods in abstract classes. | Optional; empty hooks may be extension points. |
| FinalClassWithProtectedMember | Flag protected members in final classes. | Implement from modifiers; generated APIs may need suppression. |
| ImplementationAsType | Prefer collection interfaces over implementation types in declarations. | Optional; generic type resolution and API compatibility matter. |
| Instanceof | Flag suspicious instanceof use under configured policy. | Optional; exact policy depends on context and polymorphism. |
| LocaleSetDefault | Flag changes to JVM-wide default Locale. | Implement for exact JDK API/property resolution; high-confidence global side effect. |
| NestedForLoop | Report nested loops as a potential complexity/performance hotspot. | Optional metric/policy; nesting alone does not prove inefficiency. |
| OptionalCollectionReturnType | Discourage Optional wrapping collection return types. | Optional; API design preference. |
| OptionalField | Discourage Optional fields. | Optional; framework/serialization conventions may differ. |
| OptionalMethodParameter | Discourage Optional method parameters. | Optional; API design preference. |
| PrivateFieldCouldBeFinal | Suggest final for private fields assigned only during initialization/construction. | Contextual; requires complete write tracking and reflection/serialization exclusions. |
| PublicInstanceField | Discourage public mutable instance fields. | Implement as configurable design warning; Groovy property semantics must be distinguished. |
| ReturnsNullInsteadOfEmptyArray | Prefer empty arrays to null for collection-like return values. | Contextual; requires return-flow analysis and cannot infer caller contract. |
| ReturnsNullInsteadOfEmptyCollection | Prefer empty collections to null. | Contextual; null may be part of an intentional API contract. |
| SimpleDateFormatMissingLocale | Require explicit Locale in SimpleDateFormat construction. | Contextual; exact constructor/type resolution. |
| StatelessSingleton | Flag singleton classes with no state. | Optional; framework lifecycle and singleton semantics may matter. |
| ToStringReturnsNull | Flag toString implementations that return null. | Implement for explicit null returns and resolved override signatures. |

## DRY rules

| Upstream rule | Intent | Assessment |
|---|---|---|
| DuplicateListLiteral | Detect repeated list literal contents in a source file. | Optional; syntactic duplication does not prove duplicated intent. |
| DuplicateMapLiteral | Detect repeated map literal contents. | Optional; compare only statically equivalent literal forms. |
| DuplicateNumberLiteral | Detect repeated numeric literals. | Optional; likely noisy without context and exclusions. |
| DuplicateStringLiteral | Detect repeated string literals. | Optional; configurable threshold/exclusions; common constants and DSL labels can be intentional. |

## Enhanced rules

| Upstream rule | Intent | Assessment |
|---|---|---|
| CloneWithoutCloneable | Flag clone implementations on classes not declaring Cloneable. | Contextual; resolve inheritance and method signatures. |
| JUnitAssertEqualsConstantActualValue | Detect assertions with a constant actual value where argument order may be wrong. | Framework-specific; test sources only. |
| MissingOverrideAnnotation | Require @Override on methods that override a supertype method. | Contextual; needs hierarchy and signature resolution. |
| UnsafeImplementationAsMap | Flag coercion/usage of implementation objects as map keys where equality/hash semantics may be unsafe. | Contextual; requires resolved types and exact pattern matching. |

## Groovyism rules

These rules encourage Groovy idioms or detect Groovy-specific semantic traps. Most should be opt-in because Groovy operators are overloadable and many recommendations depend on receiver type and side effects.

| Upstream rule | Intent | Assessment |
|---|---|---|
| AssignCollectionSort | Warn that sort() mutates the receiver even when its result is assigned. | Contextual; resolve collection method and mutation variant. |
| AssignCollectionUnique | Warn that unique() mutates the receiver even when its result is assigned. | Contextual; resolve overload and mutation flag. |
| ClosureAsLastMethodParameter | Prefer trailing-closure syntax when the final argument is an inline closure. | Optional formatter/style policy; preserve call semantics. |
| CollectAllIsDeprecated | Flag deprecated collectAll usage. | Contextual; requires Groovy version and method resolution. |
| ConfusingMultipleReturns | Catch multi-variable declarations that assign only the final initializer result. | Implement for exact declaration syntax. |
| ExplicitArrayListInstantiation | Prefer Groovy list literal for no-argument ArrayList construction. | Optional; literal may produce a different concrete implementation. |
| ExplicitCallToAndMethod | Prefer overloaded & operator over direct and() calls. | Optional; method overrides may alter behavior. |
| ExplicitCallToCompareToMethod | Prefer comparison operators or spaceship operator over direct compareTo(). | Optional; only after resolving the method. |
| ExplicitCallToDivMethod | Prefer / over direct div(). | Optional; operator overload and method identity matter. |
| ExplicitCallToEqualsMethod | Prefer ==/!= over direct equals(). | Optional; Groovy equality semantics may differ from identity semantics. |
| ExplicitCallToGetAtMethod | Prefer indexing syntax over direct getAt(). | Optional; syntax sugar is style, not correctness. |
| ExplicitCallToLeftShiftMethod | Prefer << over direct leftShift(). | Optional; DSLs may intentionally call methods. |
| ExplicitCallToMinusMethod | Prefer - over direct minus(). | Optional; resolve overloads. |
| ExplicitCallToModMethod | Prefer % over direct mod(). | Optional; resolve overloads. |
| ExplicitCallToMultiplyMethod | Prefer * over direct multiply(). | Optional; resolve overloads. |
| ExplicitCallToOrMethod | Prefer the bitwise-or operator over direct or(). | Optional; direct calls can be meaningful in DSLs. |
| ExplicitCallToPlusMethod | Prefer + over direct plus(). | Optional; resolve overloads. |
| ExplicitCallToPowerMethod | Prefer ** over direct power(). | Optional; resolve overloads. |
| ExplicitCallToPutAtMethod | Prefer indexed assignment over direct putAt(). | Optional; resolve overloads and map semantics. |
| ExplicitCallToRightShiftMethod | Prefer >> over direct rightShift(). | Optional; resolve overloads. |
| ExplicitCallToXorMethod | Prefer ^ over direct xor(). | Optional; resolve overloads. |
| ExplicitHashMapInstantiation | Prefer map literal for no-argument HashMap construction. | Optional; map literal commonly yields LinkedHashMap. |
| ExplicitHashSetInstantiation | Prefer set coercion/literal syntax over no-argument HashSet construction. | Optional; concrete type may differ. |
| ExplicitLinkedHashMapInstantiation | Prefer map literal for no-argument LinkedHashMap construction. | Optional. |
| ExplicitLinkedListInstantiation | Prefer Groovy collection coercion for no-argument LinkedList construction. | Optional; queue/list semantics need care. |
| ExplicitStackInstantiation | Prefer idiomatic collection construction over no-argument Stack construction. | Optional; concrete type and behavior differ. |
| ExplicitTreeSetInstantiation | Prefer Groovy collection coercion over no-argument TreeSet construction. | Optional; ordering/comparator behavior matters. |
| GStringAsMapKey | Flag GString map keys whose hash behavior can differ from String keys. | Implement for literal/interpolated GString keys; avoid arbitrary runtime claims. |
| GStringExpressionWithinString | Detect interpolation-looking text inside ordinary single-quoted strings. | Implement as a token-level suspicious-literal check; do not rewrite automatically. |
| GetterMethodCouldBeProperty | Suggest a Groovy property for simple public getter methods. | Optional; property access may affect API compatibility and binary conventions. |
| GroovyLangImmutable | Replace deprecated groovy.lang.Immutable with groovy.transform.Immutable. | Contextual; resolve imports/aliases and Groovy version. |
| UseCollectMany | Suggest collectMany for collect followed by flatten where semantics match. | Optional; flatten depth differs, so require a narrowly proven transformation. |
| UseCollectNested | Suggest collectNested for nested collect calls. | Optional; ensure nesting semantics are equivalent. |

## Logging rules

| Upstream rule | Intent | Assessment |
|---|---|---|
| LoggerForDifferentClass | Detect a logger initialized for a class other than the declaring class. | Contextual; recognize supported logging APIs and resolve class literal. |
| LoggerWithWrongModifiers | Prefer private static final logger fields. | Optional; framework conventions may allow alternatives. |
| LoggingSwallowsStacktrace | Detect exception logging that omits the throwable argument. | Contextual; resolve logging method overload and exception value. |
| MultipleLoggers | Flag more than one logger field per class. | Optional; multiple logging backends may be intentional. |
| PrintStackTrace | Discourage Throwable.printStackTrace and similar direct stacktrace output. | Implement for exact resolved calls; severity configurable. |
| Println | Discourage direct print/println/printf calls in application code. | Optional; common in scripts and Pipeline console output. |
| SystemErrPrint | Discourage direct System.err output. | Optional; may be intentional in command-line tools. |
| SystemOutPrint | Discourage direct System.out output. | Optional; Jenkins scripts intentionally write to the build log. |

## Size and complexity rules

| Upstream rule | Intent | Assessment |
|---|---|---|
| AbcMetric | Calculate assignment/branch/condition complexity metrics. | Optional; upstream requires GMetrics. |
| ClassSize | Flag classes exceeding a configured line count. | Implement as configurable source metric. |
| CrapMetric | Combine cyclomatic complexity with test coverage to estimate change risk. | Defer; requires external coverage data and GMetrics. |
| CyclomaticComplexity | Count control-flow paths and compare against a threshold. | Implement as configurable AST metric; document treatment of closures and boolean expressions. |
| MethodCount | Flag classes with too many methods. | Implement as configurable AST metric. |
| MethodSize | Flag methods exceeding a configured line count. | Implement as configurable source metric; annotations and closure fields need explicit rules. |
| NestedBlockDepth | Flag excessive nesting depth. | Implement as configurable AST metric. |
| ParameterCount | Flag methods/constructors with too many parameters. | Implement as configurable AST metric; closure parameters may need separate thresholds. |

## Implementation guidance

- Prefer correctness checks over idiom rewrites. A Groovy operator may dispatch to an overloaded method with semantics that are not equivalent to the built-in type.
- Metrics should expose their measured value and threshold, not assert that a method is defective.
- Keep framework-specific Enhanced rules scoped to test/framework source.
- Logging rules need a source-role policy: println in a Jenkinsfile is often the intended build-log API, not a bad practice.
- Avoid implementing CRAP metrics until the project has a stable, documented coverage import format.

## Sources

- [CodeNarc Design rules](https://codenarc.org/codenarc-rules-design.html)
- [CodeNarc Groovyism rules](https://codenarc.org/codenarc-rules-groovyism.html)
- [CodeNarc Logging rules](https://codenarc.org/codenarc-rules-logging.html)
- [CodeNarc Size and Complexity rules](https://codenarc.org/codenarc-rules-size.html)
- [CodeNarc rule index](https://codenarc.org/codenarc-rule-index.html)
