//! Turn directions on the instrument cluster: BAP navigation (LSG 0x32) through a bridge in the radio's CAN chip.
//! Used by the card's directions test (live.rs) and `wcpd --nav-demo`. Never seen on a real cluster.
//!
//! guidance -> navsd (what the cluster is told) -> bap (frames) -> bridge (the chip's commands) -> link (wcp-vmf)

#[allow(dead_code)]
mod bap;
#[allow(dead_code)]
mod bridge;
pub mod demo;
mod link;
pub mod audio;
pub mod live;
#[allow(dead_code)]
mod navsd;
