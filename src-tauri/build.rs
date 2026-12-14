// Overworld bundles no FFmpeg (the app downloads it on first start, see src/ffmpeg), so the
// build needs no fetched files. Tests and debug runs with OVERWORLD_FFMPEG_DEV=1 use the
// developer copy that scripts/fetch-ffmpeg.ps1 puts in binaries/ (git-ignored, never bundled).
fn main() {
    tauri_build::build()
}
