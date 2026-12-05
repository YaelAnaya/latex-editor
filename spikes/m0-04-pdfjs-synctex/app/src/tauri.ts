import { invoke } from "@tauri-apps/api/core";
import type { PageBoxes } from "./geometry";

export interface ArtifactInfo { id: string; main: string | null; size: number; boxes: PageBoxes[] }
export interface Marker { artifact: string; file: string; marker: string; line: number }
export interface Prepared { artifacts: ArtifactInfo[]; markers: Marker[]; sources: Record<string, string> }
export type Freshness = "fresh" | "diskChanged" | "bufferModified" | "notInBuild";
export interface ViewHit { page: number; x: number; y: number; h: number; v: number; w: number; height: number }
export interface ForwardResult { freshness: Freshness; hits: ViewHit[] }
export interface InverseResult { freshness: Freshness | null; file: string | null; line: number | null; column: number | null; rawInput: string | null }

export const prepare = () => invoke<Prepared>("prepare");
export const pdfBytes = (id: string) => invoke<ArrayBuffer>("pdf_bytes", { id });
export const pdfRange = (id: string, begin: number, end: number) => invoke<ArrayBuffer>("pdf_range", { id, begin, end });
export const transportCounters = (reset: boolean) => invoke<[number, number]>("transport_counters", { reset });
export const forward = (id: string, file: string, line: number, column: number, buffer: string | null) =>
  invoke<ForwardResult>("synctex_forward", { id, file, line, column, buffer });
export const inverse = (id: string, page: number, x: number, y: number, buffers: Record<string, string>) =>
  invoke<InverseResult>("synctex_inverse", { id, page, x, y, buffers });
export const writeProjectFile = (file: string, text: string) => invoke<void>("write_project_file", { file, text });
export const autorunRequested = () => invoke<boolean>("autorun_requested");
export const log = (line: string) => void invoke("spike_log", { line }).catch(() => {});
export const reportSelftest = (report: string) => invoke<void>("report_selftest", { report });
