//! Compare median VM and native wall times. Run from the workspace root
//! with `cargo +1.98.1 test -p fipe-codegen-x64-elf --release --locked
//! --offline --test speed -- --ignored --nocapture`.
use fipe_embed::embed::Outcome;
use fipe_native::codec::Unit;
use fipe_value::value::structural::show;
use fipe_vm::vm::Machine;
use std::{
    process::Command,
    time::{Duration, Instant},
};

mod common;

const RUNS: usize = 7;

/// Name, source and expected display. The typed additions and the vector
/// argument let admission follow the calls at the original input sizes.
const PROGRAMS: &[(&str, &str, &str)] = &[
    ("startup", "0", "0"),
    (
        "deep recursion",
        "plus: Integer -> Integer -> Integer = a b => a + b\n\
         down: Integer -> Integer = \
         n => if n == 0 { 0 } else { plus n (down (n - 1)) }\n\
         down 1000000",
        "500000500000",
    ),
    (
        "fib",
        "plus: Integer -> Integer -> Integer = a b => a + b\n\
         fib: Integer -> Integer = \
         n => if n < 2 { n } else { plus (fib (n - 1)) (fib (n - 2)) }\n\
         fib 25",
        "75025",
    ),
    (
        "map/fold",
        "grow: Integer -> Vec<Integer> -> Vec<Integer> = \
         k xs => if k == 0 { xs } else { grow (k - 1) (xs.concat xs) }\n\
         xs = grow 18 [1]\n\
         xs | map (n => n * 3) | fold 0 (acc n => acc + n)",
        "786432",
    ),
];

fn median(mut times: Vec<Duration>) -> Duration {
    times.sort();
    times[times.len() / 2]
}

#[test]
#[ignore = "a measurement, run by hand"]
fn the_native_backend_against_the_vm() {
    println!("| program | VM | native | VM / native |");
    println!("| --- | --- | --- | --- |");
    for &(name, source, expected) in PROGRAMS {
        let (unit, program) = Unit::new(source, Vec::new(), Vec::new())
            .unwrap_or_else(|error| panic!("{name}: {error}"));
        let executable =
            common::executable(&name.replace([' ', '/'], "-"), &unit, &program);
        let vm = median(
            (0..RUNS)
                .map(|_| {
                    let start = Instant::now();
                    let outcome = Machine::new(None).run(&program);
                    let time = start.elapsed();
                    let Outcome::Done(Ok(value)) = outcome else {
                        panic!("{name}: the VM run does not end with a value")
                    };
                    let shown = show(&value, &program.tables.borrow());
                    assert_eq!(shown, expected, "{name}");
                    time
                })
                .collect(),
        );
        let expected_stdout = format!("{expected}\n").into_bytes();
        let native = median(
            (0..RUNS)
                .map(|_| {
                    let start = Instant::now();
                    let output = Command::new(&executable)
                        .env_remove("FIPE_BUDGET")
                        .output();
                    let time = start.elapsed();
                    let output = output.unwrap();
                    assert!(
                        output.status.success(),
                        "{name}: {}: {}",
                        output.status,
                        String::from_utf8_lossy(&output.stderr)
                    );
                    assert_eq!(output.stdout, expected_stdout, "{name}");
                    time
                })
                .collect(),
        );
        let ratio = vm.as_secs_f64() / native.as_secs_f64();
        println!("| {name} | {vm:.2?} | {native:.2?} | {ratio:.2} |");
    }
}
