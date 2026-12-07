// Public IPC API for features. Backend access goes through these typed functions only.
import { type IpcBridge, inTauri } from "./bridge";
import type { Args, Command, Result } from "./commands";
import { IpcError, toAppError } from "./errors";
import type { Artifact } from "./generated/Artifact";
import type { ArtifactVerdict } from "./generated/ArtifactVerdict";
import type { BuildDiagnostics } from "./generated/BuildDiagnostics";
import type { BuildLogsInput } from "./generated/BuildLogsInput";
import type { BuildRequest } from "./generated/BuildRequest";
import type { BuildStatus } from "./generated/BuildStatus";
import type { CreateProjectInput } from "./generated/CreateProjectInput";
import type { CspViolation } from "./generated/CspViolation";
import type { DraftDiscard } from "./generated/DraftDiscard";
import type { DraftPut } from "./generated/DraftPut";
import type { EventEnvelope } from "./generated/EventEnvelope";
import type { FsChanged } from "./generated/FsChanged";
import type { LogChunk } from "./generated/LogChunk";
import type { LspStatus } from "./generated/LspStatus";
import type { NewEntryKind } from "./generated/NewEntryKind";
import type { ProjectSetTrust } from "./generated/ProjectSetTrust";
import type { ProjectSettingsPatch } from "./generated/ProjectSettingsPatch";
import type { SaveInput } from "./generated/SaveInput";
import type { SessionState } from "./generated/SessionState";
import type { SettingsPatch } from "./generated/SettingsPatch";
import type { ViewerStatePut } from "./generated/ViewerStatePut";
import { createMockBridge } from "./mock-bridge";
import { tauriBridge } from "./tauri-bridge";

let bridge: IpcBridge = inTauri() ? tauriBridge : createMockBridge();

/** Tests and the dev browser can swap the transport. */
export function setBridge(next: IpcBridge): void {
  bridge = next;
}

async function call<C extends Command>(command: C, args: Args<C>): Promise<Result<C>> {
  try {
    return await bridge.invoke(command, args);
  } catch (e) {
    throw new IpcError(toAppError(e));
  }
}

const none = {} as Record<string, never>;

export const ipc = {
  appInfo: () => call("app_info", none),
  settingsGet: () => call("settings_get", none),
  settingsUpdate: (patch: SettingsPatch) => call("settings_update", { patch }),
  logCspViolation: (violation: CspViolation) => call("log_csp_violation", { violation }),
  toolchainDetect: () => call("toolchain_detect", none),
  toolchainSetPath: (path: string | null) => call("toolchain_set_path", { input: { path } }),
  projectCapabilities: (projectId: string) => call("project_capabilities", { projectId }),
  projectSetTrust: (input: ProjectSetTrust) => call("project_set_trust", { input }),
  projectList: () => call("project_list", none),
  projectOpenDialog: (title: string) => call("project_open_dialog", { title }),
  projectOpenRecent: (projectId: string) => call("project_open_recent", { projectId }),
  projectCreateDialog: (input: CreateProjectInput, title: string) => call("project_create_dialog", { input, title }),
  projectLocateDialog: (projectId: string, title: string) => call("project_locate_dialog", { projectId, title }),
  projectSetMainDocument: (projectId: string, path: string) =>
    call("project_set_main_document", { input: { projectId, path } }),
  projectClose: (projectId: string) => call("project_close", { projectId }),
  fsList: (projectId: string, path: string) => call("fs_list", { input: { projectId, path } }),
  fsCreate: (projectId: string, path: string, kind: NewEntryKind) =>
    call("fs_create", { input: { projectId, path, kind } }),
  fsRename: (projectId: string, from: string, to: string) => call("fs_rename", { input: { projectId, from, to } }),
  fsDeletePreview: (projectId: string, path: string) => call("fs_delete_preview", { input: { projectId, path } }),
  fsDelete: (projectId: string, path: string, expectedEntries: number) =>
    call("fs_delete", { input: { projectId, path, expectedEntries } }),
  fsReveal: (projectId: string, path: string) => call("fs_reveal", { input: { projectId, path } }),
  fsReadText: (projectId: string, path: string) => call("fs_read_text", { input: { projectId, path } }),
  fsConvertUtf8: (projectId: string, path: string, expectedDiskHash: string) =>
    call("fs_convert_utf8", { input: { projectId, path, expectedDiskHash } }),
  fsSave: (input: SaveInput) => call("fs_save", { input }),
  fsSaveAll: (inputs: SaveInput[]) => call("fs_save_all", { inputs }),
  sessionGet: (projectId: string) => call("session_get", { projectId }),
  sessionPut: (input: SessionState) => call("session_put", { input }),
  draftPut: (input: DraftPut) => call("draft_put", { input }),
  draftList: (projectId: string) => call("draft_list", { projectId }),
  draftDiscard: (input: DraftDiscard) => call("draft_discard", { input }),
  appCloseResolve: (proceed: boolean) => call("app_close_resolve", { proceed }),
  lspStart: (projectId: string) => call("lsp_start", { projectId }),
  lspStop: (projectId: string) => call("lsp_stop", { projectId }),
  lspRestart: (projectId: string) => call("lsp_restart", { projectId }),
  /** Messages from the language server bridge arrive on `onMessage` (JSON-RPC text). */
  lspConnect: (projectId: string, onMessage: (message: string) => void) =>
    call("lsp_connect", { projectId, onMessage: bridge.channel<string>(onMessage) }),
  lspSend: (projectId: string, message: string) => call("lsp_send", { projectId, message }),
  projectUpdateSettings: (projectId: string, patch: ProjectSettingsPatch) =>
    call("project_update_settings", { input: { projectId, patch } }),
  buildRequest: (input: BuildRequest) => call("build_request", { input }),
  /** Cancels the active Build (only `buildId` when given) and clears the queue. */
  buildCancel: (projectId: string, buildId?: string) =>
    call("build_cancel", { input: buildId ? { projectId, buildId } : { projectId } }),
  buildStatus: (projectId: string) => call("build_status", { projectId }),
  /** The Last Good Artifact and pending candidate of a Main Document (the active one by default). */
  artifactStatus: (projectId: string, mainDocument?: string) =>
    call("artifact_status", { input: mainDocument ? { projectId, mainDocument } : { projectId } }),
  artifactGet: (projectId: string, artifactId: string) => call("artifact_get", { input: { projectId, artifactId } }),
  /** Bytes `begin..end` of an Artifact's PDF (end exclusive), for PDF.js `PDFDataRangeTransport`. */
  artifactReadPdf: (projectId: string, artifactId: string, begin: number, end: number) =>
    call("artifact_read_pdf", { input: { projectId, artifactId, begin, end } }),
  /** The viewer's answer about a candidate: `valid` promotes it, `invalid` fails its Build. */
  artifactAck: (projectId: string, artifactId: string, verdict: ArtifactVerdict) =>
    call("artifact_ack", { input: { projectId, artifactId, verdict } }),
  /**
   * Streams a Build's log from `cursor` (the start when absent) into `onChunk`
   * and follows it while the Build runs (M4-04). Calling it again resumes from
   * the cursor given and supersedes the previous stream.
   */
  buildLogs: (input: BuildLogsInput, onChunk: (chunk: LogChunk) => void) =>
    call("build_logs", { input, onChunk: bridge.channel<LogChunk>(onChunk) }),
  /**
   * SyncTeX forward search (M5-03): the boxes of one-based `line` of `path` in
   * an Artifact's PDF, best first, in SyncTeX space (points from the MediaBox's
   * top-left, y down). Empty when there is nothing there. Refuse a dirty buffer
   * (or one whose `diskHash` differs from the compiled hash) before calling:
   * the backend checks the disk only (`STALE_VERSION`). `column` is ignored.
   */
  syncForward: (projectId: string, artifactId: string, path: string, line: number, column?: number) =>
    call("sync_forward", {
      input:
        column === undefined ? { projectId, artifactId, path, line } : { projectId, artifactId, path, line, column },
    }),
  /** SyncTeX inverse search (M5-03): Project lines at a point (one-based page, SyncTeX space), best first. */
  syncInverse: (projectId: string, artifactId: string, page: number, x: number, y: number) =>
    call("sync_inverse", { input: { projectId, artifactId, page, x, y } }),
  /** `{ media, crop, rotate }` per page of an Artifact's PDF (M5-03), for the SyncTeX ↔ PDF.js transform. */
  artifactPageBoxes: (projectId: string, artifactId: string) =>
    call("artifact_page_boxes", { input: { projectId, artifactId } }),
  /**
   * M5-02: writes a copy of an Artifact's PDF (only the Last Good Artifact of
   * its Main Document, `CONFLICT` otherwise) where the native save dialog the
   * backend shows says. Null when the dialog was canceled. No path crosses IPC
   * from here.
   */
  artifactExport: (projectId: string, artifactId: string) =>
    call("artifact_export", { input: { projectId, artifactId } }),
  /** M5-02: the PDF viewer's position and zoom per Main Document of the open Project. */
  viewerStateGet: (projectId: string) => call("viewer_state_get", { projectId }),
  /** M5-02: replaces the open Project's viewer state map (validated again by the backend). */
  viewerStatePut: (input: ViewerStatePut) => call("viewer_state_put", { input }),
  /** M5-02: opens a link the user confirmed; the backend allows only http, https and mailto. */
  systemOpenUrl: (url: string) => call("system_open_url", { input: { url } }),
};

/** Build diagnostics stream (contract `DIAGNOSTICS_EVENT`, M4-04). */
export const DIAGNOSTICS_EVENT = "workspace://diagnostics";
/** Build diagnostics of each Build that ends (not canceled ones). */
export const onBuildDiagnostics = (handler: (env: EventEnvelope<BuildDiagnostics>) => void) =>
  bridge.listen<BuildDiagnostics>(DIAGNOSTICS_EVENT, handler);

/** Event name of the Project watcher stream (contract `FS_CHANGED_EVENT`). */
export const FS_CHANGED_EVENT = "workspace://fs-changed";
/** TexLab status stream (contract `LSP_STATE_EVENT`). */
export const LSP_STATE_EVENT = "workspace://lsp-state";
/** Build scheduler state stream (contract `BUILD_STATE_EVENT`). */
export const BUILD_STATE_EVENT = "workspace://build-state";
/** A Build published an Artifact candidate (contract `ARTIFACT_CANDIDATE_EVENT`). */
export const ARTIFACT_CANDIDATE_EVENT = "workspace://artifact-candidate";
/** A candidate became the Last Good Artifact of its Main Document (contract `ARTIFACT_READY_EVENT`). */
export const ARTIFACT_READY_EVENT = "workspace://artifact-ready";
/** The window asks to close or the app to quit (contract `CLOSE_REQUESTED_EVENT`); answer with `appCloseResolve`. */
export const CLOSE_REQUESTED_EVENT = "app://close-requested";

/** Backend event streams. Each resolves to an unsubscribe function. */
export const events = {
  onFsChanged: (handler: (env: EventEnvelope<FsChanged>) => void) =>
    bridge.listen<FsChanged>(FS_CHANGED_EVENT, handler),
  onLspState: (handler: (env: EventEnvelope<LspStatus>) => void) => bridge.listen<LspStatus>(LSP_STATE_EVENT, handler),
  onBuildState: (handler: (env: EventEnvelope<BuildStatus>) => void) =>
    bridge.listen<BuildStatus>(BUILD_STATE_EVENT, handler),
  onArtifactCandidate: (handler: (env: EventEnvelope<Artifact>) => void) =>
    bridge.listen<Artifact>(ARTIFACT_CANDIDATE_EVENT, handler),
  onArtifactReady: (handler: (env: EventEnvelope<Artifact>) => void) =>
    bridge.listen<Artifact>(ARTIFACT_READY_EVENT, handler),
  /** Not an envelope: the event carries no payload. */
  onCloseRequested: (handler: () => void) => bridge.listen<null>(CLOSE_REQUESTED_EVENT, () => handler()),
};

/** Forwards CSP violations to the backend log. */
export function reportCspViolations(): void {
  addEventListener("securitypolicyviolation", (e) => {
    ipc
      .logCspViolation({
        directive: e.violatedDirective,
        blocked: e.blockedURI,
        source: `${e.sourceFile}:${e.lineNumber}:${e.columnNumber}`,
      })
      .catch(() => {});
  });
}

export { IpcError, isAppError, toAppError } from "./errors";
export { createSequenceTracker } from "./events";
export type { AppError } from "./generated/AppError";
export type { Artifact } from "./generated/Artifact";
export type { ArtifactStatus } from "./generated/ArtifactStatus";
export type { ArtifactVerdict } from "./generated/ArtifactVerdict";
export type { BuildDiagnostics } from "./generated/BuildDiagnostics";
export type { BuildRequest } from "./generated/BuildRequest";
export type { BuildRequestOutcome } from "./generated/BuildRequestOutcome";
export type { BuildStateKind } from "./generated/BuildStateKind";
export type { BuildStatus } from "./generated/BuildStatus";
export type { BuildTrigger } from "./generated/BuildTrigger";
export type { Capabilities } from "./generated/Capabilities";
export type { CreateProjectInput } from "./generated/CreateProjectInput";
export type { DeletePreview } from "./generated/DeletePreview";
export type { Diagnostic as ContractDiagnostic } from "./generated/Diagnostic";
export type { DocumentSnapshot } from "./generated/DocumentSnapshot";
export type { Engine } from "./generated/Engine";
export type { ErrorCode } from "./generated/ErrorCode";
export type { EventEnvelope } from "./generated/EventEnvelope";
export type { ExportResult } from "./generated/ExportResult";
export type { FileEntry } from "./generated/FileEntry";
export type { FileKind } from "./generated/FileKind";
export type { FitMode } from "./generated/FitMode";
export type { FsChange } from "./generated/FsChange";
export type { FsChanged } from "./generated/FsChanged";
export type { LanguagePreference } from "./generated/LanguagePreference";
export type { LocationAccuracy } from "./generated/LocationAccuracy";
export type { LogChunk } from "./generated/LogChunk";
export type { LogCursor } from "./generated/LogCursor";
export type { LspConnection } from "./generated/LspConnection";
export type { LspStateKind } from "./generated/LspStateKind";
export type { LspStatus } from "./generated/LspStatus";
export type { PageBoxes } from "./generated/PageBoxes";
export type { ProjectSettings } from "./generated/ProjectSettings";
export type { ProjectSettingsPatch } from "./generated/ProjectSettingsPatch";
export type { ProjectSummary } from "./generated/ProjectSummary";
export type { RecoveryDraft } from "./generated/RecoveryDraft";
export type { SaveInput } from "./generated/SaveInput";
export type { SaveOutcome } from "./generated/SaveOutcome";
export type { SaveResult } from "./generated/SaveResult";
export type { SessionLayout } from "./generated/SessionLayout";
export type { SessionState } from "./generated/SessionState";
export type { SessionTab } from "./generated/SessionTab";
export type { Settings } from "./generated/Settings";
export type { SettingsPatch } from "./generated/SettingsPatch";
export type { SyncBox } from "./generated/SyncBox";
export type { SyncLocation } from "./generated/SyncLocation";
export type { ThemePreference } from "./generated/ThemePreference";
export type { ToolchainReport } from "./generated/ToolchainReport";
export type { ToolStatus } from "./generated/ToolStatus";
export type { ViewerPosition } from "./generated/ViewerPosition";
export type { ViewerState } from "./generated/ViewerState";
export type { ViewerStatePut } from "./generated/ViewerStatePut";
export type { ViewerZoom } from "./generated/ViewerZoom";
export type { WorkspaceState } from "./generated/WorkspaceState";
