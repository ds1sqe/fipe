use std::{io, process::Command};

#[test]
fn refusal_keeps_status_when_the_stderr_reader_closes() {
    let mut command =
        Command::new(env!("CARGO_BIN_EXE_fipe-linked-provider-example"));
    let open = command.output().unwrap();
    assert_eq!(open.status.code(), Some(1));
    assert!(open.stdout.is_empty());
    assert_eq!(
        open.stderr,
        b"error[NAT070] native.linked-arguments: usage: \
          fipe-linked-provider-example c|rust ABSOLUTE_API_PATH\n"
    );

    let (reader, writer) = io::pipe().unwrap();
    drop(reader);
    let closed = command.stderr(writer).output().unwrap();
    assert_eq!(closed.status.code(), Some(1));
    assert!(closed.stdout.is_empty());
}
