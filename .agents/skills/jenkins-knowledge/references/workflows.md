# Jenkins Knowledge workflow recipes

Set the package once in the shell that launches OpenCode:

```sh
export JENKINS_KNOWLEDGE_PACKAGE=/absolute/path/to/knowledge-package
```

All examples assume `jenkins-runtime` is on `PATH`. Replace IDs and package paths with values returned by the selected package; do not copy fixture IDs into production work.

## Reuse a Shared Library function

```sh
jenkins-runtime --package "$JENKINS_KNOWLEDGE_PACKAGE" search deployApp --source-kind shared-library
jenkins-runtime --package "$JENKINS_KNOWLEDGE_PACKAGE" get <symbol-id>
jenkins-runtime --package "$JENKINS_KNOWLEDGE_PACKAGE" symbol-source <symbol-id>
jenkins-runtime --package "$JENKINS_KNOWLEDGE_PACKAGE" source-files --source <source-id> --limit 50
jenkins-runtime --package "$JENKINS_KNOWLEDGE_PACKAGE" source <package-relative-path>
jenkins-runtime --package "$JENKINS_KNOWLEDGE_PACKAGE" examples <symbol-id>
```

Use the exact signature and implementation at the recorded revision. If `symbol-source` reports `sourcePayloadAvailable: false`, the package does not contain a matching source payload; do not reconstruct the implementation from the signature.

For large files, request a line range or page by bytes:

```sh
jenkins-runtime --package "$JENKINS_KNOWLEDGE_PACKAGE" source <package-relative-path> --start-line 10 --end-line 40
jenkins-runtime --package "$JENKINS_KNOWLEDGE_PACKAGE" source <package-relative-path> --max-bytes 4096
jenkins-runtime --package "$JENKINS_KNOWLEDGE_PACKAGE" source <package-relative-path> --max-bytes 4096 --byte-offset 4096
```

Line ranges are one-based and inclusive. Byte-paged reads report `startByteOffset`, `nextByteOffset`, and `truncated`. Binary payloads are returned as hex.

## Discover a plugin API

```sh
jenkins-runtime --package "$JENKINS_KNOWLEDGE_PACKAGE" search <api-name> --source-kind plugin --plugin <plugin-id>
jenkins-runtime --package "$JENKINS_KNOWLEDGE_PACKAGE" get <symbol-id>
jenkins-runtime --package "$JENKINS_KNOWLEDGE_PACKAGE" plugins
```

When a name is overloaded across plugins, compare exact symbol IDs and signatures. Do not treat a catalog entry as proof that the same plugin version is installed on another controller.

## Draft a Pipeline for the selected controller

```sh
jenkins-runtime --package "$JENKINS_KNOWLEDGE_PACKAGE" controller
jenkins-runtime --package "$JENKINS_KNOWLEDGE_PACKAGE" plugins
jenkins-runtime --package "$JENKINS_KNOWLEDGE_PACKAGE" compatibility
jenkins-runtime --package "$JENKINS_KNOWLEDGE_PACKAGE" search <step-name> --kind step --limit 20
jenkins-runtime --package "$JENKINS_KNOWLEDGE_PACKAGE" get <symbol-id>
```

Confirm the controller profile and the availability of each required plugin/step. Use only parameters present in the exact step details. If compatibility is `unknown` or `not-proven`, say so; a metadata match does not prove execution.

## Report missing evidence

```sh
jenkins-runtime --package "$JENKINS_KNOWLEDGE_PACKAGE" search <exact-name> --kind step --source-kind plugin
jenkins-runtime --package "$JENKINS_KNOWLEDGE_PACKAGE" coverage
jenkins-runtime --package "$JENKINS_KNOWLEDGE_PACKAGE" compatibility
```

Report that the selected package has no matching evidence and identify relevant collection gaps. Do not convert an empty catalog result into a claim that Jenkins does not support the API.
