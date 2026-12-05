import { useEffect, useState } from "react";

/**
 * Below this width the side-by-side layout no longer fits (rail 44 + sidebar 248
 * + 2 × 320 px panes): collapse the sidebar and switch between editor and PDF (brief §2).
 */
export const COMPACT_BELOW = 1000;

export function useCompact(): boolean {
  const [compact, setCompact] = useState(() => (globalThis.innerWidth ?? 1280) < COMPACT_BELOW);
  useEffect(() => {
    const onResize = () => setCompact(globalThis.innerWidth < COMPACT_BELOW);
    addEventListener("resize", onResize);
    return () => removeEventListener("resize", onResize);
  }, []);
  return compact;
}
