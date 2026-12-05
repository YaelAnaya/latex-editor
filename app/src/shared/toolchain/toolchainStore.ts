import { create } from "zustand";
import { type AppError, IpcError, ipc, type ToolchainReport, toAppError } from "@/shared/ipc";

interface ToolchainState {
  report: ToolchainReport | null;
  loading: boolean;
  error: AppError | null;
  detect(): Promise<void>;
  setPath(path: string | null): Promise<void>;
}

const asAppError = (e: unknown) => (e instanceof IpcError ? e.appError : toAppError(e));

/** Shared by Welcome (discreet status) and Settings › Tools. Detection runs in the background. */
export const useToolchain = create<ToolchainState>((set) => ({
  report: null,
  loading: false,
  error: null,
  async detect() {
    set({ loading: true });
    try {
      set({ report: await ipc.toolchainDetect(), error: null });
    } catch (e) {
      set({ error: asAppError(e) });
    } finally {
      set({ loading: false });
    }
  },
  async setPath(path) {
    set({ loading: true });
    try {
      set({ report: await ipc.toolchainSetPath(path), error: null });
    } catch (e) {
      set({ error: asAppError(e) });
    } finally {
      set({ loading: false });
    }
  },
}));

/** Can the app build? latexmk plus at least one engine must be ready. */
export function canBuild(report: ToolchainReport | null): boolean {
  if (!report) return false;
  const ready = (n: string) => report.tools.some((t) => t.name === n && t.state === "ready");
  return ready("latexmk") && ["pdflatex", "xelatex", "lualatex"].some(ready);
}
