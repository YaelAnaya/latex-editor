// The editor's language client (M3-02): @codemirror/lsp-client over a Tauri
// channel to the Rust bridge, which owns TexLab's lifecycle and policy (M3-01).
import { LSPClient, type Transport } from "@codemirror/lsp-client";
import { EditorView } from "@codemirror/view";
import { lspDiagnostics } from "@/features/diagnostics/lspDiagnostics";
import { useEditor } from "@/features/editor/editorStore";
import { bufferPaths, getBuffer, onBufferEvent, setLspExtension } from "@/features/editor/registry";
import { useLsp } from "@/features/workspace/useLspStatus";
import { ipc } from "@/shared/ipc";
import { useWorkspace } from "@/shared/workspace/workspaceStore";
import { codeNavigation } from "./codeNavigation";
import { completion, GUARDED, guardResponse } from "./completion";
import { sanitize } from "./sanitize";
import { languageOf } from "./uri";
import { EditorWorkspace } from "./workspace";

/** Edits reach the server this long after typing stops (requests sync first anyway). */
export const SYNC_DELAY = 300;

interface Connection {
  projectId: string;
  client: LSPClient;
  workspace: EditorWorkspace;
  stop(): void;
}

let current: Connection | null = null;
/** Bumped by every connect/disconnect, so a slow connect can't install itself late. */
let epoch = 0;

/** The connected client, if any (features add their extensions through it). */
export function lspConnection(): { client: LSPClient; workspace: EditorWorkspace } | null {
  return current;
}

/** The view showing `path` after opening it in a tab. */
async function display(path: string): Promise<EditorView | null> {
  if (!(await useEditor.getState().open(path))) return null;
  const el = document.querySelector<HTMLElement>(".cm-editor");
  return el ? EditorView.findFromDOM(el) : null;
}

/** Connects the Workspace's buffers to TexLab (no-op if already connected to this Project). */
export async function connectLsp(projectId: string, force = false): Promise<void> {
  if (current?.projectId === projectId && !force) return;
  disconnectLsp();
  const mine = ++epoch;
  const handlers = new Set<(m: string) => void>();
  // Requests whose responses are checked before the client sees them (completion).
  const guarded = new Map<number | string, string>();
  const { rootUri } = await ipc.lspConnect(projectId, (raw) => {
    let m = raw;
    if (guarded.size > 0) {
      try {
        const msg = JSON.parse(raw) as { id?: number | string; method?: string };
        const method = msg.id !== undefined && !msg.method ? guarded.get(msg.id) : undefined;
        if (method && msg.id !== undefined) {
          guarded.delete(msg.id);
          m = guardResponse(raw, method);
        }
      } catch {
        // Not JSON: the client reports it.
      }
    }
    for (const h of handlers) h(m);
  });
  if (mine !== epoch) return;
  const transport: Transport = {
    send: (m) => {
      const req = JSON.parse(m) as { id?: number | string; method?: string };
      if (req.id !== undefined && req.method && GUARDED.has(req.method)) guarded.set(req.id, req.method);
      void ipc.lspSend(projectId, m).catch(() => {});
    },
    subscribe: (h) => handlers.add(h),
    unsubscribe: (h) => handlers.delete(h),
  };
  let workspace: EditorWorkspace | null = null;
  const client = new LSPClient({
    rootUri,
    timeout: 10_000,
    sanitizeHTML: sanitize,
    extensions: [completion, codeNavigation(), lspDiagnostics(rootUri)],
    workspace: (c) => {
      workspace = new EditorWorkspace(c, {
        rootUri,
        paths: bufferPaths,
        current: (p) => getBuffer(p)?.state.doc ?? null,
        read: async (p) => {
          try {
            return (await ipc.fsReadText(projectId, p)).text;
          } catch {
            return null;
          }
        },
        display,
      });
      return workspace;
    },
  });
  const ws = workspace as EditorWorkspace | null;
  if (!ws) return;
  client.connect(transport);
  let timer: ReturnType<typeof setTimeout> | undefined;
  const off = onBufferEvent((path, e) => {
    if (e === "open") ws.track(path);
    else if (e === "close") ws.untrack(path);
    else if (e === "edit") {
      clearTimeout(timer);
      timer = setTimeout(() => client.sync(), SYNC_DELAY);
    }
  });
  setLspExtension((path) => {
    const lang = languageOf(path);
    return lang ? client.plugin(ws.uriOf(path), lang) : [];
  });
  current = {
    projectId,
    client,
    workspace: ws,
    stop() {
      clearTimeout(timer);
      off();
      setLspExtension(null);
      client.disconnect();
    },
  };
}

export function disconnectLsp() {
  epoch += 1;
  current?.stop();
  current = null;
}

// Connect once TexLab is ready. A server that came back from `degraded` replayed
// the buffers itself; any other way to `ready` (first start, manual restart, a
// new server after a failure) gets a fresh client that opens every buffer.
useLsp.subscribe((s, prev) => {
  const projectId = useWorkspace.getState().current?.project.id;
  if (!projectId || s.status?.state !== "ready" || prev.status?.state === "ready") return;
  const fresh = prev.status?.state === "starting" || prev.status?.state === "failed";
  void connectLsp(projectId, fresh && current?.projectId === projectId).catch(() => {});
});
