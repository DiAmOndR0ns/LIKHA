// Automated test suite for the Likha VS Code extension (zero external npm dependencies).
// Run with: node editors/vscode-likha/test/extension.test.js

const assert = require("assert");
const fs = require("fs");
const path = require("path");
const Module = require("module");
const { spawnSync } = require("child_process");

const EXT_DIR = path.resolve(__dirname, "..");
const REPO_ROOT = path.resolve(EXT_DIR, "..", "..");

let passed = 0;
let failed = 0;

async function runTest(name, fn) {
  try {
    await fn();
    passed += 1;
    console.log(`  ok   ${name}`);
  } catch (err) {
    failed += 1;
    console.error(`  FAIL ${name}`);
    console.error(`       ${err.stack || err.message}`);
  }
}

function readJson(relPath) {
  const fullPath = path.join(EXT_DIR, relPath);
  const raw = fs.readFileSync(fullPath, "utf8");
  return JSON.parse(raw);
}

function collectRegexes(node, out) {
  if (!node || typeof node !== "object") return;
  if (Array.isArray(node)) {
    for (const item of node) collectRegexes(item, out);
    return;
  }
  for (const key of ["match", "begin", "end"]) {
    if (typeof node[key] === "string") {
      out.push({ key, pattern: node[key] });
    }
  }
  for (const val of Object.values(node)) {
    collectRegexes(val, out);
  }
}

function findLikhaExecutable() {
  const candidates = [
    path.join(REPO_ROOT, "target", "debug", process.platform === "win32" ? "likha.exe" : "likha"),
    path.join(REPO_ROOT, "target", "release", process.platform === "win32" ? "likha.exe" : "likha"),
    "likha",
  ];
  for (const cand of candidates) {
    if (cand !== "likha" && !fs.existsSync(cand)) continue;
    const probe = spawnSync(cand, ["--version"], { encoding: "utf8" });
    if (probe.status === 0 && (probe.stdout || "").includes("Likha")) {
      return cand;
    }
  }
  return null;
}

function frameMessage(obj) {
  const body = JSON.stringify(obj);
  return `Content-Length: ${Buffer.byteLength(body, "utf8")}\r\n\r\n${body}`;
}

async function main() {
  console.log("Running Likha VS Code extension tests...");

  await runTest("package.json declares language, grammar, snippets, formatting, and DAP debugger", () => {
    const pkg = readJson("package.json");
    const cargoToml = fs.readFileSync(path.join(REPO_ROOT, "Cargo.toml"), "utf8");
    const cargoVerMatch = cargoToml.match(/^version\s*=\s*"([^"]+)"/m);
    assert.ok(cargoVerMatch, "could not read version from Cargo.toml");
    assert.strictEqual(pkg.name, "likha-lang");
    assert.strictEqual(pkg.version, cargoVerMatch[1]);
    assert.strictEqual(pkg.main, "./extension.js");
    assert.ok(pkg.contributes.languages.some((l) => l.id === "likha" && l.extensions.includes(".src")));
    assert.ok(pkg.contributes.grammars.some((g) => g.scopeName === "source.likha"));
    assert.ok(pkg.contributes.snippets.some((s) => s.language === "likha"));
    assert.ok(
      pkg.contributes.debuggers.some((d) => d.type === "likha" && d.languages.includes("likha")),
      "expected 'likha' debugger contribution"
    );
    assert.ok(pkg.contributes.configuration.properties["likha.executablePath"]);
  });

  await runTest("language-configuration.json is valid and defines comments and brackets", () => {
    const cfg = readJson("language-configuration.json");
    assert.strictEqual(cfg.comments.lineComment, "#");
    assert.ok(Array.isArray(cfg.brackets) && cfg.brackets.length >= 3);
  });

  await runTest("likha.tmLanguage.json is valid and all regexes compile cleanly", () => {
    const grammar = readJson(path.join("syntaxes", "likha.tmLanguage.json"));
    assert.strictEqual(grammar.scopeName, "source.likha");
    const regexes = [];
    collectRegexes(grammar, regexes);
    assert.ok(regexes.length >= 10, "expected grammar rules");
    for (const { key, pattern } of regexes) {
      // Compile every TextMate regex under JS RegExp to catch syntax mistakes
      assert.doesNotThrow(() => new RegExp(pattern), `Invalid regex for ${key}: ${pattern}`);
    }
  });

  await runTest("snippets/likha.json has unique prefixes and non-empty bodies", () => {
    const snippets = readJson(path.join("snippets", "likha.json"));
    const entries = Object.entries(snippets);
    assert.ok(entries.length >= 10, `expected >= 10 snippets, got ${entries.length}`);
    const seen = new Set();
    for (const [name, def] of entries) {
      assert.ok(typeof def.prefix === "string" && def.prefix.length > 0, `missing prefix for ${name}`);
      assert.ok(!seen.has(def.prefix), `duplicate snippet prefix: ${def.prefix}`);
      seen.add(def.prefix);
      assert.ok(Array.isArray(def.body) && def.body.length > 0, `empty body for ${name}`);
    }
  });

  await runTest("extension.js activates with mocked vscode API and registers LSP + DAP + formatting", async () => {
    const registered = {
      completion: 0,
      hover: 0,
      definition: 0,
      signatureHelp: 0,
      formatting: 0,
      dapFactory: 0,
      dapConfig: 0,
    };

    const likhaExe = findLikhaExecutable();
    const mockVscode = {
      CompletionItemKind: {
        Method: 2,
        Function: 3,
        Variable: 6,
        Class: 7,
        Module: 9,
        Property: 10,
        Keyword: 14,
        Text: 1,
      },
      DiagnosticSeverity: { Error: 0, Warning: 1 },
      Position: class {
        constructor(line, character) {
          this.line = line;
          this.character = character;
        }
      },
      Range: class {
        constructor(start, end) {
          this.start = start;
          this.end = end;
        }
      },
      TextEdit: {
        replace(range, newText) {
          return { range, newText };
        },
      },
      DebugAdapterExecutable: class {
        constructor(command, args) {
          this.command = command;
          this.args = args;
        }
      },
      Uri: { parse: (s) => ({ toString: () => s }) },
      window: {
        activeTextEditor: null,
        createOutputChannel: () => ({ appendLine() {}, dispose() {} }),
        showWarningMessage: () => {},
        showInformationMessage: async () => undefined,
      },
      workspace: {
        workspaceFolders: [],
        textDocuments: [],
        getConfiguration: () => ({
          get: (key, def) => (key === "executablePath" && likhaExe ? likhaExe : def),
        }),
        onDidOpenTextDocument: () => ({ dispose() {} }),
        onDidChangeTextDocument: () => ({ dispose() {} }),
        onDidSaveTextDocument: () => ({ dispose() {} }),
        onDidCloseTextDocument: () => ({ dispose() {} }),
      },
      languages: {
        createDiagnosticCollection: () => ({ set() {}, dispose() {} }),
        registerCompletionItemProvider: () => {
          registered.completion += 1;
          return { dispose() {} };
        },
        registerHoverProvider: () => {
          registered.hover += 1;
          return { dispose() {} };
        },
        registerDefinitionProvider: () => {
          registered.definition += 1;
          return { dispose() {} };
        },
        registerSignatureHelpProvider: () => {
          registered.signatureHelp += 1;
          return { dispose() {} };
        },
        registerDocumentFormattingEditProvider: () => {
          registered.formatting += 1;
          return { dispose() {} };
        },
      },
      debug: {
        registerDebugAdapterDescriptorFactory: (_type, factory) => {
          registered.dapFactory += 1;
          const desc = factory.createDebugAdapterDescriptor();
          assert.deepStrictEqual(desc.args, ["dap"]);
          return { dispose() {} };
        },
        registerDebugConfigurationProvider: () => {
          registered.dapConfig += 1;
          return { dispose() {} };
        },
      },
    };

    const origLoad = Module._load;
    Module._load = function (request, parent, isMain) {
      if (request === "vscode") return mockVscode;
      return origLoad.apply(this, arguments);
    };

    try {
      const extPath = path.join(EXT_DIR, "extension.js");
      delete require.cache[require.resolve(extPath)];
      const ext = require(extPath);
      const context = { subscriptions: [] };
      await ext.activate(context);
      assert.strictEqual(registered.dapFactory, 1, "DAP descriptor factory should register");
      assert.strictEqual(registered.dapConfig, 1, "DAP config provider should register");
      if (likhaExe) {
        assert.strictEqual(registered.completion, 1);
        assert.strictEqual(registered.hover, 1);
        assert.strictEqual(registered.definition, 1);
        assert.strictEqual(registered.signatureHelp, 1);
        assert.strictEqual(registered.formatting, 1);
      }
      await ext.deactivate();
    } finally {
      Module._load = origLoad;
    }
  });

  await runTest("live likha lsp formatting + likha dap initialize handshake (when likha binary is built)", () => {
    const likhaExe = findLikhaExecutable();
    if (!likhaExe) {
      console.log("       (skipped live binary check — build with `cargo build` first)");
      return;
    }

    // 1. Live LSP formatting check
    const lspInput =
      frameMessage({ jsonrpc: "2.0", id: 1, method: "initialize", params: {} }) +
      frameMessage({
        jsonrpc: "2.0",
        method: "textDocument/didOpen",
        params: {
          textDocument: {
            uri: "file:///tmp/fmt_test.src",
            languageId: "likha",
            version: 1,
            text: "let x=1+2\nprint(x)\n",
          },
        },
      }) +
      frameMessage({
        jsonrpc: "2.0",
        id: 2,
        method: "textDocument/formatting",
        params: { textDocument: { uri: "file:///tmp/fmt_test.src" }, options: { tabSize: 4, insertSpaces: true } },
      }) +
      frameMessage({ jsonrpc: "2.0", id: 3, method: "shutdown", params: null }) +
      frameMessage({ jsonrpc: "2.0", method: "exit", params: null });

    const lspRes = spawnSync(likhaExe, ["lsp"], { input: lspInput, encoding: "utf8" });
    assert.strictEqual(lspRes.status, 0, `likha lsp failed: ${lspRes.stderr}`);
    assert.ok(lspRes.stdout.includes("let x = 1 + 2"), `expected formatted code in LSP output: ${lspRes.stdout}`);

    // 2. Live DAP initialize handshake check
    const dapInput =
      frameMessage({ seq: 1, type: "request", command: "initialize", arguments: { adapterID: "likha" } }) +
      frameMessage({ seq: 2, type: "request", command: "disconnect" });

    const dapRes = spawnSync(likhaExe, ["dap"], { input: dapInput, encoding: "utf8" });
    assert.strictEqual(dapRes.status, 0, `likha dap failed: ${dapRes.stderr}`);
    assert.ok(dapRes.stdout.includes('"event":"initialized"'), `expected initialized event: ${dapRes.stdout}`);
  });

  console.log(`\nExtension test summary: ${passed} passed, ${failed} failed.`);
  if (failed > 0) process.exit(1);
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
