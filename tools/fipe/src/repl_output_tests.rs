use super::*;
use std::io::Write;
struct Broken;
impl Write for Broken {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::ErrorKind::BrokenPipe.into())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
/// The REPL writes the host's output around each call; a failed
/// stream fails it, which the driver takes as fatal before the call
/// and after it alike.
#[test]
fn output_repl_flush_fails_on_a_failed_stream() {
    let policy = || Policy::new(&std::env::temp_dir(), &[]).unwrap();
    let mut host = Host::new(policy()).streaming(Broken, io::sink());
    // Nothing to write yet: the stream is not touched.
    assert!(repl_flush(&mut host).is_ok());
    host.sink.success.extend_from_slice(b"before");
    assert!(repl_flush(&mut host)
        .unwrap_err()
        .contains("cannot write output"));
    // A failed pair stays failed.
    assert!(repl_flush(&mut host).is_err());
    let mut healthy = Host::new(policy()).streaming(io::sink(), io::sink());
    healthy.sink.success.extend_from_slice(b"payload");
    assert!(repl_flush(&mut healthy).is_ok());
}
