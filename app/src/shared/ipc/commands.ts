// Typed command map: one entry per backend command (crates/contract COMMANDS).
import type { ChannelRef } from "./bridge";
import type { AppInfo } from "./generated/AppInfo";
import type { Artifact } from "./generated/Artifact";
import type { ArtifactAck } from "./generated/ArtifactAck";
import type { ArtifactGetInput } from "./generated/ArtifactGetInput";
import type { ArtifactReadInput } from "./generated/ArtifactReadInput";
import type { ArtifactStatus } from "./generated/ArtifactStatus";
import type { ArtifactStatusInput } from "./generated/ArtifactStatusInput";
import type { BuildCancelInput } from "./generated/BuildCancelInput";
import type { BuildLogsInput } from "./generated/BuildLogsInput";
import type { BuildRequest } from "./generated/BuildRequest";
import type { BuildRequestOutcome } from "./generated/BuildRequestOutcome";
import type { BuildStatus } from "./generated/BuildStatus";
import type { Capabilities } from "./generated/Capabilities";
import type { ConvertUtf8Input } from "./generated/ConvertUtf8Input";
import type { CreateProjectInput } from "./generated/CreateProjectInput";
import type { CspViolation } from "./generated/CspViolation";
import type { DeletePreview } from "./generated/DeletePreview";
import type { DocumentSnapshot } from "./generated/DocumentSnapshot";
import type { DraftAck } from "./generated/DraftAck";
import type { DraftDiscard } from "./generated/DraftDiscard";
import type { DraftPut } from "./generated/DraftPut";
import type { ExportResult } from "./generated/ExportResult";
import type { FileEntry } from "./generated/FileEntry";
import type { FsCreateInput } from "./generated/FsCreateInput";
import type { FsDeleteInput } from "./generated/FsDeleteInput";
import type { FsPathInput } from "./generated/FsPathInput";
import type { FsRenameInput } from "./generated/FsRenameInput";
import type { LspConnection } from "./generated/LspConnection";
import type { LspStatus } from "./generated/LspStatus";
import type { OpenUrlInput } from "./generated/OpenUrlInput";
import type { PageBoxes } from "./generated/PageBoxes";
import type { ProjectSetTrust } from "./generated/ProjectSetTrust";
import type { ProjectSettings } from "./generated/ProjectSettings";
import type { ProjectSummary } from "./generated/ProjectSummary";
import type { ProjectUpdateSettings } from "./generated/ProjectUpdateSettings";
import type { RecoveryDraft } from "./generated/RecoveryDraft";
import type { SaveInput } from "./generated/SaveInput";
import type { SaveOutcome } from "./generated/SaveOutcome";
import type { SaveResult } from "./generated/SaveResult";
import type { SessionState } from "./generated/SessionState";
import type { SetMainDocumentInput } from "./generated/SetMainDocumentInput";
import type { Settings } from "./generated/Settings";
import type { SettingsPatch } from "./generated/SettingsPatch";
import type { SyncBox } from "./generated/SyncBox";
import type { SyncForwardInput } from "./generated/SyncForwardInput";
import type { SyncInverseInput } from "./generated/SyncInverseInput";
import type { SyncLocation } from "./generated/SyncLocation";
import type { ToolchainReport } from "./generated/ToolchainReport";
import type { ToolchainSetPath } from "./generated/ToolchainSetPath";
import type { ViewerState } from "./generated/ViewerState";
import type { ViewerStatePut } from "./generated/ViewerStatePut";
import type { WorkspaceState } from "./generated/WorkspaceState";

type NoArgs = Record<string, never>;

export interface CommandMap {
  app_info: { args: NoArgs; result: AppInfo };
  settings_get: { args: NoArgs; result: Settings };
  settings_update: { args: { patch: SettingsPatch }; result: Settings };
  log_csp_violation: { args: { violation: CspViolation }; result: null };
  toolchain_detect: { args: NoArgs; result: ToolchainReport };
  toolchain_set_path: { args: { input: ToolchainSetPath }; result: ToolchainReport };
  project_capabilities: { args: { projectId: string }; result: Capabilities };
  project_set_trust: { args: { input: ProjectSetTrust }; result: Capabilities };
  project_list: { args: NoArgs; result: ProjectSummary[] };
  project_open_dialog: { args: { title: string }; result: WorkspaceState | null };
  project_open_recent: { args: { projectId: string }; result: WorkspaceState };
  project_create_dialog: { args: { input: CreateProjectInput; title: string }; result: WorkspaceState | null };
  project_locate_dialog: { args: { projectId: string; title: string }; result: WorkspaceState | null };
  project_set_main_document: { args: { input: SetMainDocumentInput }; result: WorkspaceState };
  project_close: { args: { projectId: string }; result: null };
  fs_list: { args: { input: FsPathInput }; result: FileEntry[] };
  fs_create: { args: { input: FsCreateInput }; result: FileEntry };
  fs_rename: { args: { input: FsRenameInput }; result: null };
  fs_delete_preview: { args: { input: FsPathInput }; result: DeletePreview };
  fs_delete: { args: { input: FsDeleteInput }; result: number };
  fs_reveal: { args: { input: FsPathInput }; result: null };
  fs_read_text: { args: { input: FsPathInput }; result: DocumentSnapshot };
  fs_convert_utf8: { args: { input: ConvertUtf8Input }; result: DocumentSnapshot };
  fs_save: { args: { input: SaveInput }; result: SaveResult };
  fs_save_all: { args: { inputs: SaveInput[] }; result: SaveOutcome[] };
  session_get: { args: { projectId: string }; result: SessionState | null };
  session_put: { args: { input: SessionState }; result: null };
  draft_put: { args: { input: DraftPut }; result: DraftAck };
  draft_list: { args: { projectId: string }; result: RecoveryDraft[] };
  draft_discard: { args: { input: DraftDiscard }; result: boolean };
  app_close_resolve: { args: { proceed: boolean }; result: null };
  lsp_start: { args: { projectId: string }; result: LspStatus };
  lsp_stop: { args: { projectId: string }; result: LspStatus };
  lsp_restart: { args: { projectId: string }; result: LspStatus };
  lsp_connect: { args: { projectId: string; onMessage: ChannelRef }; result: LspConnection };
  lsp_send: { args: { projectId: string; message: string }; result: null };
  project_update_settings: { args: { input: ProjectUpdateSettings }; result: ProjectSettings };
  build_request: { args: { input: BuildRequest }; result: BuildRequestOutcome };
  build_cancel: { args: { input: BuildCancelInput }; result: BuildStatus };
  build_status: { args: { projectId: string }; result: BuildStatus };
  artifact_status: { args: { input: ArtifactStatusInput }; result: ArtifactStatus };
  artifact_get: { args: { input: ArtifactGetInput }; result: Artifact };
  /** Raw bytes (TRD §6 `pdf_range`): an ArrayBuffer, never JSON or base64. */
  artifact_read_pdf: { args: { input: ArtifactReadInput }; result: ArrayBuffer };
  artifact_ack: { args: { input: ArtifactAck }; result: ArtifactStatus };
  build_logs: { args: { input: BuildLogsInput; onChunk: ChannelRef }; result: null };
  /** M5-03: line boxes in SyncTeX space (points from the MediaBox's top-left, y down), best first. */
  sync_forward: { args: { input: SyncForwardInput }; result: SyncBox[] };
  /** M5-03: Project lines at a point of a page (SyncTeX space), best first. */
  sync_inverse: { args: { input: SyncInverseInput }; result: SyncLocation[] };
  /** M5-03: MediaBox, CropBox and /Rotate per page (PDF.js does not expose the MediaBox). */
  artifact_page_boxes: { args: { input: ArtifactGetInput }; result: PageBoxes[] };
  /** M5-02: a copy of the Last Good Artifact's PDF where the native save dialog says; null when canceled. */
  artifact_export: { args: { input: ArtifactGetInput }; result: ExportResult | null };
  /** M5-02: the PDF viewer's page, offset and zoom per Main Document (`session.viewer_json`). */
  viewer_state_get: { args: { projectId: string }; result: ViewerState };
  viewer_state_put: { args: { input: ViewerStatePut }; result: null };
  /** M5-02: opens a confirmed http(s)/mailto link of the PDF in the system's handler. */
  system_open_url: { args: { input: OpenUrlInput }; result: null };
}

export type Command = keyof CommandMap;
export type Args<C extends Command> = CommandMap[C]["args"];
export type Result<C extends Command> = CommandMap[C]["result"];

/** Runtime list of the commands above; a test checks it against the Rust contract. */
export const COMMANDS = {
  app_info: true,
  settings_get: true,
  settings_update: true,
  log_csp_violation: true,
  toolchain_detect: true,
  toolchain_set_path: true,
  project_capabilities: true,
  project_set_trust: true,
  project_list: true,
  project_open_dialog: true,
  project_open_recent: true,
  project_create_dialog: true,
  project_locate_dialog: true,
  project_set_main_document: true,
  project_close: true,
  fs_list: true,
  fs_create: true,
  fs_rename: true,
  fs_delete_preview: true,
  fs_delete: true,
  fs_reveal: true,
  fs_read_text: true,
  fs_convert_utf8: true,
  fs_save: true,
  fs_save_all: true,
  session_get: true,
  session_put: true,
  draft_put: true,
  draft_list: true,
  draft_discard: true,
  app_close_resolve: true,
  lsp_start: true,
  lsp_stop: true,
  lsp_restart: true,
  lsp_connect: true,
  lsp_send: true,
  project_update_settings: true,
  build_request: true,
  build_cancel: true,
  build_status: true,
  artifact_status: true,
  artifact_get: true,
  artifact_read_pdf: true,
  artifact_ack: true,
  build_logs: true,
  sync_forward: true,
  sync_inverse: true,
  artifact_page_boxes: true,
  artifact_export: true,
  viewer_state_get: true,
  viewer_state_put: true,
  system_open_url: true,
} satisfies Record<Command, true>;
