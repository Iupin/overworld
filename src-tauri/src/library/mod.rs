//! The clip library: database, naming and rescans.

pub mod db;
pub mod names;
pub mod rescan;

pub use db::{normalize_tag, Library, NewClip};
pub use rescan::FileProbe;
