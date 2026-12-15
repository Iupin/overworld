//! The clip library: database, naming and rescans.

pub mod backfill;
pub mod db;
pub mod delete_many;
pub mod imports;
pub mod names;
mod order;
pub mod rescan;
#[cfg(test)]
mod favourite_tests;
#[cfg(test)]
mod loudness_tests;

pub use db::{normalize_tag, Library, NewClip, ReplacedFile};
pub use imports::ImportSource;
pub use rescan::FileProbe;
