import type { AppError } from "./generated/AppError";
import type { ErrorCode } from "./generated/ErrorCode";

const CODES: readonly ErrorCode[] = [
  "INVALID_ARGUMENT",
  "PATH_DENIED",
  "NOT_FOUND",
  "PROJECT_BUSY",
  "NOT_TRUSTED",
  "TOOL_MISSING",
  "TOOL_FAILED",
  "CONFLICT",
  "IO_ERROR",
  "ENCODING_UNSUPPORTED",
  "LIMIT_EXCEEDED",
  "TIMEOUT",
  "CANCELED",
  "LSP_UNAVAILABLE",
  "STALE_VERSION",
  "SYNC_UNAVAILABLE",
  "ARTIFACT_INVALID",
  "GIT_RESTRICTED",
  "INTERNAL",
];

export function isAppError(v: unknown): v is AppError {
  if (typeof v !== "object" || v === null) return false;
  const e = v as Record<string, unknown>;
  return (
    CODES.includes(e.code as ErrorCode) &&
    typeof e.messageKey === "string" &&
    typeof e.retryable === "boolean" &&
    (e.details === undefined || (typeof e.details === "object" && e.details !== null))
  );
}

/** Thrown by the IPC layer; always carries a well-formed AppError. */
export class IpcError extends Error {
  constructor(readonly appError: AppError) {
    super(`${appError.code}: ${appError.messageKey}`);
    this.name = "IpcError";
  }
}

/**
 * Every rejection becomes an AppError. Tauri's own failures (unknown command,
 * argument shape) arrive as strings; they map to INTERNAL with the text kept as a detail.
 */
export function toAppError(reason: unknown): AppError {
  if (isAppError(reason)) return reason;
  if (reason instanceof IpcError) return reason.appError;
  const message = reason instanceof Error ? reason.message : String(reason);
  return { code: "INTERNAL", messageKey: "error.ipc", retryable: false, details: { message: message.slice(0, 200) } };
}
