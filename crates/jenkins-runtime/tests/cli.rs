use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{fs, path::Path, process::Command};

fn package() -> tempfile::TempDir {
    let directory = tempfile::tempdir().unwrap();
    let catalog_bytes = include_bytes!("../../../tests/fixtures/catalog-valid.json");
    let catalog: Value = serde_json::from_slice(catalog_bytes).unwrap();
    fs::write(directory.path().join("catalog.json"), catalog_bytes).unwrap();
    let checksum = Sha256::digest(catalog_bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let source_path = "sources/0123456789abcdef/vars/deployApp.groovy";
    let source_contents = b"def call(Map config) {\n    println config\n}\n";
    let source_file = directory.path().join(source_path);
    fs::create_dir_all(source_file.parent().unwrap()).unwrap();
    fs::write(&source_file, source_contents).unwrap();
    let source_checksum = Sha256::digest(source_contents)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let resource_path = "sources/0123456789abcdef/resources/config.bin";
    let resource_contents = [0x00, 0xff, 0x01];
    let resource_file = directory.path().join(resource_path);
    fs::create_dir_all(resource_file.parent().unwrap()).unwrap();
    fs::write(&resource_file, resource_contents).unwrap();
    let resource_checksum = Sha256::digest(resource_contents)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let mut checksums = serde_json::Map::new();
    checksums.insert("catalog.json".into(), json!(checksum));
    checksums.insert(source_path.into(), json!(source_checksum));
    checksums.insert(resource_path.into(), json!(resource_checksum));
    let mut revisions = serde_json::Map::new();
    let mut provenance = serde_json::Map::new();
    for source in catalog["sources"].as_array().unwrap() {
        let id = source["id"].as_str().unwrap();
        revisions.insert(id.into(), source["revision"].clone());
        provenance.insert(
            id.into(),
            json!({
                "name": source["name"],
                "kind": source["kind"],
                "revision": source["revision"],
                "url": source.get("url").cloned().unwrap_or(Value::Null)
            }),
        );
    }
    fs::write(
        directory.path().join("manifest.json"),
        json!({
            "packageVersion":"1.0.0",
            "catalogSchemaVersion":"1.0.0",
            "profile":"fixture-profile",
            "createdAt":"2026-01-01T00:00:00Z",
            "catalog":"catalog.json",
            "sourceRevisions":revisions,
            "provenance":provenance,
            "checksums":checksums,
            "sourceFiles":[
                {
                    "path":source_path,
                    "sourceId":"platform-lib",
                    "repository":"https://example.invalid/platform-lib",
                    "revision":"0123456789abcdef0123456789abcdef01234567",
                    "relativePath":"vars/deployApp.groovy",
                    "size":source_contents.len(),
                    "sha256":source_checksum
                },
                {
                    "path":resource_path,
                    "sourceId":"platform-lib",
                    "repository":"https://example.invalid/platform-lib",
                    "revision":"0123456789abcdef0123456789abcdef01234567",
                    "relativePath":"resources/config.bin",
                    "size":resource_contents.len(),
                    "sha256":resource_checksum
                }
            ],
            "toolVersions":{}
        })
        .to_string(),
    )
    .unwrap();
    directory
}

fn run_dir(package: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_jenkins-runtime"))
        .arg("--package")
        .arg(package)
        .args(args)
        .output()
        .unwrap()
}

fn run(package: &tempfile::TempDir, args: &[&str]) -> std::process::Output {
    run_dir(package.path(), args)
}

#[test]
fn cli_exposes_controller_plugin_source_type_and_context_queries() {
    let package = package();
    let filtered = run(
        &package,
        &[
            "list",
            "--controller",
            "jenkins-ci",
            "--source-kind",
            "jenkins-controller",
            "--context",
            "steps",
            "--kind",
            "step",
        ],
    );
    assert!(
        filtered.status.success(),
        "{}",
        String::from_utf8_lossy(&filtered.stderr)
    );
    let response: Value = serde_json::from_slice(&filtered.stdout).unwrap();
    assert_eq!(response["results"].as_array().unwrap().len(), 1);
    assert_eq!(response["results"][0]["name"], "sh");

    let detail = run(&package, &["get", "deployApp"]);
    assert!(
        detail.status.success(),
        "{}",
        String::from_utf8_lossy(&detail.stderr)
    );
    let detail: Value = serde_json::from_slice(&detail.stdout).unwrap();
    assert_eq!(detail["profile"], "fixture-profile");
    assert_eq!(
        detail["source"]["manifestProvenance"]["kind"],
        "shared-library"
    );
    assert_eq!(detail["confidence"], "inferred");

    for (command, field, expected) in [
        ("controller", "controller", "2.479.1"),
        ("plugins", "plugins", "workflow-basic-steps"),
        ("sources", "sources", "platform-lib"),
        ("steps", "steps", "sh"),
        ("globals", "globals", "deployApp"),
        ("declarative", "constructs", "agent"),
        ("types", "types", "ShellStep"),
        ("library-symbols", "symbols", "deployApp"),
    ] {
        let output = run(&package, &[command]);
        assert!(
            output.status.success(),
            "{command}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let value: Value = serde_json::from_slice(&output.stdout).unwrap();
        let rendered = value[field].to_string();
        assert!(
            rendered.contains(expected),
            "{command} did not include {expected}: {rendered}"
        );
    }

    let plugin_symbols = run(
        &package,
        &["plugin-symbols", "--plugin", "workflow-basic-steps"],
    );
    assert!(
        plugin_symbols.status.success(),
        "{}",
        String::from_utf8_lossy(&plugin_symbols.stderr)
    );
    let plugin_symbols: Value = serde_json::from_slice(&plugin_symbols.stdout).unwrap();
    assert_eq!(plugin_symbols["total"], 3);
    assert!(plugin_symbols["symbols"]
        .as_array()
        .unwrap()
        .iter()
        .all(|symbol| symbol["source"]["kind"] == "plugin"));
}

#[test]
fn cli_keeps_profile_isolation_explicit() {
    let package = package();
    let output = run(&package, &["--profile", "another-profile", "list"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("does not match package profile"));
}

#[test]
fn cli_resolves_symbols_and_reads_complete_or_bounded_source() {
    let package = package();
    let package_path = "sources/0123456789abcdef/vars/deployApp.groovy";
    let expected = "def call(Map config) {\n    println config\n}\n";

    let files = run(&package, &["source-files", "--source", "platform-lib"]);
    assert!(
        files.status.success(),
        "{}",
        String::from_utf8_lossy(&files.stderr)
    );
    let files: Value = serde_json::from_slice(&files.stdout).unwrap();
    assert_eq!(files["profile"], "fixture-profile");
    assert_eq!(files["total"], 2);
    assert_eq!(files["files"][0]["relativePath"], "resources/config.bin");
    assert_eq!(files["hasMore"], false);
    let source_page = run(
        &package,
        &["source-files", "--source", "platform-lib", "--limit", "1"],
    );
    let source_page: Value = serde_json::from_slice(&source_page.stdout).unwrap();
    assert_eq!(source_page["hasMore"], true);
    assert_eq!(source_page["nextOffset"], 1);
    let next_page = run(
        &package,
        &[
            "source-files",
            "--source",
            "platform-lib",
            "--limit",
            "1",
            "--offset",
            "1",
        ],
    );
    let next_page: Value = serde_json::from_slice(&next_page.stdout).unwrap();
    assert_eq!(
        next_page["files"][0]["relativePath"],
        "vars/deployApp.groovy"
    );

    let mapping = run(&package, &["symbol-source", "platform-lib:deployApp"]);
    assert!(
        mapping.status.success(),
        "{}",
        String::from_utf8_lossy(&mapping.stderr)
    );
    let mapping: Value = serde_json::from_slice(&mapping.stdout).unwrap();
    assert_eq!(mapping["sourcePayloadAvailable"], true);
    assert_eq!(
        mapping["files"][0]["revision"],
        "0123456789abcdef0123456789abcdef01234567"
    );

    let examples = run(&package, &["examples", "platform-lib:deployApp"]);
    assert!(
        examples.status.success(),
        "{}",
        String::from_utf8_lossy(&examples.stderr)
    );
    assert!(
        String::from_utf8_lossy(&examples.stdout)
            .contains("deployApp([environment: 'test'])")
    );

    let full = run(&package, &["source", package_path]);
    assert!(
        full.status.success(),
        "{}",
        String::from_utf8_lossy(&full.stderr)
    );
    let full: Value = serde_json::from_slice(&full.stdout).unwrap();
    assert_eq!(full["content"], expected);
    assert_eq!(full["complete"], true);
    assert_eq!(full["truncated"], false);

    let binary = run(
        &package,
        &["source", "sources/0123456789abcdef/resources/config.bin"],
    );
    assert!(
        binary.status.success(),
        "{}",
        String::from_utf8_lossy(&binary.stderr)
    );
    let binary: Value = serde_json::from_slice(&binary.stdout).unwrap();
    assert_eq!(binary["encoding"], "hex");
    assert_eq!(binary["contentHex"], "00ff01");

    let range = run(
        &package,
        &[
            "source",
            package_path,
            "--start-line",
            "2",
            "--end-line",
            "2",
        ],
    );
    assert!(
        range.status.success(),
        "{}",
        String::from_utf8_lossy(&range.stderr)
    );
    let range: Value = serde_json::from_slice(&range.stdout).unwrap();
    assert_eq!(range["content"], "    println config\n");
    assert_eq!(range["complete"], false);
    assert_eq!(range["range"]["startLine"], 2);

    let partial = run(&package, &["source", package_path, "--max-bytes", "8"]);
    assert!(
        partial.status.success(),
        "{}",
        String::from_utf8_lossy(&partial.stderr)
    );
    let partial: Value = serde_json::from_slice(&partial.stdout).unwrap();
    assert_eq!(partial["truncated"], true);
    assert_eq!(partial["complete"], false);
    assert_eq!(partial["nextByteOffset"], 8);

    let continued = run(
        &package,
        &[
            "source",
            package_path,
            "--max-bytes",
            "8",
            "--byte-offset",
            "8",
        ],
    );
    assert!(
        continued.status.success(),
        "{}",
        String::from_utf8_lossy(&continued.stderr)
    );
    let continued: Value = serde_json::from_slice(&continued.stdout).unwrap();
    assert_eq!(continued["startByteOffset"], 8);
    assert_eq!(continued["content"], "(Map con");

    let first_page = run(&package, &["list", "--limit", "1"]);
    let first_page: Value = serde_json::from_slice(&first_page.stdout).unwrap();
    assert_eq!(first_page["offset"], 0);
    assert_eq!(first_page["returned"], 1);
    assert_eq!(first_page["hasMore"], true);
    let second_page = run(&package, &["list", "--limit", "1", "--offset", "1"]);
    let second_page: Value = serde_json::from_slice(&second_page.stdout).unwrap();
    assert_eq!(second_page["offset"], 1);
    assert_eq!(second_page["returned"], 1);

    let human = run(&package, &["--format", "text", "source", package_path]);
    assert!(
        human.status.success(),
        "{}",
        String::from_utf8_lossy(&human.stderr)
    );
    assert!(String::from_utf8_lossy(&human.stdout).contains("def call(Map config)"));
}

#[test]
fn cli_rejects_unsafe_source_paths() {
    let package = package();
    let output = run(&package, &["source", "sources/../outside.groovy"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("unsafe checksum path"));
}

#[test]
fn cli_supports_realistic_plugin_pipeline_and_missing_evidence_workflows() {
    let package = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../jenkins-contract-tests/tests/fixtures/primary");

    // Discover a plugin API and inspect its exact signature.
    let plugin_search = run_dir(&package, &["search", "build", "--source-kind", "plugin"]);
    assert!(plugin_search.status.success());
    let plugin_search: Value = serde_json::from_slice(&plugin_search.stdout).unwrap();
    assert_eq!(plugin_search["results"].as_array().unwrap().len(), 2);
    let plugin_detail = run_dir(&package, &["get", "plugin-a:step:build"]);
    assert!(plugin_detail.status.success());
    let plugin_detail: Value = serde_json::from_slice(&plugin_detail.stdout).unwrap();
    assert_eq!(plugin_detail["signature"], "build(String job)");

    // Inspect the selected controller profile, plugin inventory, and a Pipeline step.
    let controller = run_dir(&package, &["controller"]);
    assert!(controller.status.success());
    let controller: Value = serde_json::from_slice(&controller.stdout).unwrap();
    assert_eq!(controller["controller"]["identity"]["id"], "controller-fixture");
    let plugins = run_dir(&package, &["plugins"]);
    assert!(plugins.status.success());
    let plugins: Value = serde_json::from_slice(&plugins.stdout).unwrap();
    assert!(!plugins["plugins"].as_array().unwrap().is_empty());
    let step = run_dir(&package, &["step", "sh"]);
    assert!(step.status.success());
    let step: Value = serde_json::from_slice(&step.stdout).unwrap();
    assert_eq!(step["signature"], "sh(String script)");
    let compatibility = run_dir(&package, &["compatibility"]);
    assert!(compatibility.status.success());
    let compatibility: Value = serde_json::from_slice(&compatibility.stdout).unwrap();
    assert!(compatibility["status"].is_string());

    // Absence from this package is not evidence that the API is absent from Jenkins.
    let missing = run_dir(&package, &["search", "definitelyMissingApi", "--source-kind", "plugin"]);
    assert!(missing.status.success());
    let missing: Value = serde_json::from_slice(&missing.stdout).unwrap();
    assert!(missing["results"].as_array().unwrap().is_empty());
    let unknown = run_dir(&package, &["get", "plugin-a:step:definitelyMissingApi"]);
    assert!(!unknown.status.success());
}
