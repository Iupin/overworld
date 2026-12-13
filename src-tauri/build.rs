use std::path::Path;

/// Files `tauri.conf.json` bundles that are not in git: fetched by scripts/fetch-ffmpeg.ps1.
fn check_fetched_files() {
    let target = std::env::var("TARGET").unwrap_or_else(|_| "x86_64-pc-windows-msvc".into());
    let sidecar = format!("binaries/ffmpeg-{target}.exe");
    let licence = "resources/FFMPEG-LICENSE.txt";
    println!("cargo:rerun-if-changed={sidecar}");
    println!("cargo:rerun-if-changed={licence}");
    let missing: Vec<&str> = [sidecar.as_str(), licence]
        .into_iter()
        .filter(|f| !Path::new(f).is_file())
        .collect();
    if !missing.is_empty() {
        eprintln!();
        eprintln!(
            "error: files fetched by scripts/fetch-ffmpeg.ps1 are missing: src-tauri/{}",
            missing.join(", src-tauri/")
        );
        eprintln!("       Run scripts/fetch-ffmpeg.ps1 from the repository root first:");
        eprintln!("         powershell -ExecutionPolicy Bypass -File scripts/fetch-ffmpeg.ps1");
        eprintln!("       It downloads the pinned ffmpeg build, checks its SHA-256 and puts");
        eprintln!("       ffmpeg.exe and its licence text where the build expects them.");
        std::process::exit(1);
    }
}

fn main() {
    check_fetched_files();
    tauri_build::build()
}
