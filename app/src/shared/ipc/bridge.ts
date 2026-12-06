import type { Args, Command, Result } from "./commands";
import type { EventEnvelope } from "./generated/EventEnvelope";

/** Transport between the SPA and the backend: Tauri in the app, a mock in tests and the plain browser. */
export interface IpcBridge {
  invoke<C extends Command>(command: C, args: Args<C>): Promise<Result<C>>;
  listen<T>(event: string, handler: (env: EventEnvelope<T>) => void): Promise<() => void>;
  /** A channel the backend can stream messages into (a Tauri `Channel`; an id in the mock). Passed as a command argument. */
  channel<T>(onMessage: (message: T) => void): ChannelRef;
}

/** Opaque to callers: what `channel` returns, to be passed in command args. */
export type ChannelRef = unknown;

export const inTauri = (): boolean => "__TAURI_INTERNALS__" in globalThis;
