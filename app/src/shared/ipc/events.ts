import type { EventEnvelope } from "./generated/EventEnvelope";

export type Delivery = "ok" | "gap" | "stale";

/**
 * Reconciles one event stream by sequence (BACKEND_SCHEMA §5): a jump means events
 * were missed and the caller must refresh its snapshot; events from an older
 * workspace generation or already seen are dropped.
 */
export function createSequenceTracker() {
  let generation = -1;
  let last = -1;
  return {
    accept<T>(env: EventEnvelope<T>): Delivery {
      if (env.workspaceGeneration < generation) return "stale";
      if (env.workspaceGeneration > generation) {
        generation = env.workspaceGeneration;
        const first = last === -1 && env.sequence === 0;
        last = env.sequence;
        return first || env.sequence === 0 ? "ok" : "gap";
      }
      if (env.sequence <= last) return "stale";
      const delivery = env.sequence === last + 1 ? "ok" : "gap";
      last = env.sequence;
      return delivery;
    },
  };
}
