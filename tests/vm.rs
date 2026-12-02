//! The machine over the graph: evaluation rows through `check`,
//! `compile` and `vm::Machine`.
mod common;

use fipe::{
    check,
    decl::Declarations,
    embed::Outcome,
    hir,
    lex::lex,
    parse::parse,
    value::{structural, Value},
    vm::{Fault, Machine},
};

#[path = "vm/run.rs"]
mod run;

#[path = "vm/abandon.rs"]
mod abandon;
#[path = "vm/arith.rs"]
mod arith;
#[path = "vm/budget.rs"]
mod budget;
#[path = "vm/calls.rs"]
mod calls;
#[path = "vm/closures.rs"]
mod closures;
#[path = "vm/containers.rs"]
mod containers;
#[path = "vm/depth.rs"]
mod depth;
#[path = "vm/dispatch.rs"]
mod dispatch;
#[path = "vm/entries.rs"]
mod entries;
#[path = "vm/fallback.rs"]
mod fallback;
#[path = "vm/faults.rs"]
mod faults;
#[path = "vm/globals.rs"]
mod globals;
#[path = "vm/host.rs"]
mod host;
#[path = "vm/input.rs"]
mod input;
#[path = "vm/laws.rs"]
mod laws;
#[path = "vm/lifts.rs"]
mod lifts;
#[path = "vm/lines.rs"]
mod lines;
#[path = "vm/main_lines.rs"]
mod main_lines;
#[path = "vm/natives.rs"]
mod natives;
#[path = "vm/outcomes.rs"]
mod outcomes;
#[path = "vm/replies.rs"]
mod replies;
#[path = "vm/suspend.rs"]
mod suspend;
#[path = "vm/text.rs"]
mod text;
#[path = "vm/withdraw.rs"]
mod withdraw;

#[path = "vm/resources.rs"]
mod resources;

/// `BodyFrame` keeps no `Drop`, so a caller may move its public fields out.
#[test]
fn public_fields_move_out_of_body_frame() {
    fn parts(
        frame: fipe::vm::BodyFrame,
    ) -> (Vec<Value>, Vec<Value>, Vec<hir::Type>) {
        (frame.locals, frame.captures, frame.meanings)
    }
    let parts: fn(fipe::vm::BodyFrame) -> _ = parts;
    assert_eq!(
        core::mem::size_of_val(&parts),
        core::mem::size_of::<usize>()
    );
}
