// Re-export the shared go_log module from wiregate-common so existing
// `use crate::go_log::*` imports keep working without duplication.
pub use wiregate_common::go_log::*;
