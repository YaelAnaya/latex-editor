// What the PDF pane says about the PDF it shows (M5-02, APP_FLOW §4, UX brief
// §6): one banner at a time under the toolbar, toolbar badges, and the empty
// state. Pure, so the whole truth table is tested.
//
// The Build outcome comes from `workspace://build-state` and is tracked here
// per Main Document, for this session only: `BuildStatus.last` also reports
// canceled Builds, and a canceled Build neither raises nor clears the failed
// banner, so only finished, non-canceled Builds count.

import type { Artifact, BuildStatus } from "@/shared/ipc";
import type { ArtifactNotice } from "./artifactStore";
import type { ViewerError } from "./documents";

type BuildResult = NonNullable<BuildStatus["last"]>;

/** The most recent finished, non-canceled Build of a Main Document. */
export interface BuildOutcome {
  buildId: string;
  failed: boolean;
}

export type Outcomes = Readonly<Record<string, BuildOutcome>>;

/**
 * The outcomes after a `build-state` whose last Build is `last`. A canceled
 * Build changes nothing; a Build whose candidate the viewer rejected reads
 * as failed (same Build id, new status).
 */
export function nextOutcomes(prev: Outcomes, last: BuildResult | null | undefined): Outcomes {
  if (!last || last.status === "canceled") return prev;
  const failed = last.status === "failed";
  const cur = prev[last.mainDocument];
  if (cur && cur.buildId === last.buildId && cur.failed === failed) return prev;
  return { ...prev, [last.mainDocument]: { buildId: last.buildId, failed } };
}

export type Banner =
  /** The displayed document couldn't be opened or read (M5-01). */
  | { kind: "error"; error: ViewerError }
  /** The newest candidate was left un-acked (M5-01): too large or unreadable. */
  | { kind: "notice"; notice: ArtifactNotice }
  /** "Result of the last successful build" with its time; the action opens Problems or the Build log. */
  | { kind: "failed"; builtAt: string; buildId: string }
  /** "This PDF doesn't include your recent changes." with a Build action. */
  | { kind: "stale" };

export interface PaneMessages {
  banner: Banner | null;
  /** The last Build of this Main Document failed (badge next to the toolbar). */
  failedBadge: boolean;
  /** GLOSSARY "Out of date": the Project Folder differs from what the shown PDF was built from. */
  outOfDate: boolean;
  /**
   * Nothing to show: "noPdf" before any Build ("Build the Main Document to
   * see the PDF."), "noPdfYet" when its Build failed ("No PDF yet", with
   * "Go to Problems").
   */
  empty: "noPdf" | "noPdfYet" | null;
}

export interface PaneInput {
  /** The active Main Document's Last Good Artifact (`artifact_status`), shown by the viewer. */
  lastGood: Artifact | null;
  /** This Main Document's outcome. */
  outcome: BuildOutcome | undefined;
  notice: ArtifactNotice | null;
  error: ViewerError | null;
}

/**
 * Banner precedence: an error about the displayed document, then a notice
 * about the newest candidate, then a failed Build, then Stale (failed beats
 * stale; the "Out of date" badge stays).
 */
export function paneMessages({ lastGood, outcome, notice, error }: PaneInput): PaneMessages {
  const failed = outcome?.failed === true;
  const outOfDate = lastGood?.stale === true;
  let banner: Banner | null = null;
  if (error && lastGood) banner = { kind: "error", error };
  else if (notice) banner = { kind: "notice", notice };
  else if (failed && lastGood && outcome)
    banner = { kind: "failed", builtAt: lastGood.builtAt, buildId: outcome.buildId };
  else if (outOfDate) banner = { kind: "stale" };
  return {
    banner,
    failedBadge: failed && !!lastGood,
    outOfDate,
    empty: lastGood ? null : failed ? "noPdfYet" : "noPdf",
  };
}
