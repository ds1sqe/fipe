//! Launched by the package check with deliberately different process args.
use fipe::value::Value;
use fipe_env_host_proof::{run, script, Environment, MEMBERS};

fn main() {
    assert!(std::env::args()
        .skip(1)
        .eq(["PROCESS_ONLY", "--not-script"]));
    let code = script("use std.env\nshow (env.args ())");
    let mut host = Environment::new(&["input.csv"], None);
    assert_eq!(
        run(&mut host, &MEMBERS, &code).unwrap(),
        Value::text(r#"Ok ["input.csv"]"#)
    );
}
