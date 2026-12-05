import {
  LSPClient, LSPPlugin, Workspace, type Transport, type WorkspaceFile,
  serverCompletion, hoverTooltips, serverDiagnostics, jumpToDefinitionKeymap, findReferencesKeymap,
} from "@codemirror/lsp-client";
import { keymap, type EditorView } from "@codemirror/view";
import { Text } from "@codemirror/state";
import { Channel, invoke } from "@tauri-apps/api/core";
import DOMPurify from "dompurify";
import { log, readFile } from "./tauri";

/**
 * Transport = JSON strings over Tauri IPC. The Rust bridge validates every
 * message (method allowlist, Project Folder URIs) before TexLab sees it.
 */
export async function connectTransport(): Promise<Transport> {
  const handlers = new Set<(m: string) => void>();
  const channel = new Channel<string>();
  channel.onmessage = (m) => { for (const h of handlers) h(m); };
  await invoke("lsp_connect", { onMessage: channel });
  return {
    send(message) {
      void invoke("lsp_send", { message }).catch((e) => log(`lsp_send failed: ${String(e)}`));
    },
    subscribe(h) { handlers.add(h); },
    unsubscribe(h) { handlers.delete(h); },
  };
}

/** Hover/completion docs: inert markup only; links lose their href (FR-04). */
export function sanitize(html: string): string {
  return DOMPurify.sanitize(html, {
    ALLOWED_TAGS: ["p", "br", "pre", "code", "em", "strong", "b", "i", "ul", "ol", "li", "span", "a", "hr", "h1", "h2", "h3", "h4", "blockquote"],
    ALLOWED_ATTR: ["class"],
  });
}

class SpikeFile implements WorkspaceFile {
  constructor(public uri: string, public languageId: string, public version: number, public doc: Text, public view: EditorView) {}
  getView() { return this.view; }
}

/**
 * Like the library's default workspace, plus cross-file navigation:
 * displayFile() asks the app to load the target file into the editor.
 */
export class SpikeWorkspace extends Workspace {
  files: SpikeFile[] = [];
  private versions: Record<string, number> = Object.create(null);
  static display: (uri: string) => Promise<EditorView | null> = async () => null;

  private nextVersion(uri: string) {
    return (this.versions[uri] = (this.versions[uri] ?? -1) + 1);
  }

  syncFiles() {
    const out = [];
    for (const file of this.files) {
      const plugin = LSPPlugin.get(file.view);
      if (!plugin || plugin.unsyncedChanges.empty) continue;
      out.push({ changes: plugin.unsyncedChanges, file, prevDoc: file.doc });
      file.doc = file.view.state.doc;
      file.version = this.nextVersion(file.uri);
      plugin.clear();
    }
    return out;
  }

  openFile(uri: string, languageId: string, view: EditorView) {
    const existing = this.files.find((f) => f.uri === uri);
    if (existing) { existing.view = view; return; }
    const file = new SpikeFile(uri, languageId, this.nextVersion(uri), view.state.doc, view);
    this.files.push(file);
    this.client.didOpen(file);
  }

  closeFile(uri: string) {
    const file = this.files.find((f) => f.uri === uri);
    if (!file) return;
    this.files = this.files.filter((f) => f !== file);
    this.client.didClose(uri);
  }

  /** Files that are not open (e.g. other files in a references list) are read from disk. */
  async requestFile(uri: string): Promise<WorkspaceFile | null> {
    const open = this.files.find((f) => f.uri === uri);
    if (open) return open;
    try {
      const text = await readFile(uri);
      return { uri, languageId: uri.endsWith(".bib") ? "bibtex" : "latex", version: 0, doc: Text.of(text.split(/\r\n?|\n/)), getView: () => null };
    } catch {
      return null;
    }
  }

  displayFile(uri: string) {
    return SpikeWorkspace.display(uri);
  }
}

export async function createClient(rootUri: string): Promise<LSPClient> {
  const transport = await connectTransport();
  const client = new LSPClient({
    rootUri,
    timeout: 10_000,
    sanitizeHTML: sanitize,
    workspace: (c) => new SpikeWorkspace(c),
    extensions: [
      serverCompletion(),
      hoverTooltips(),
      serverDiagnostics(),
      keymap.of([...jumpToDefinitionKeymap, ...findReferencesKeymap]),
    ],
  });
  client.connect(transport);
  await client.initializing;
  return client;
}
