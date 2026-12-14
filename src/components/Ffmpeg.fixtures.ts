// FFmpeg statuses for tests.

import type { FfmpegInfo, FfmpegJob, FfmpegStatus } from "../lib/ffmpeg";

export const FACTS = {
  downloadUrl: "https://github.com/FFmpeg-Builds/FFmpeg-Builds/releases/download/autobuild/ffmpeg-win64-lgpl.zip",
  downloadBytes: 178_485_182,
  publisherUrl: "https://github.com/FFmpeg-Builds/FFmpeg-Builds",
  siteUrl: "https://ffmpeg.org/",
};

export const MANAGED: FfmpegInfo = {
  path: "C:\\Data\\ffmpeg\\ffmpeg.exe",
  version: "n9.1-7-test",
  kind: "managed",
  sourceUrl: FACTS.downloadUrl,
  sha256: "ab".repeat(32),
  date: "2026-12-14T08:00:00Z",
  tested: true,
};

export const CUSTOM: FfmpegInfo = {
  path: "D:\\Tools\\ffmpeg.exe",
  version: "7.1-own",
  kind: "custom",
  sourceUrl: null,
  sha256: null,
  date: null,
  tested: false,
};

export function ffmpegStatus(current: FfmpegInfo | null, job: FfmpegJob = { state: "idle" }, notice: string | null = null): FfmpegStatus {
  return { current, job, notice, facts: FACTS };
}
