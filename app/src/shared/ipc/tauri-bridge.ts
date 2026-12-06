// The only module that touches @tauri-apps/api (Biome noRestrictedImports allows shared/ipc only).
import { Channel, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { IpcBridge } from "./bridge";
import type { EventEnvelope } from "./generated/EventEnvelope";

export const tauriBridge: IpcBridge = {
  invoke: (command, args) => invoke(command, args),
  listen: <T>(event: string, handler: (env: EventEnvelope<T>) => void) =>
    listen<EventEnvelope<T>>(event, (e) => handler(e.payload)),
  channel: <T>(onMessage: (message: T) => void) => {
    const ch = new Channel<T>();
    ch.onmessage = onMessage;
    return ch;
  },
};
