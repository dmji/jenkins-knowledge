#!/usr/bin/env sh
set -eu

rust_ci=".github/workflows/rust-ci.yml"
integration=".github/workflows/jenkins-2-356-integration.yml"
prebuilt=".github/workflows/prebuilt-package.yml"
demo=".github/workflows/jenkins-demo.yml"

if grep -Eiq 'macos|aarch64|arm64' "$rust_ci" "$prebuilt"; then
  echo "Unsupported macOS/ARM targets must not appear in CI or release workflows." >&2
  exit 1
fi

[ "$(grep -c '^          - platform:' "$prebuilt")" -eq 2 ]
grep -q 'platform: linux-x86_64' "$prebuilt"
grep -q 'platform: windows-x86_64' "$prebuilt"
grep -q 'runs-on: windows-latest' "$rust_ci"
grep -q 'runs-on: ubuntu-latest' "$rust_ci"
grep -q 'npm run compile' "$rust_ci"

grep -q 'cancel-in-progress: true' "$rust_ci"
grep -q 'cancel-in-progress: true' "$integration"
grep -q 'cancel-in-progress: true' "$prebuilt"
grep -q 'paths:' "$rust_ci"
grep -q 'paths:' "$integration"
grep -q 'paths:' "$prebuilt"
grep -q 'paths:' "$demo"
grep -q 'schedule:' "$demo"
grep -q 'workflow_dispatch:' "$demo"
grep -q 'workflow_call:' "$demo"
grep -q 'cancel-in-progress: true' "$demo"

if grep -q 'demo-environment:' "$integration"; then
  echo "The Compose demo must not run in the pull-request Jenkins integration workflow." >&2
  exit 1
fi
grep -q 'demo-environment' "$prebuilt"
grep -q 'uses: ./.github/workflows/jenkins-2-356-integration.yml' "$prebuilt"
grep -q '".github/workflows/jenkins-2-356-integration.yml"' "$prebuilt"
grep -q 'needs: \[build-prebuilt-package, build-runtime-binaries, build-vscode-extension, jenkins-integration, demo-environment\]' "$prebuilt"
grep -q 'uses: ./.github/workflows/jenkins-demo.yml' "$prebuilt"
grep -Fq 'release_tag: ${{ inputs.release_tag || github.ref_name }}' "$prebuilt"
grep -q 'release_tag:' "$demo"

[ "$(grep -c '@vscode/vsce' "$rust_ci")" -eq 1 ]
[ "$(grep -c '@vscode/vsce' "$prebuilt")" -eq 1 ]
grep -q 'jenkins-knowledge-0.1.0.vsix' "$rust_ci"
grep -q 'jenkins-knowledge-0.1.0.vsix' "$prebuilt"
grep -q 'shared-key: prebuilt-tool-bundle-' "$prebuilt"
grep -q 'cargo build --locked --release --package knowledge-builder --package catalog-validator --package jenkins-runtime --package jenkins-knowledge' "$prebuilt"

grep -q 'autobins = false' crates/jenkins-lsp/Cargo.toml
grep -q 'pub use server::serve' crates/jenkins-lsp/src/lib.rs
grep -q 'jenkins-lsp = { path = "../jenkins-lsp" }' crates/jenkins-knowledge/Cargo.toml
if grep -q 'name = "jenkins-knowledge"' crates/jenkins-runtime/Cargo.toml; then
  echo "The unified executable must not be built from the Runtime package." >&2
  exit 1
fi
grep -q 'jenkins_lsp::serve()' crates/jenkins-runtime/src/bin/cli.rs
grep -Fq "args: ['lsp', 'start']" editors/vscode/src/extension.ts
grep -Fq 'cmd = { executable, "lsp", "start" }' editors/neovim/lua/jenkins_knowledge.lua

echo "CI platform and workflow policy checks passed"
