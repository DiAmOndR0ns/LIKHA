// Zero-dependency VS Code LSP + DAP client for Likha (`likha lsp` and `likha dap`).
const vscode = require("vscode");
const { spawn } = require("child_process");

class LikhaLspClient {
  constructor(executablePath, outputChannel, diagnostics) {
    this.executablePath = executablePath;
    this.output = outputChannel;
    this.diagnostics = diagnostics;
    this.proc = null;
    this.nextId = 1;
    this.pending = new Map();
    this.buffer = Buffer.alloc(0);
    this.ready = false;
  }

  async start() {
    this.output.appendLine(`Starting Likha LSP: ${this.executablePath} lsp`);
    this.proc = spawn(this.executablePath, ["lsp"], {
      stdio: ["pipe", "pipe", "pipe"],
      shell: false,
    });

    if (this.proc.stdin) {
      this.proc.stdin.on("error", () => {
        // Ignore EPIPE when the LSP child process exits during shutdown.
      });
    }

    this.proc.on("error", (err) => {
      this.output.appendLine(`Failed to start Likha LSP: ${err.message}`);
      vscode.window.showWarningMessage(
        `Likha LSP could not start ('${this.executablePath} lsp'): ${err.message}. Set "likha.executablePath" in Settings if needed.`
      );
    });

    this.proc.stderr.on("data", (chunk) => {
      this.output.appendLine(`[likha-lsp stderr] ${chunk.toString("utf8")}`);
    });

    this.proc.stdout.on("data", (chunk) => {
      this.onData(chunk);
    });

    this.proc.on("exit", (code) => {
      this.output.appendLine(`Likha LSP exited with code ${code}`);
      this.ready = false;
      for (const { reject } of this.pending.values()) {
        reject(new Error("Likha LSP exited"));
      }
      this.pending.clear();
    });

    const rootUri =
      vscode.workspace.workspaceFolders && vscode.workspace.workspaceFolders.length > 0
        ? vscode.workspace.workspaceFolders[0].uri.toString()
        : null;

    await this.sendRequest("initialize", {
      processId: process.pid,
      rootUri,
      capabilities: {},
    });
    this.sendNotification("initialized", {});
    this.ready = true;
    this.output.appendLine("Likha LSP initialized.");
  }

  onData(chunk) {
    this.buffer = Buffer.concat([this.buffer, chunk]);
    while (true) {
      const headerEnd = this.buffer.indexOf("\r\n\r\n");
      if (headerEnd === -1) return;
      const headerText = this.buffer.slice(0, headerEnd).toString("ascii");
      const match = /Content-Length:\s*(\d+)/i.exec(headerText);
      if (!match) {
        this.buffer = this.buffer.slice(headerEnd + 4);
        continue;
      }
      const len = parseInt(match[1], 10);
      const total = headerEnd + 4 + len;
      if (this.buffer.length < total) return;

      const body = this.buffer.slice(headerEnd + 4, total).toString("utf8");
      this.buffer = this.buffer.slice(total);

      let msg;
      try {
        msg = JSON.parse(body);
      } catch (e) {
        this.output.appendLine(`Invalid JSON from LSP: ${e.message}`);
        continue;
      }
      this.handleMessage(msg);
    }
  }

  handleMessage(msg) {
    if (msg.id !== undefined && this.pending.has(msg.id)) {
      const { resolve, reject } = this.pending.get(msg.id);
      this.pending.delete(msg.id);
      if (msg.error) {
        reject(new Error(msg.error.message || "LSP error"));
      } else {
        resolve(msg.result);
      }
      return;
    }

    if (msg.method === "textDocument/publishDiagnostics" && msg.params) {
      const uri = vscode.Uri.parse(msg.params.uri);
      const list = (msg.params.diagnostics || []).map((d) => {
        const start = new vscode.Position(d.range.start.line, d.range.start.character);
        const end = new vscode.Position(d.range.end.line, d.range.end.character);
        const severity =
          d.severity === 2
            ? vscode.DiagnosticSeverity.Warning
            : vscode.DiagnosticSeverity.Error;
        const diag = new vscode.Diagnostic(new vscode.Range(start, end), d.message, severity);
        diag.source = d.source || "likha";
        return diag;
      });
      this.diagnostics.set(uri, list);
    }
  }

  writeMessage(obj) {
    if (!this.proc || !this.proc.stdin.writable) return;
    const json = JSON.stringify(obj);
    const bytes = Buffer.from(json, "utf8");
    const header = `Content-Length: ${bytes.length}\r\n\r\n`;
    this.proc.stdin.write(header, "ascii");
    this.proc.stdin.write(bytes);
  }

  sendNotification(method, params) {
    this.writeMessage({ jsonrpc: "2.0", method, params });
  }

  sendRequest(method, params) {
    return new Promise((resolve, reject) => {
      const id = this.nextId++;
      this.pending.set(id, { resolve, reject });
      this.writeMessage({ jsonrpc: "2.0", id, method, params });
    });
  }

  async stop() {
    if (!this.proc) return;
    try {
      await this.sendRequest("shutdown", null);
      this.sendNotification("exit", null);
    } catch {
      // Ignore shutdown races
    }
    this.proc.kill();
    this.proc = null;
  }
}

let client = null;

function mapCompletionKind(k) {
  const table = {
    2: vscode.CompletionItemKind.Method,
    3: vscode.CompletionItemKind.Function,
    6: vscode.CompletionItemKind.Variable,
    7: vscode.CompletionItemKind.Class,
    9: vscode.CompletionItemKind.Module,
    10: vscode.CompletionItemKind.Property,
    14: vscode.CompletionItemKind.Keyword,
  };
  return table[k] || vscode.CompletionItemKind.Text;
}

async function activate(context) {
  const output = vscode.window.createOutputChannel("Likha Language Server");
  const diagnostics = vscode.languages.createDiagnosticCollection("likha");
  context.subscriptions.push(output, diagnostics);

  const cfg = vscode.workspace.getConfiguration("likha");
  const exePath = cfg.get("executablePath", "likha") || "likha";

  // Register Debug Adapter Protocol (DAP) support (`likha dap`) for F5 debugging.
  if (vscode.debug && typeof vscode.debug.registerDebugAdapterDescriptorFactory === "function") {
    context.subscriptions.push(
      vscode.debug.registerDebugAdapterDescriptorFactory("likha", {
        createDebugAdapterDescriptor() {
          const currentExe =
            vscode.workspace.getConfiguration("likha").get("executablePath", "likha") || "likha";
          return new vscode.DebugAdapterExecutable(currentExe, ["dap"]);
        },
      })
    );
  }

  if (vscode.debug && typeof vscode.debug.registerDebugConfigurationProvider === "function") {
    context.subscriptions.push(
      vscode.debug.registerDebugConfigurationProvider("likha", {
        resolveDebugConfiguration(_folder, config) {
          if (!config.type && !config.request && !config.name) {
            const editor = vscode.window.activeTextEditor;
            if (editor && editor.document.languageId === "likha") {
              config.type = "likha";
              config.name = "Debug Current Likha File";
              config.request = "launch";
              config.program = "${file}";
              config.stopOnEntry = false;
            }
          }
          if (!config.program) {
            return vscode.window
              .showInformationMessage("Cannot find a Likha (.src) program to debug.")
              .then(() => undefined);
          }
          return config;
        },
      })
    );
  }

  client = new LikhaLspClient(exePath, output, diagnostics);
  try {
    await client.start();
  } catch {
    return;
  }

  const syncOpen = (doc) => {
    if (doc.languageId !== "likha") return;
    client.sendNotification("textDocument/didOpen", {
      textDocument: {
        uri: doc.uri.toString(),
        languageId: "likha",
        version: doc.version,
        text: doc.getText(),
      },
    });
  };

  for (const doc of vscode.workspace.textDocuments) {
    syncOpen(doc);
  }

  context.subscriptions.push(
    vscode.workspace.onDidOpenTextDocument(syncOpen),
    vscode.workspace.onDidChangeTextDocument((event) => {
      if (event.document.languageId !== "likha" || !client.ready) return;
      client.sendNotification("textDocument/didChange", {
        textDocument: {
          uri: event.document.uri.toString(),
          version: event.document.version,
        },
        contentChanges: [{ text: event.document.getText() }],
      });
    }),
    vscode.workspace.onDidSaveTextDocument((doc) => {
      if (doc.languageId !== "likha" || !client.ready) return;
      client.sendNotification("textDocument/didSave", {
        textDocument: { uri: doc.uri.toString() },
        text: doc.getText(),
      });
    }),
    vscode.workspace.onDidCloseTextDocument((doc) => {
      if (doc.languageId !== "likha" || !client.ready) return;
      client.sendNotification("textDocument/didClose", {
        textDocument: { uri: doc.uri.toString() },
      });
    })
  );

  const selector = { language: "likha" };

  context.subscriptions.push(
    vscode.languages.registerCompletionItemProvider(
      selector,
      {
        async provideCompletionItems(document, position) {
          if (!client.ready) return [];
          const res = await client.sendRequest("textDocument/completion", {
            textDocument: { uri: document.uri.toString() },
            position: { line: position.line, character: position.character },
          });
          if (!Array.isArray(res)) return [];
          return res.map((item) => {
            const ci = new vscode.CompletionItem(item.label, mapCompletionKind(item.kind));
            if (item.detail) ci.detail = item.detail;
            if (item.documentation && item.documentation.value) {
              ci.documentation = new vscode.MarkdownString(item.documentation.value);
            }
            return ci;
          });
        },
      },
      "."
    ),
    vscode.languages.registerHoverProvider(selector, {
      async provideHover(document, position) {
        if (!client.ready) return null;
        const res = await client.sendRequest("textDocument/hover", {
          textDocument: { uri: document.uri.toString() },
          position: { line: position.line, character: position.character },
        });
        if (!res || !res.contents || !res.contents.value) return null;
        return new vscode.Hover(new vscode.MarkdownString(res.contents.value));
      },
    }),
    vscode.languages.registerDefinitionProvider(selector, {
      async provideDefinition(document, position) {
        if (!client.ready) return null;
        const res = await client.sendRequest("textDocument/definition", {
          textDocument: { uri: document.uri.toString() },
          position: { line: position.line, character: position.character },
        });
        if (!res || !res.uri || !res.range) return null;
        const uri = vscode.Uri.parse(res.uri);
        const pos = new vscode.Position(res.range.start.line, res.range.start.character);
        return new vscode.Location(uri, pos);
      },
    }),
    vscode.languages.registerSignatureHelpProvider(
      selector,
      {
        async provideSignatureHelp(document, position) {
          if (!client.ready) return null;
          const res = await client.sendRequest("textDocument/signatureHelp", {
            textDocument: { uri: document.uri.toString() },
            position: { line: position.line, character: position.character },
          });
          if (!res || !Array.isArray(res.signatures) || res.signatures.length === 0) {
            return null;
          }
          const help = new vscode.SignatureHelp();
          help.signatures = res.signatures.map((s) => {
            const info = new vscode.SignatureInformation(s.label, s.documentation || "");
            info.parameters = (s.parameters || []).map(
              (p) => new vscode.ParameterInformation(p.label)
            );
            return info;
          });
          help.activeSignature = res.activeSignature || 0;
          help.activeParameter = res.activeParameter || 0;
          return help;
        },
      },
      "(",
      ","
    ),
    vscode.languages.registerDocumentFormattingEditProvider(selector, {
      async provideDocumentFormattingEdits(document, options) {
        if (!client.ready) return [];
        const res = await client.sendRequest("textDocument/formatting", {
          textDocument: { uri: document.uri.toString() },
          options: {
            tabSize: options ? options.tabSize : 4,
            insertSpaces: options ? options.insertSpaces : true,
          },
        });
        if (!Array.isArray(res)) return [];
        return res.map((edit) => {
          const start = new vscode.Position(edit.range.start.line, edit.range.start.character);
          const end = new vscode.Position(edit.range.end.line, edit.range.end.character);
          return vscode.TextEdit.replace(new vscode.Range(start, end), edit.newText);
        });
      },
    })
  );
}

async function deactivate() {
  if (client) {
    await client.stop();
    client = null;
  }
}

module.exports = { activate, deactivate, LikhaLspClient, mapCompletionKind };
