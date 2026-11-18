//! Outside consumer of canonical time sources and the common runtime engine.
pub use fipe::library::time::SOURCES;
pub use fipe_host_runtime::{
    time::{ClockSource, WallSource},
    work::{Context, Host, Limits, Progress, Selection, TimeGroups},
};

pub fn context(groups: TimeGroups) -> Context {
    Context::new(
        &Selection {
            time: Some(groups),
            ..Selection::default()
        },
        SOURCES,
        "use std.time\nuse time_types",
    )
    .unwrap()
}
pub fn run(
    context: &mut Context,
    host: &mut Host,
    source: &str,
    input: Option<fipe::value::Value>,
) -> fipe::value::Value {
    let checked = context.prepare(source).unwrap();
    let Progress::Done(Ok(value)) =
        context.execute(host, &checked, input).unwrap().1
    else {
        panic!("time program did not finish")
    };
    value
}
