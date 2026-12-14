//! The stand-in Skipper, driven as a process over loopback.
//!
//! What it must do is what the firmware does (crates/helmsman-node-p4 over
//! helmsman-nodecore), so every test says where in the firmware its claim
//! comes from. Some of it is unsafe to an operator; a stand-in that was
//! kinder than the node would let a wrong design through, which is why
//! this crate exists. Those tests say so ("UNSAFE, as the firmware").
//! When the firmware changes, the test changes with it and not before.
//!
//! `node.rs` is crates/helmsman-node-p4/src/bin/node.rs; `server.rs`,
//! `state.rs`, `bind.rs`, `flash.rs`, `io.rs` and `check.rs` are beside it
//! in src; `router.rs`, `http.rs`, `api.rs` and `nodecore check.rs` are
//! crates/helmsman-nodecore/src. Line numbers are as of 3dad3ebc, except
//! in tests marked "Round 3", which follow the firmware after #761
//! (`Sequence`, a Stop that survives any restart) and cite lines as of
//! 9ed8eabf.

mod api;
mod cli;
mod comms;
mod control_port;
mod deploy;
mod deploy_with_list;
mod differential;
mod fixtures;
mod harness;
mod holds;
mod list_save_rule;
mod hostile;
mod program;
mod save;
mod share_writes;
mod starts;
mod writes;
