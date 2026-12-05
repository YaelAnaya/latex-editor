// Browser storage can be missing or throw (private mode, tests); never let it break the UI.
// UI conveniences only: durable settings move to SQLite through IPC in M1-03/M1-04.

export const localStore = {
  getItem(key: string): string | null {
    try {
      return globalThis.localStorage?.getItem(key) ?? null;
    } catch {
      return null;
    }
  },
  setItem(key: string, value: string): void {
    try {
      globalThis.localStorage?.setItem(key, value);
    } catch {
      // ignore
    }
  },
};
