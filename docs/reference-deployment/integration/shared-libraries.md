# Configure Shared Libraries

Add each library to the profile's `libraries` array:

```yaml
libraries:
  - name: platform-lib
    url: https://git.example.com/platform/platform-lib.git
    revision: release/2.x
    commit: 0123456789abcdef0123456789abcdef01234567
```

The SHA is illustrative; replace it with the actual full 40-character commit SHA. Pinning makes collection reproducible. If omitted, Builder resolves the configured ref and records the resolved commit. Supply Git access through the credential helper or SSH agent; do not embed credentials in remotes.

Quick intentionally skips Shared Libraries. Standard and Deep attempt configured libraries. A failed library is isolated and recorded as a partial outcome. The scanner is a bounded declaration scanner, not a Groovy compiler: dynamic metaprogramming and unsupported syntax may not be discovered.

## Source snapshots and consumers

For each successfully collected library, Builder preserves bounded source files from `vars/`, `src/`, and `resources/` in the Knowledge Package under `sources/<source-id>/`. Each `manifest.sourceFiles` entry records the source ID, repository URL, resolved commit SHA, repository-relative path, byte size, and SHA-256. The manifest checksum map covers the catalog and every declared source payload. Symlinks, unsafe paths, duplicate entries, missing files, and digest mismatches are rejected by package validation. Source payloads are pinned to the same commit recorded for the library catalog; Runtime never fetches or updates them.

The Runtime CLI exposes `source-files`, `symbol-source`, and `source` for bounded local retrieval. The OpenCode Skill uses those commands to inspect the actual implementation behind a Shared Library global or class before generating a replacement. MCP remains optional and currently exposes catalog tools/resources rather than the CLI's exact source-file read operation.

VS Code and Neovim enable Shared Library completion, hover, definition, and Signature Help in a local `.groovy` file only when its canonical repository-relative path and a local Git remote match a source snapshot in the selected package. A similarly named file in an unrelated Groovy project receives no Jenkins-specific catalog suggestions. This matching reads local `.git/config` metadata; it does not invoke Git or access the network.
