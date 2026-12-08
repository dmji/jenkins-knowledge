# Configure the unified CLI Runtime namespace

Runtime is a local read-only consumer. It does not contact Jenkins/Git, use collection credentials, start Builder, or refresh package contents.

```sh
/opt/jenkins-knowledge/tools/bin/jenkins-knowledge runtime --package /srv/jenkins-knowledge/production-pipelines search deploy
/opt/jenkins-knowledge/tools/bin/jenkins-knowledge runtime --package /srv/jenkins-knowledge/production-pipelines list --kind step
/opt/jenkins-knowledge/tools/bin/jenkins-knowledge runtime --package /srv/jenkins-knowledge/production-pipelines get deployApp
/opt/jenkins-knowledge/tools/bin/jenkins-knowledge runtime --package /srv/jenkins-knowledge/production-pipelines examples deployApp
/opt/jenkins-knowledge/tools/bin/jenkins-knowledge runtime --package /srv/jenkins-knowledge/production-pipelines step sh
/opt/jenkins-knowledge/tools/bin/jenkins-knowledge runtime --package /srv/jenkins-knowledge/production-pipelines symbol-source platform-lib:deployApp
/opt/jenkins-knowledge/tools/bin/jenkins-knowledge runtime --package /srv/jenkins-knowledge/production-pipelines source-files --source platform-lib
/opt/jenkins-knowledge/tools/bin/jenkins-knowledge runtime --package /srv/jenkins-knowledge/production-pipelines source sources/0123456789abcdef/vars/deployApp.groovy
```

Use the release executable in production rather than invoking Cargo per query. Package is mandatory unless `JENKINS_KNOWLEDGE_PACKAGE` is set. Optional `--profile` must match the manifest. Mount the package read-only. Results include profile, source snapshot, confidence, and provenance.

Replace the example source-key prefix with the package path returned by `source-files`. Source retrieval stays local and offline. `symbol-source` resolves catalog provenance to the exact packaged file and pinned revision; `source-files` lists the selected library's payloads in bounded pages; `source` reads a package-relative path. Exact reads return the complete file, while one-based inclusive line ranges and explicit byte-limited partial reads are clearly identified in JSON output.

For large source payloads, use `--max-bytes` with `--byte-offset` to page through the file. The JSON response reports `startByteOffset`, `nextByteOffset`, and `truncated`; byte offsets for UTF-8 text must fall on character boundaries.
