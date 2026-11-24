//! Library target for the desktop shell's GPUI-free pieces, so they build and test on their own
//! (`cargo test -p relie-desktop --lib`). The `relie-desktop` binary (`main.rs`) declares its own modules.

pub mod console_bridge;
pub mod console_map;
pub mod island_audio;
pub mod omnibar_bridge;
pub mod ops_bridge;
