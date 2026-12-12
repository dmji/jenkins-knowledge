# Unified CLI

The Jenkins Knowledge command-line interface provides one namespace-based entry point:

- `jenkins-knowledge` is the canonical command.

The unified command is built from the `jenkins-knowledge` Cargo package:

```sh
cargo build --release -p jenkins-knowledge
```

The CLI bundle exposes only `jenkins-knowledge` as the user-facing command. The LSP server is linked into the unified executable; no separate LSP binary is installed. Runtime queries execute in-process; no standalone Runtime CLI is installed.

## Command overview

```text
jenkins-knowledge
├── lsp start
├── mcp start
├── runtime <search|list|get|examples|step|steps|globals|declarative|types|...>
├── format <FILE> [--write]
├── lint <FILE> [--format text|json]
├── project <build|validate>
├── config <show|path>
├── completion generate <bash|zsh|fish>
└── version
```

Run `jenkins-knowledge --help` for the current command list. Every namespace supports `--help`; runtime leaf commands support command-specific help, for example:

```sh
jenkins-knowledge runtime --help
jenkins-knowledge runtime search --help
jenkins-knowledge format --help
jenkins-knowledge lint --help
jenkins-knowledge project --help
```

### Common commands

```sh
# Start the language server (stdio)
jenkins-knowledge lsp start

# Start the read-only MCP server
jenkins-knowledge mcp start --package ./target/fixture-package

# Search the selected package
jenkins-knowledge runtime search deploy --package ./target/fixture-package

# Package discovery also works when JENKINS_KNOWLEDGE_PACKAGE is set
export JENKINS_KNOWLEDGE_PACKAGE="$PWD/target/fixture-package"
jenkins-knowledge runtime search deploy

# Format Groovy to stdout; --write is required to modify the file
jenkins-knowledge format Jenkinsfile
jenkins-knowledge format Jenkinsfile --write

# Lint Groovy (exit 1 when findings exist); JSON is available for tooling
jenkins-knowledge lint Jenkinsfile
jenkins-knowledge lint Jenkinsfile --format json

# Build and validate
jenkins-knowledge project build profiles/fixture.yml target/fixture-package
jenkins-knowledge project validate target/fixture-package/catalog.json schemas/catalog.schema.json

# Inspect package selection
jenkins-knowledge config show
jenkins-knowledge config path
```

The standalone `jenkins-runtime` CLI has been removed. Use `jenkins-knowledge runtime ...` for package queries. The Runtime library remains shared by LSP, MCP, and the unified CLI; the LSP server is embedded in `jenkins-knowledge`.

## Package discovery and precedence

For Runtime and MCP commands, package selection uses this order:

1. Explicit `--package <directory|manifest.json>` or `-p`.
2. `JENKINS_KNOWLEDGE_PACKAGE`.
3. The nearest ancestor of the current working directory containing a valid `manifest.json` with a `catalog` field.

No new configuration file format is introduced. If no package can be selected, the command exits with an actionable error. An explicit package argument always wins over environment and directory discovery.

`config show` prints the selected path and its source; `config path` prints only the path. These commands use the same environment and directory discovery rules.

## Color

The root `--color` option accepts `auto`, `always`, or `never`:

- `auto` (default) colors CLI help and diagnostics only when the relevant output is a terminal.
- `auto` respects the `NO_COLOR` environment variable.
- `always` forces color for CLI-owned help and diagnostics.
- `never` disables color.

The dispatcher does not inject ANSI codes into Runtime JSON/text output or MCP/LSP protocol streams.

## Shell completion

Generate scripts to stdout:

```sh
jenkins-knowledge completion generate bash
jenkins-knowledge completion generate zsh
jenkins-knowledge completion generate fish
```

Install the generated scripts with the shell's standard paths:

```sh
# Bash
mkdir -p ~/.local/share/bash-completion/completions
jenkins-knowledge completion generate bash > ~/.local/share/bash-completion/completions/jenkins-knowledge

# Zsh (ensure ~/.zsh/completions is in fpath before compinit)
mkdir -p ~/.zsh/completions
jenkins-knowledge completion generate zsh > ~/.zsh/completions/_jenkins-knowledge

# Fish
mkdir -p ~/.config/fish/completions
jenkins-knowledge completion generate fish > ~/.config/fish/completions/jenkins-knowledge.fish
```

Restart the shell or reload its completion configuration after installing.

## Migration

The standalone Runtime CLI has been removed. Use `jenkins-knowledge runtime ...` for package queries; the former standalone Runtime command and argument forms are not supported. The optional `jenkins-mcp` executable remains a protocol adapter, not a legacy Runtime CLI entry point. Groovy formatting and linting are available directly through `jenkins-knowledge format` and `jenkins-knowledge lint`; neither command requires a Knowledge Package. Formatting writes to stdout by default and only changes a file when `--write` is supplied. Lint exits with status 1 when findings are present and supports text or JSON output.

## Optional local command alias

The release contains only the canonical `jenkins-knowledge` executable. If you prefer the shorter `jk` command, create an alias in your own shell; it is not installed or managed by Jenkins Knowledge.

**Linux (Bash or Zsh):** add this to `~/.bashrc` or `~/.zshrc`:

```sh
alias jk=jenkins-knowledge
```

**Fish:** add this to `~/.config/fish/config.fish`:

```fish
function jk
    jenkins-knowledge $argv
end
```

**Windows (PowerShell):** add this function to your PowerShell profile (create it with `New-Item -ItemType File -Force $PROFILE` if needed):

```powershell
function jk { jenkins-knowledge @args }
```

Open a new shell after saving the profile. The executable's directory must be on `PATH`, or use its full path in the alias/function.
