//! The clip library: database, naming and rescans.

pub mod backfill;
pub mod db;
pub mod imports;
pub mod names;
pub mod rescan;

pub use db::{normalize_tag, Library, NewClip, ReplacedFile};
pub use imports::ImportSource;
pub use rescan::FileProbe;
