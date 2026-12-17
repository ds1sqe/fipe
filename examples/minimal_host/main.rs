//! A minimal application-owned Host on the checked admission path.
//!
//! It imports no Standard adapter. The application registers declarations
//! and portable sources from memory, grants read-only storage access,
//! supplies the input and output streams, and drives each request itself.
extern crate alloc;

// The example uses only part of the shared core.
#[allow(dead_code)]
#[path = "host.rs"]
mod host;

use fipe::{admit::RunError, value::Value};
use host::MinimalHost;

fn main() {
    let mut app = MinimalHost::new(&[("motd", "hello, fipe")]);

    let shout = app.check("use report\nreport.shout").expect("checked line");
    let result = app
        .run(&shout, Some(Value::text("motd")))
        .expect("admitted");
    assert_eq!(result, Ok(Value::Int(11)));
    assert_eq!(app.store.output, ["HELLO, FIPE"]);
    println!("shout: {result:?}, output {:?}", app.store.output);

    // `write` is declared but not granted: refused before any effect.
    let write = app
        .check("use store\nname => store.write name \"changed\"")
        .expect("checked line");
    let calls = app.store.calls;
    let refused = app.run(&write, Some(Value::text("motd"))).unwrap_err();
    assert!(matches!(refused, RunError::MissingMember { .. }));
    assert_eq!(app.store.calls, calls);
    assert_eq!(app.store.doc("motd"), Some("hello, fipe"));
    println!("write: refused {}", refused.diagnostic());
}
