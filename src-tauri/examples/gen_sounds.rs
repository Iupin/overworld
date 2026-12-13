//! Writes the app's save sounds (synthesised in `src/chime.rs`) to `src-tauri/sounds/`:
//!
//!   cargo run --example gen_sounds
//!
//! The app embeds the committed files; `chime::tests` checks that they match.

use std::path::Path;

use overworld_lib::chime;

fn main() -> std::io::Result<()> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("sounds");
    std::fs::create_dir_all(&dir)?;
    for (name, samples) in [("saved.wav", chime::saved_samples()), ("failed.wav", chime::failed_samples())] {
        let path = dir.join(name);
        std::fs::write(&path, chime::wav_bytes(&samples, chime::SAMPLE_RATE))?;
        println!("wrote {} ({} samples)", path.display(), samples.len());
    }
    Ok(())
}
