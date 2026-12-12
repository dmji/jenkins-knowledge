#!/usr/bin/env sh
set -eu

format_fixture=""
base_file=""
cleanup() {
  if [ -n "$format_fixture" ]; then
    rm -f "$format_fixture"
  fi
  if [ -n "$base_file" ]; then
    rm -f "$base_file"
  fi
}
trap cleanup EXIT

expected_sha="${GITHUB_SHA:-$(git rev-parse HEAD)}"
actual_sha="$(git rev-parse HEAD)"
sh tests/ci/workflow-policy.sh
if [ ! -f Cargo.lock ] || [ ! -f editors/vscode/package-lock.json ]; then
  echo "dependency lockfiles are missing; run sh scripts/refresh-lockfiles.sh" >&2
  exit 1
fi
printf 'Validating commit %s\n' "$actual_sha"
if [ "$(rustc --version | awk '{print $2}')" != "1.100.0" ]; then
  echo "Rust 1.100.0 is required; use the pinned rust-toolchain.toml" >&2
  exit 1
fi
if [ "$(node --version)" != "v26.13.1" ] || [ "$(npm --version)" != "11.20.0" ]; then
  echo "Node.js 26.13.1 and npm 11.20.0 are required" >&2
  exit 1
fi

# Check new Rust files and files whose base revision is already formatted.
# Preserve existing formatting debt instead of silently rewriting source.
base_sha="${VALIDATION_BASE_SHA:-$(git rev-parse HEAD^)}"
git diff --check "$base_sha" "$actual_sha"
if grep -E 'cargo fmt' .github/workflows/rust-ci.yml scripts/validate.sh | grep -v -- '--check'; then
  echo "validation scripts must never invoke rustfmt in write mode" >&2
  exit 1
fi
changed_rust="$(git diff --name-only "$base_sha" "$actual_sha" -- '*.rs')"
if [ -n "$changed_rust" ]; then
  printf '%s\n' "$changed_rust" | while IFS= read -r path; do
    if [ ! -f "$path" ]; then
      continue
    fi
    if git cat-file -e "$base_sha:$path" 2>/dev/null; then
      base_file="$(mktemp "${TMPDIR:-/tmp}/rustfmt-base-XXXXXX.rs")"
      git show "$base_sha:$path" > "$base_file"
      if rustfmt --check --edition 2021 --config skip_children=true "$base_file" >/dev/null 2>&1; then
        rustfmt --check --edition 2021 --config skip_children=true "$path"
      else
        echo "Preserving pre-existing rustfmt drift in $path; new files remain checked."
      fi
      rm -f "$base_file"
      base_file=""
    else
      rustfmt --check --edition 2021 --config skip_children=true "$path"
    fi
  done
fi
format_fixture="$(mktemp "${TMPDIR:-/tmp}/rustfmt-regression-XXXXXX.rs")"
printf 'fn main( ){ println!("unformatted"); }\n' > "$format_fixture"
if rustfmt --check --edition 2021 "$format_fixture" >/dev/null 2>&1; then
  echo "rustfmt --check accepted an intentionally unformatted fixture" >&2
  exit 1
fi
rm -f "$format_fixture"
format_fixture=""
cargo --locked test --workspace --all-targets --exclude jenkins-contract-tests
cargo --locked clippy --workspace --all-targets -- -D warnings
cargo --locked test -p jenkins-contract-tests --test cross_component
cargo --locked run -p catalog-validator -- examples/catalog/catalog.json schemas/catalog.schema.json

rm -rf target/fixture-package target/fixture-package-repeat
SOURCE_DATE_EPOCH=0 cargo --locked run -p knowledge-builder -- build profiles/fixture.yml target/fixture-package
SOURCE_DATE_EPOCH=0 cargo --locked run -p knowledge-builder -- build profiles/fixture.yml target/fixture-package-repeat
diff -ru target/fixture-package target/fixture-package-repeat
cargo --locked run -p catalog-validator -- target/fixture-package/catalog.json schemas/catalog.schema.json
cargo --locked run -p jenkins-knowledge --bin jenkins-knowledge -- runtime --package target/fixture-package search deploy
cargo --locked run -p jenkins-knowledge --bin jenkins-knowledge -- --help
cargo --locked run -p jenkins-knowledge --bin jenkins-knowledge -- --version
JENKINS_KNOWLEDGE_PACKAGE=target/fixture-package cargo --locked run -p jenkins-knowledge --bin jenkins-knowledge -- runtime search deploy
JENKINS_KNOWLEDGE_PACKAGE=/missing cargo --locked run -p jenkins-knowledge --bin jenkins-knowledge -- runtime search deploy --package target/fixture-package
rm -rf target/cli-package
cargo --locked run -p jenkins-knowledge --bin jenkins-knowledge -- project build profiles/fixture.yml target/cli-package
cargo --locked run -p jenkins-knowledge --bin jenkins-knowledge -- project validate target/cli-package/catalog.json schemas/catalog.schema.json
JENKINS_KNOWLEDGE_PACKAGE=target/fixture-package cargo --locked run -p jenkins-knowledge --bin jenkins-knowledge -- config show
cargo --locked run -p jenkins-knowledge --bin jenkins-knowledge -- completion generate bash | grep -q 'complete -F'
cargo --locked run -p jenkins-knowledge --bin jenkins-knowledge -- completion generate zsh | grep -q '#compdef'
cargo --locked run -p jenkins-knowledge --bin jenkins-knowledge -- completion generate fish | grep -q 'complete -c jenkins-knowledge'
cargo --locked build -p jenkins-runtime --bin jenkins-mcp
cargo --locked build -p jenkins-knowledge
npm --prefix editors/vscode ci --ignore-scripts --no-audit --no-fund
npm --prefix editors/vscode test


cargo --locked build --release -p knowledge-builder -p catalog-validator -p jenkins-runtime -p jenkins-knowledge
docker build --file Dockerfile.builder --tag jenkins-knowledge-builder:local .
docker build --file Dockerfile.runtime --tag jenkins-knowledge-runtime:local .
BUILDER_IMAGE=jenkins-knowledge-builder:local RUNTIME_IMAGE=jenkins-knowledge-runtime:local bash .github/scripts/container-smoke.sh

# Clean up only temporary formatter fixtures; lockfiles are tracked inputs.
cleanup
trap - EXIT

# Validation must leave the checked-out commit untouched.
git diff --exit-code HEAD --
git diff --exit-code HEAD -- Cargo.lock editors/vscode/package-lock.json
if [ -n "$(git status --porcelain --untracked-files=all)" ]; then
  echo "validation left untracked or modified files in the working tree:" >&2
  git status --short >&2
  exit 1
fi
