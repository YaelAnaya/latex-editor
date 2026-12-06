// The language client's view of the open documents (M3-02). The editor shows
// one CodeMirror view whose state is swapped per tab, and buffers also change
// while hidden (watcher reloads, recovery), so files follow the buffer
// registry, not the view: each sync diffs the last text sent against the
// buffer's current text.
import { LSPPlugin, Workspace, type WorkspaceFile } from "@codemirror/lsp-client";
import { diff } from "@codemirror/merge";
import { ChangeSet, Text, type TransactionSpec } from "@codemirror/state";
import type { EditorView } from "@codemirror/view";
import { languageOf, toPath, toUri } from "./uri";

/** What the workspace needs from the app (kept narrow so tests can drive it). */
export interface WorkspaceHost {
  rootUri: string;
  /** Paths of every open buffer. */
  paths(): string[];
  /** A buffer's current document, or null when it isn't open. */
  current(path: string): Text | null;
  /** Reads a file that isn't open (references in other files). */
  read(path: string): Promise<string | null>;
  /** Opens the path in a tab and returns the view showing it. */
  display(path: string): Promise<EditorView | null>;
}

export class EditorFile implements WorkspaceFile {
  view: EditorView | null = null;
  /** The plugin for this file is being created: don't consult it yet. */
  attaching = false;
  constructor(
    readonly uri: string,
    readonly path: string,
    readonly languageId: string,
    public version: number,
    /** The text the server has. */
    public doc: Text,
  ) {}
  getView() {
    return this.view;
  }
}

/** The changes from `a` to `b` as a ChangeSet over `a`. */
export function changesBetween(a: Text, b: Text): ChangeSet {
  const before = a.toString();
  const after = b.toString();
  return ChangeSet.of(
    diff(before, after).map((c) => ({ from: c.fromA, to: c.toA, insert: after.slice(c.fromB, c.toB) })),
    a.length,
  );
}

export class EditorWorkspace extends Workspace {
  files: EditorFile[] = [];
  /** Monotonic per URI for the client's lifetime, across reopenings (generations). */
  private versions = new Map<string, number>();

  constructor(
    client: ConstructorParameters<typeof Workspace>[0],
    private host: WorkspaceHost,
  ) {
    super(client);
  }

  private nextVersion(uri: string) {
    const v = (this.versions.get(uri) ?? 0) + 1;
    this.versions.set(uri, v);
    return v;
  }

  uriOf(path: string) {
    return toUri(this.host.rootUri, path);
  }

  /** Project-relative path of a URI, or null when it is outside the Project Folder. */
  pathOf(uri: string): string | null {
    return toPath(this.host.rootUri, uri);
  }

  /** A buffer was created (or replaced) for `path`: (re)open it on the server. */
  track(path: string, notify = true) {
    const languageId = languageOf(path);
    const doc = this.host.current(path);
    if (!languageId || !doc) return;
    const uri = this.uriOf(path);
    const old = this.getFile(uri) as EditorFile | null;
    if (old) this.untrack(path, notify);
    const file = new EditorFile(uri, path, languageId, this.nextVersion(uri), doc);
    file.view = old?.view ?? null;
    this.files.push(file);
    if (notify) this.client.didOpen(file);
  }

  /** The buffer was dropped. */
  untrack(path: string, notify = true) {
    const uri = this.uriOf(path);
    const file = this.getFile(uri);
    if (!file) return;
    this.files = this.files.filter((f) => f !== file);
    if (notify) this.client.didClose(uri);
  }

  /** Opens every buffer that is already open when the client connects. */
  connected() {
    this.files = [];
    for (const p of this.host.paths()) this.track(p, false);
    super.connected();
  }

  syncFiles() {
    const out: { changes: ChangeSet; file: WorkspaceFile; prevDoc: Text }[] = [];
    for (const file of this.files) {
      const now = this.host.current(file.path);
      if (!now || now === file.doc) continue;
      const plugin = file.view && !file.attaching ? LSPPlugin.get(file.view) : null;
      const shown = plugin?.view.state.doc === now ? plugin : null;
      // The plugin's own record is exact when it saw every change since the last sync.
      const changes = shown && shown.syncedDoc === file.doc ? shown.unsyncedChanges : changesBetween(file.doc, now);
      out.push({ changes, file, prevDoc: file.doc });
      file.doc = now;
      file.version = this.nextVersion(file.uri);
      shown?.clear();
    }
    return out;
  }

  /** Called by the plugin when the view shows this file's state. */
  openFile(uri: string, _languageId: string, view: EditorView) {
    const file = this.getFile(uri) as EditorFile | null;
    if (!file) return;
    file.view = view;
    // Edits made while hidden reach the server before the plugin takes its baseline.
    if (file.doc !== view.state.doc) {
      file.attaching = true;
      try {
        this.client.sync();
      } finally {
        file.attaching = false;
      }
    }
  }

  /** The view moved to another tab: the file stays open on the server. */
  closeFile(uri: string, view?: EditorView) {
    const file = this.getFile(uri) as EditorFile | null;
    if (file && (view === undefined || file.view === view)) file.view = null;
  }

  /** Edits proposed by the server are never applied (TRD §4: no server-driven edits). */
  updateFile(_uri: string, _update: TransactionSpec) {}

  async requestFile(uri: string): Promise<WorkspaceFile | null> {
    const open = this.getFile(uri);
    if (open) return open;
    const path = toPath(this.host.rootUri, uri);
    const languageId = path && languageOf(path);
    if (!path || !languageId) return null;
    const text = await this.host.read(path);
    if (text === null) return null;
    return { uri, languageId, version: 0, doc: Text.of(text.split(/\r\n?|\n/)), getView: () => null };
  }

  displayFile(uri: string): Promise<EditorView | null> {
    const path = toPath(this.host.rootUri, uri);
    return path ? this.host.display(path) : Promise.resolve(null);
  }
}
