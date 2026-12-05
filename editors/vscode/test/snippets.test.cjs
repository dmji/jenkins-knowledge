const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const groups = [require("../snippets/groovy.json"), require("../snippets/jenkinsfile.json")];

test("snippets cover the standard Groovy and Jenkins Pipeline constructs", () => {
  const snippets = groups.flatMap((group) => Object.values(group));
  const prefixes = new Set(snippets.map((snippet) => snippet.prefix));
  for (const prefix of ["g-if", "g-ife", "g-switch", "g-for", "g-while", "g-do-while", "g-each", "g-closure", "g-def", "g-class", "g-constructor", "g-try", "g-list", "g-map", "g-find", "g-collect", "j-pipeline", "j-stage", "j-post", "j-parallel", "j-node", "j-credentials"]) {
    assert.ok(prefixes.has(prefix), "missing snippet prefix: " + prefix);
  }
  for (const snippet of snippets) {
    assert.ok(snippet.description, "snippet description is required");
    assert.ok(snippet.body.some((line) => /\$\{[0-9]+(?::[^}]*)?\}/.test(line)), snippet.prefix + " must contain a tab stop");
  }
});

test("snippet files are registered for Groovy documents", () => {
  const manifest = JSON.parse(fs.readFileSync(path.join(__dirname, "..", "package.json"), "utf8"));
  assert.deepEqual(manifest.contributes.snippets.map(({ language }) => language), ["groovy", "groovy"]);
});
