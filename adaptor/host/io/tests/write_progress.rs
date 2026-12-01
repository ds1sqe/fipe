//! Checked prefixes and one-attempt writes over actual destination bytes.
use fipe_io::{WriteCountError, WriteProgress};

#[test]
fn invalid_counts_never_advance_or_overflow() {
    let mut cursor = WriteProgress::new(b"ABCD");
    assert_eq!(cursor.advance(usize::MAX), Err(WriteCountError::Protocol));
    assert_eq!(cursor.accepted(), 0);
    cursor.advance(2).unwrap();
    for count in [3, usize::MAX] {
        assert_eq!(cursor.advance(count), Err(WriteCountError::Protocol));
        assert_eq!(cursor.accepted(), 2);
        assert_eq!(cursor.remaining(), b"CD");
    }
    assert_eq!(cursor.advance(0), Err(WriteCountError::NoProgress));
    assert_eq!(cursor.accepted(), 2);
    cursor.advance(2).unwrap();
    assert!(cursor.remaining().is_empty());
    cursor.advance(0).unwrap();
    assert_eq!(cursor.advance(1), Err(WriteCountError::Protocol));
}

#[test]
fn empty_cursor_is_complete_without_progress() {
    let mut cursor = WriteProgress::new(b"");
    cursor.advance(0).unwrap();
    assert_eq!(cursor.accepted(), 0);
    assert_eq!(cursor.advance(usize::MAX), Err(WriteCountError::Protocol));
}

#[cfg(feature = "std")]
mod native {
    use super::*;
    use fipe_io::native::{write_once, WriteError};
    use std::{
        collections::VecDeque,
        fs,
        io::{self, Read, Write},
        path::{Path, PathBuf},
        sync::atomic::{AtomicUsize, Ordering},
    };

    fn scratch() -> PathBuf {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
            "progress-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    enum Step {
        Count(usize),
        Error(io::Error),
    }
    struct Controlled {
        sink: Box<dyn Write>,
        steps: VecDeque<Step>,
        offers: Vec<Vec<u8>>,
        flushes: usize,
        flush_error: bool,
    }
    impl Controlled {
        fn new(
            sink: impl Write + 'static,
            steps: impl IntoIterator<Item = Step>,
        ) -> Self {
            Self {
                sink: Box::new(sink),
                steps: steps.into_iter().collect(),
                offers: Vec::new(),
                flushes: 0,
                flush_error: false,
            }
        }
    }
    impl Write for Controlled {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.offers.push(bytes.to_vec());
            let count = match self.steps.pop_front() {
                Some(Step::Error(error)) => return Err(error),
                Some(Step::Count(count)) => count,
                None => bytes.len(),
            };
            if count <= bytes.len() {
                self.sink.write_all(&bytes[..count])?;
            }
            Ok(count)
        }
        fn flush(&mut self) -> io::Result<()> {
            self.flushes += 1;
            if self.flush_error {
                return Err(io::Error::other("explicit flush failed"));
            }
            self.sink.flush()
        }
    }
    fn failure(kind: io::ErrorKind) -> Step {
        Step::Error(io::Error::new(kind, "native failure"))
    }

    #[test]
    fn short_writes_offer_only_the_suffix_and_write_actual_binary_file_bytes() {
        let path = scratch().join("bytes");
        let mut writer =
            Controlled::new(fs::File::create(&path).unwrap(), [Step::Count(2)]);
        let mut cursor = WriteProgress::new(&[0, 255, b'C', b'D']);
        assert_eq!(write_once(&mut writer, &mut cursor).unwrap(), 2);
        assert_eq!(cursor.remaining(), b"CD");
        assert_eq!(write_once(&mut writer, &mut cursor).unwrap(), 2);
        assert!(cursor.remaining().is_empty());
        assert_eq!(writer.offers, [vec![0, 255, b'C', b'D'], b"CD".to_vec()]);
        assert_eq!(fs::read(path).unwrap(), [0, 255, b'C', b'D']);
        assert_eq!(writer.flushes, 0);
    }

    #[test]
    fn failure_after_a_prefix_retains_actual_ab_and_the_cursor() {
        let path = scratch().join("bytes");
        let mut writer = Controlled::new(
            fs::File::create(&path).unwrap(),
            [Step::Count(2), failure(io::ErrorKind::BrokenPipe)],
        );
        let mut cursor = WriteProgress::new(b"ABCD");
        assert_eq!(write_once(&mut writer, &mut cursor).unwrap(), 2);
        let Err(WriteError::Native(error)) =
            write_once(&mut writer, &mut cursor)
        else {
            panic!("original error")
        };
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
        assert_eq!(cursor.accepted(), 2);
        assert_eq!(cursor.remaining(), b"CD");
        assert_eq!(writer.offers, [b"ABCD".to_vec(), b"CD".to_vec()]);
        assert_eq!(fs::read(path).unwrap(), b"AB");
    }

    #[test]
    fn interrupted_once_stops_until_the_caller_resumes_the_same_suffix() {
        let path = scratch().join("bytes");
        let mut writer = Controlled::new(
            fs::File::create(&path).unwrap(),
            [Step::Count(2), failure(io::ErrorKind::Interrupted)],
        );
        let mut cursor = WriteProgress::new(b"ABCD");
        write_once(&mut writer, &mut cursor).unwrap();
        assert!(
            matches!(write_once(&mut writer, &mut cursor), Err(WriteError::Native(error)) if error.kind() == io::ErrorKind::Interrupted)
        );
        assert_eq!(cursor.accepted(), 2);
        assert_eq!(writer.offers.len(), 2);
        assert_eq!(fs::read(&path).unwrap(), b"AB");
        assert_eq!(write_once(&mut writer, &mut cursor).unwrap(), 2);
        assert!(cursor.remaining().is_empty());
        assert_eq!(
            writer.offers,
            [b"ABCD".to_vec(), b"CD".to_vec(), b"CD".to_vec()]
        );
        assert_eq!(fs::read(path).unwrap(), b"ABCD");
    }

    #[test]
    fn zero_and_protocol_stop_without_advancing_retrying_or_panicking() {
        for count in [0, 3, usize::MAX] {
            let mut writer = Controlled::new(
                Vec::new(),
                [Step::Count(2), Step::Count(count)],
            );
            let mut cursor = WriteProgress::new(b"ABCD");
            write_once(&mut writer, &mut cursor).unwrap();
            let error = write_once(&mut writer, &mut cursor).unwrap_err();
            if count == 0 {
                assert!(matches!(error, WriteError::NoProgress));
            } else {
                assert!(matches!(error, WriteError::Protocol));
            }
            assert_eq!(cursor.accepted(), 2);
            assert_eq!(writer.offers.len(), 2);
        }
    }

    #[derive(Debug)]
    struct Payload(String);
    impl std::fmt::Display for Payload {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str(&self.0)
        }
    }
    impl std::error::Error for Payload {}

    #[test]
    fn native_errors_keep_the_original_payload_and_full_message() {
        let message = "é".repeat(300);
        let mut writer = Controlled::new(
            Vec::new(),
            [Step::Error(io::Error::other(Payload(message.clone())))],
        );
        let mut cursor = WriteProgress::new(b"ABCD");
        let Err(WriteError::Native(error)) =
            write_once(&mut writer, &mut cursor)
        else {
            panic!("original error")
        };
        assert_eq!(cursor.accepted(), 0);
        assert_eq!(error.to_string(), message);
        assert_eq!(
            error
                .get_ref()
                .unwrap()
                .downcast_ref::<Payload>()
                .unwrap()
                .0,
            message
        );
        assert_eq!(writer.offers.len(), 1);
    }

    #[test]
    fn would_block_stops_and_empty_attempt_never_calls_the_writer() {
        let mut writer =
            Controlled::new(Vec::new(), [failure(io::ErrorKind::WouldBlock)]);
        let mut empty = WriteProgress::new(b"");
        assert_eq!(write_once(&mut writer, &mut empty).unwrap(), 0);
        assert!(writer.offers.is_empty());
        assert_eq!(writer.flushes, 0);
        let mut cursor = WriteProgress::new(b"ABCD");
        assert!(matches!(
            write_once(&mut writer, &mut cursor),
            Err(WriteError::Native(error)) if error.kind() == io::ErrorKind::WouldBlock
        ));
        assert_eq!(cursor.accepted(), 0);
        assert_eq!(writer.offers.len(), 1);
    }

    #[test]
    fn explicit_flush_is_separate_and_failure_preserves_accepted_bytes() {
        let path = scratch().join("bytes");
        let mut writer = Controlled::new(fs::File::create(&path).unwrap(), []);
        writer.flush_error = true;
        let mut cursor = WriteProgress::new(b"ABCD");
        assert_eq!(write_once(&mut writer, &mut cursor).unwrap(), 4);
        assert_eq!(writer.flushes, 0);
        assert_eq!(
            writer.flush().unwrap_err().to_string(),
            "explicit flush failed"
        );
        assert_eq!(writer.flushes, 1);
        assert_eq!(fs::read(path).unwrap(), b"ABCD");
    }

    #[cfg(unix)]
    #[test]
    fn supplied_unix_stream_receives_exactly_the_short_written_bytes() {
        let (stream, mut peer) =
            std::os::unix::net::UnixStream::pair().unwrap();
        let mut writer = Controlled::new(stream, [Step::Count(2)]);
        let mut cursor = WriteProgress::new(b"ABCD");
        assert_eq!(write_once(&mut writer, &mut cursor).unwrap(), 2);
        assert_eq!(write_once(&mut writer, &mut cursor).unwrap(), 2);
        assert!(cursor.remaining().is_empty());
        assert_eq!(writer.offers, [b"ABCD".to_vec(), b"CD".to_vec()]);
        drop(writer);
        let mut received = Vec::new();
        peer.read_to_end(&mut received).unwrap();
        assert_eq!(received, b"ABCD");
    }

    #[test]
    fn caller_chunking_counts_actual_attempts_without_per_byte_dispatch() {
        for (chunk, short, expected) in
            [(1, false, 4), (4, false, 1), (4, true, 2)]
        {
            let path = scratch().join("bytes");
            let steps = if short {
                vec![Step::Count(2)]
            } else {
                Vec::new()
            };
            let mut writer =
                Controlled::new(fs::File::create(&path).unwrap(), steps);
            for bytes in b"ABCD".chunks(chunk) {
                let mut cursor = WriteProgress::new(bytes);
                while !cursor.remaining().is_empty() {
                    write_once(&mut writer, &mut cursor).unwrap();
                }
            }
            assert_eq!(writer.offers.len(), expected);
            assert_eq!(fs::read(path).unwrap(), b"ABCD");
            assert_eq!(writer.flushes, 0);
        }
    }
}
