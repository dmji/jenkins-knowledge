# CodeNarc security, concurrency, and exception rules

These rules inspect potentially dangerous APIs and control-flow patterns. Their value in Jenkins code varies: some are generic defects, while others are tied to long-lived multi-threaded applications and may have limited relevance to short-lived Pipeline scripts. Prefer exact symbol resolution and explicit policy scope.

## Security rules

| Upstream rule | Intent | Assessment |
|---|---|---|
| FileCreateTempFile | Flag insecure temporary-file creation APIs. | Contextual; check exact resolved API and recommend secure creation patterns. |
| InsecureRandom | Flag java.util.Random for security-sensitive randomness. | Contextual; source-level detection is possible, but whether randomness is security-sensitive is unknown. |
| JavaIoPackageAccess | Discourage direct filesystem access from managed business components. | Optional/framework policy; often inappropriate as a universal Jenkins rule. |
| NonFinalPublicField | Flag mutable public fields under restrictive security policies. | Optional; legacy applet/mobile assumptions do not generally apply to Jenkins libraries. |
| NonFinalSubclassOfSensitiveInterface | Require final classes for sensitive permission/action base types. | Contextual; requires resolved inheritance and exact JDK types. |
| ObjectFinalize | Flag explicit finalize() invocation. | Implement when the exact method is resolved; finalization is deprecated and explicit invocation is hazardous. |
| PublicFinalizeMethod | Flag public finalize methods. | Contextual; exact override and visibility resolution required. |
| SystemExit | Flag System.exit calls that terminate the hosting process. | Implement for exact System.exit resolution; high relevance for embedded tools and Jenkins controllers, but severity may depend on context. |
| UnsafeArrayDeclaration | Flag public static final arrays whose elements remain mutable. | Implement when field modifiers and array type are explicit. |

## Concurrency rules

| Upstream rule | Intent | Assessment |
|---|---|---|
| BusyWait | Detect loops that repeatedly sleep while waiting for a condition. | Contextual; local loop analysis and exact sleep-call resolution required. |
| DoubleCheckedLocking | Detect double-checked initialization patterns. | Contextual; requires lock/field identity and control-flow analysis. |
| InconsistentPropertyLocking | Detect inconsistent synchronization between related property accessors. | Contextual; requires getter/setter pairing and annotation resolution. |
| InconsistentPropertySynchronization | Detect getter/setter pairs with inconsistent synchronized status. | Contextual; same member-pair requirement. |
| NestedSynchronization | Flag nested synchronized blocks. | Implement structurally, with closure/class scope boundaries. |
| NoScriptBindings | Detect unqualified script assignments that become shared script binding state. | Contextual; highly relevant to Jenkins Pipeline, but distinguish locals, fields, and Pipeline globals. |
| StaticCalendarField | Flag shared mutable Calendar instances in static fields. | Contextual; requires type and initializer resolution. |
| StaticConnection | Flag static JDBC Connection fields. | Contextual; requires exact type resolution. |
| StaticDateFormatField | Flag static DateFormat fields. | Contextual; requires exact type resolution. |
| StaticMatcherField | Flag static Matcher fields. | Contextual; requires exact type resolution. |
| StaticSimpleDateFormatField | Flag static SimpleDateFormat fields. | Contextual; requires exact type resolution. |
| SynchronizedMethod | Discourage synchronized instance methods that lock on this. | Optional; synchronization policy is application-specific. |
| SynchronizedOnBoxedPrimitive | Flag synchronization on boxed primitive values. | Contextual; requires inferred lock-object type. |
| SynchronizedOnGetClass | Flag locking on getClass() instead of an explicit class literal. | Implement when the receiver is known to be this. |
| SynchronizedOnReentrantLock | Flag synchronized(lock) where lock is a ReentrantLock. | Contextual; requires type and symbol resolution. |
| SynchronizedOnString | Flag synchronization on String objects. | Contextual; requires lock-object type and identity. |
| SynchronizedOnThis | Discourage explicit synchronization on this. | Optional; policy warning, not universally unsafe. |
| SynchronizedReadObjectMethod | Flag synchronized readObject methods in Serializable classes. | Contextual; requires serialization hook and class resolution. |
| SystemRunFinalizersOnExit | Flag use of deprecated unsafe finalizer shutdown API. | Implement for exact JDK method resolution. |
| ThisReferenceEscapesConstructor | Detect passing this out of a constructor before initialization completes. | Contextual; requires constructor control/data-flow analysis. |
| ThreadGroup | Discourage ThreadGroup API usage. | Contextual; exact type/API resolution. |
| ThreadLocalNotStaticFinal | Flag ThreadLocal fields that are not static final. | Contextual; requires resolved field type and modifier checks. |
| ThreadYield | Flag Thread.yield calls with no useful scheduling guarantee. | Implement for exact JDK method resolution; severity configurable. |
| UseOfNotifyMethod | Prefer notifyAll over notify where multiple wait conditions may exist. | Contextual; a blanket replacement is not semantics-preserving. |
| VolatileArrayField | Flag volatile array references whose element mutations are not made volatile. | Contextual; distinguish reference reassignment from element mutation. |
| VolatileLongOrDoubleField | Flag volatile long/double fields under the rule's JVM-compatibility policy. | Optional/contextual; the upstream rationale is JVM-version dependent and should not be universal. |
| WaitOutsideOfWhileLoop | Require Object.wait calls to be guarded by a condition-checking while loop. | Contextual; requires monitor and control-flow analysis. |

## Exception rules

| Upstream rule | Intent | Assessment |
|---|---|---|
| CatchArrayIndexOutOfBoundsException | Discourage catching a narrow indexing exception. | Optional; exception policy is context-dependent. |
| CatchError | Discourage catching Error. | Implement for exact catch type; allow explicit exceptions where recovery is deliberate. |
| CatchException | Discourage broad Exception catches. | Optional/contextual; Pipeline boundaries may intentionally convert failures. |
| CatchIllegalMonitorStateException | Discourage catching monitor-state errors. | Implement as a low-severity policy warning when exact type is resolved. |
| CatchIndexOutOfBoundsException | Discourage broad index exception catches. | Optional; exact catch type is easy to identify, but policy is subjective. |
| CatchNullPointerException | Discourage using NullPointerException for ordinary control flow. | Optional/contextual; do not infer intent from catch syntax alone. |
| CatchRuntimeException | Discourage broad RuntimeException catches. | Optional/contextual; framework boundaries may require them. |
| CatchThrowable | Discourage catching Throwable. | Implement as a configurable warning; catch semantics may be intentional at process boundaries. |
| ConfusingClassNamedException | Detect exception-like classes whose names do not follow expected conventions. | Optional naming policy. |
| ExceptionExtendsError | Discourage custom exception classes extending Error. | Contextual; resolve superclass. |
| ExceptionExtendsThrowable | Discourage custom exception classes extending Throwable directly. | Contextual; resolve superclass. |
| ExceptionNotThrown | Detect declared exception types that are never thrown. | Defer/contextual; requires call/throw analysis and declared API semantics. |
| MissingNewInThrowStatement | Detect throw expressions that appear to omit construction. | Implement only for syntactically certain forms. |
| ReturnNullFromCatchBlock | Flag catch blocks that return null and hide failure. | Optional/contextual; null may be the documented recovery value. |
| SwallowThreadDeath | Prevent swallowing ThreadDeath. | Implement for exact catch/rethrow structure; high-confidence correctness/security rule. |
| ThrowError | Discourage throwing Error instances. | Optional/contextual; exact type resolution. |
| ThrowException | Discourage throwing generic Exception. | Optional style/API policy. |
| ThrowNullPointerException | Discourage explicitly throwing NullPointerException. | Optional; may be intentional for argument validation. |
| ThrowRuntimeException | Discourage throwing generic RuntimeException. | Optional style/API policy. |
| ThrowThrowable | Discourage throwing Throwable. | Optional/contextual; broad throwable types are usually undesirable. |

## Native implementation status

- `groovy/swallowed-thread-death` detects exact `ThreadDeath` / `java.lang.ThreadDeath` catch types that do not directly rethrow the caught variable. Multi-catch and nested closure throws are deliberately excluded; a different thrown variable does not count as rethrowing the caught ThreadDeath.

## Jenkins-specific prioritization

The upstream ruleset is broader than the risks present in a Jenkinsfile. Keep a generic Groovy profile and a Jenkins profile distinct; do not activate server, JDBC, or thread-management assumptions merely because the source is Groovy.

- NoScriptBindings deserves a dedicated Jenkins-aware analysis path because unqualified script assignments can become shared binding state across Pipeline executions. Do not equate every unqualified identifier with a binding write.
- SystemExit and process/thread lifecycle rules should be scoped by source role. A Jenkinsfile's shell step is not a JVM process API call.
- Generic concurrency rules should not be presented as Pipeline runtime guarantees. Jenkins CPS and executor scheduling have different semantics from an ordinary long-lived Java server.
- Security findings should distinguish a risky API from proof of exploitability. For example, Random use alone does not establish that the value is used for a secret or token.

## Sources

- [CodeNarc Security rules](https://codenarc.org/codenarc-rules-security.html)
- [CodeNarc Concurrency rules](https://codenarc.org/codenarc-rules-concurrency.html)
- [CodeNarc Exceptions rules](https://codenarc.org/codenarc-rules-exceptions.html)
- [CodeNarc rule index](https://codenarc.org/codenarc-rule-index.html)
