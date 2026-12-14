// FFmpeg's link to Rust (see src-tauri/src/ffmpeg): types, commands and the `ffmpeg-state`
// event. Kept beside api.ts so that frozen contract stays as it is. Plus the pure text the
// FFmpeg panel shows for each state.

import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export type FfmpegKind = "managed" | "custom";

export interface FfmpegInfo {
  path: string;
  /** `ffmpeg -version`, e.g. "n9.1-7-gb19b76de55-20261130". */
  version: string;
  kind: FfmpegKind;
  /** Where it was downloaded from (standard download only). */
  sourceUrl: string | null;
  sha256: string | null;
  /** When it was downloaded, RFC 3339. */
  date: string | null;
  /** The pinned build Overworld was tested with. */
  tested: boolean;
}

export type FfmpegBusy = "recording" | "saving" | "exporting" | "moving" | "inUse";

export type FfmpegJob =
  | { state: "checking" }
  | { state: "idle" }
  | {
      state: "downloading";
      downloaded: number;
      total: number | null;
      bytesPerSec: number | null;
      etaSecs: number | null;
      /** The untested newest build of the series (the tested one is gone). */
      fallback: boolean;
    }
  | { state: "verifying"; step: "hash" | "extract" | "check" }
  | { state: "waiting"; reason: FfmpegBusy; message: string }
  | { state: "failed"; message: string; missing: string[] };

export interface FfmpegFacts {
  downloadUrl: string;
  downloadBytes: number;
  publisherUrl: string;
  siteUrl: string;
}

export interface FfmpegStatus {
  /** The FFmpeg in use; null while missing (recording and editing are off). */
  current: FfmpegInfo | null;
  job: FfmpegJob;
  /** A lasting note: why the user's own file is not used, or that an untested build was used. */
  notice: string | null;
  facts: FfmpegFacts;
}

export const FFMPEG_STATE_EVENT = "ffmpeg-state";

export const getFfmpegState = () => invoke<FfmpegStatus>("ffmpeg_state");
/** Downloads the standard build (also Retry); progress arrives as events. */
export const downloadFfmpeg = () => invoke<FfmpegStatus>("ffmpeg_download");
export const cancelFfmpeg = () => invoke<void>("ffmpeg_cancel");
/** True once, when FFmpeg is missing after setup (an existing install): the download has started. */
export const takeFfmpegOffer = () => invoke<boolean>("ffmpeg_offer");
/** "Use my own ffmpeg.exe": a file dialog and the check; null if the dialog was closed. */
export const pickCustomFfmpeg = () => invoke<FfmpegStatus | null>("ffmpeg_pick_custom");
/** "Download the standard build": back to the downloaded one, downloading it if needed. */
export const useManagedFfmpeg = () => invoke<FfmpegStatus>("ffmpeg_use_managed");

export const onFfmpegState = (handler: (s: FfmpegStatus) => void): Promise<UnlistenFn> =>
  listen<FfmpegStatus>(FFMPEG_STATE_EVENT, (e) => handler(e.payload));

/** The error kind of a command refused because FFmpeg is missing. */
export const isFfmpegMissing = (e: unknown) =>
  typeof e === "object" && e !== null && (e as { kind?: unknown }).kind === "ffmpegMissing";

export const isRunning = (job: FfmpegJob) =>
  job.state === "downloading" || job.state === "verifying" || job.state === "waiting";

/** "178 MB" (decimal megabytes, as download sizes are usually given). */
export function megabytes(bytes: number): string {
  const mb = bytes / 1_000_000;
  return `${mb >= 10 ? Math.round(mb) : mb.toFixed(1)} MB`;
}

function duration(secs: number): string {
  if (secs < 60) return `${Math.max(1, Math.round(secs))} s`;
  const m = Math.floor(secs / 60);
  const s = Math.round(secs % 60);
  return s === 0 ? `${m} min` : `${m} min ${s} s`;
}

/** Download progress 0..1, or null when unknown. */
export function progressOf(job: FfmpegJob): number | null {
  if (job.state !== "downloading" || !job.total) return null;
  return Math.min(1, job.downloaded / job.total);
}

/** "42 MB of 178 MB · 24% · 8.3 MB/s · about 16 s left" (the parts known so far). */
export function progressText(job: FfmpegJob): string | null {
  if (job.state !== "downloading") return null;
  const parts = [job.total ? `${megabytes(job.downloaded)} of ${megabytes(job.total)}` : megabytes(job.downloaded)];
  const p = progressOf(job);
  if (p !== null) parts.push(`${Math.floor(p * 100)}%`);
  if (job.bytesPerSec) parts.push(`${(job.bytesPerSec / 1_000_000).toFixed(1)} MB/s`);
  if (job.etaSecs !== null && job.etaSecs > 0) parts.push(`about ${duration(job.etaSecs)} left`);
  return parts.join(" · ");
}

/** One line for the state: what is happening or why it stopped. */
export function stateLine(s: FfmpegStatus): string {
  const { job, current } = s;
  switch (job.state) {
    case "checking":
      return "Looking for FFmpeg…";
    case "downloading":
      return job.fallback
        ? "Downloading the newest FFmpeg build of the same series (the tested one is no longer published)…"
        : "Downloading FFmpeg…";
    case "verifying":
      return job.step === "hash"
        ? "Checking the download against its published checksum…"
        : job.step === "extract"
          ? "Unpacking ffmpeg.exe…"
          : "Checking that FFmpeg has everything Overworld needs…";
    case "waiting":
      return job.message;
    case "failed":
      return job.message;
    case "idle":
      return current
        ? `FFmpeg ${current.version} is ready${current.kind === "custom" ? " (your own file)" : ""}.`
        : "FFmpeg is not installed. Recording and editing are off until it is.";
  }
}

/** "Standard download" / "Your own file". */
export const kindLabel = (kind: FfmpegKind) => (kind === "custom" ? "Your own file" : "Standard download");
