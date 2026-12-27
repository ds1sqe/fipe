//! Pause, termination and disconnect during a live sleep.

use super::*;

/// The binary over stdio, each message it sends stamped when it arrives.
pub struct Sleeper {
    child: std::process::Child,
    stdin: std::process::ChildStdin,
    arrived: std::sync::mpsc::Receiver<(Instant, Value)>,
    seen: Vec<Value>,
    seq: u64,
}

impl Sleeper {
    /// Launch `time_effects.sleep` of `nanos` and configure it; the
    /// moment `configurationDone` was answered.
    fn launch(name: &str, nanos: u64) -> (Self, Instant) {
        let dir = scratch(name);
        let program = dir.join("sleep.fipe");
        std::fs::write(
            &program,
            format!("time_effects.sleep (time_types.Duration {nanos})\n"),
        )
        .unwrap();
        let mut sleeper = Self::start(
            json!({ "program": program, "hostProfile": "standard" }),
        );
        let (done, _) = sleeper.until(|m| m["command"] == "configurationDone");
        (sleeper, done)
    }

    /// Launch with `arguments` and configure it.
    pub fn start(arguments: Value) -> Self {
        let spawn = SPAWN.lock().unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_fipe-dap"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        drop(spawn);
        let stdin = child.stdin.take().unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let (stamp, arrived) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            while let Ok(Some(Incoming::Message(message))) =
                protocol::read(&mut output)
            {
                if stamp.send((Instant::now(), message)).is_err() {
                    break;
                }
            }
        });
        let mut sleeper = Self {
            child,
            stdin,
            arrived,
            seen: Vec::new(),
            seq: 0,
        };
        sleeper.send("initialize", Value::Null);
        sleeper.send("launch", arguments);
        sleeper.send("configurationDone", Value::Null);
        sleeper
    }

    /// Send a request; the moment it was sent.
    pub fn send(&mut self, command: &str, arguments: Value) -> Instant {
        self.seq += 1;
        let mut request =
            json!({ "seq": self.seq, "type": "request", "command": command });
        request["arguments"] = arguments;
        protocol::write(&mut self.stdin, &request).unwrap();
        self.stdin.flush().unwrap();
        Instant::now()
    }

    /// The first message `matches` takes, and its arrival. The bound
    /// only catches a hung adapter: checking over the Standard library
    /// takes seconds in a debug build.
    pub fn until(
        &mut self,
        matches: impl Fn(&Value) -> bool,
    ) -> (Instant, Value) {
        loop {
            let (at, message) = self
                .arrived
                .recv_timeout(Duration::from_secs(120))
                .expect("the adapter answers");
            self.seen.push(message.clone());
            if matches(&message) {
                return (at, message);
            }
        }
    }

    /// Every message sent so far.
    pub fn seen(&mut self) -> &[Value] {
        while let Ok((_, message)) = self.arrived.try_recv() {
            self.seen.push(message);
        }
        &self.seen
    }

    /// Disconnect; whether the adapter exited cleanly.
    pub fn disconnect(mut self) -> bool {
        self.send("disconnect", Value::Null);
        drop(self.stdin);
        self.child.wait().unwrap().success()
    }
}

fn sleep_line(message: &Value) -> bool {
    message["body"]["category"] == "console"
        && message["body"]["output"]
            .as_str()
            .is_some_and(|line| line.starts_with("call time_effects.sleep"))
}

#[test]
fn terminate_ends_a_live_sleep_at_once() {
    let (mut sleeper, done) =
        Sleeper::launch("terminate-sleep", 10_000_000_000);
    std::thread::sleep(Duration::from_millis(100));
    let sent = sleeper.send("terminate", Value::Null);
    let (at, _) = sleeper.until(|m| m["event"] == "terminated");
    let took = at.duration_since(sent);
    assert!(took <= Duration::from_millis(50), "{took:?}");
    let seen = sleeper.seen();
    let terminate = seen.iter().find(|m| m["command"] == "terminate").unwrap();
    assert_eq!(terminate["success"], true, "{terminate}");
    assert!(!seen.iter().any(sleep_line), "{seen:?}");
    assert!(seen.iter().any(|m| m["event"] == "exited"));
    assert!(sleeper.disconnect());
    assert!(done.elapsed() < Duration::from_secs(5));
}

#[test]
fn a_pause_during_a_live_sleep_holds_its_reply_until_continue() {
    let (mut sleeper, done) = Sleeper::launch("pause-sleep", 300_000_000);
    std::thread::sleep(
        Duration::from_millis(50).saturating_sub(done.elapsed()),
    );
    let sent = sleeper.send("pause", Value::Null);
    let (at, stopped) = sleeper.until(|m| m["event"] == "stopped");
    assert_eq!(stopped["body"]["reason"], "pause");
    let took = at.duration_since(sent);
    assert!(took <= Duration::from_millis(50), "{took:?}");
    sleeper.send("stackTrace", json!({ "threadId": 1 }));
    let (_, trace) = sleeper.until(|m| m["command"] == "stackTrace");
    assert_eq!(trace["success"], true, "{trace}");
    assert_eq!(trace["body"]["stackFrames"][0]["name"], "main");
    // The timer finishes while paused; its reply waits.
    std::thread::sleep(
        Duration::from_millis(400).saturating_sub(done.elapsed()),
    );
    let seen = sleeper.seen();
    assert!(!seen.iter().any(sleep_line), "{seen:?}");
    let resumed = sleeper.send("continue", Value::Null);
    let (at, line) = sleeper.until(sleep_line);
    let took = at.duration_since(resumed);
    assert!(took <= Duration::from_millis(50), "{took:?}");
    let line = line["body"]["output"].as_str().unwrap();
    assert!(line.ends_with("-> Ok ()\n"), "{line}");
    sleeper.until(|m| m["event"] == "terminated");
    assert!(sleeper.disconnect());
}

#[test]
fn disconnect_during_a_live_sleep_ends_the_adapter() {
    let (sleeper, _) = Sleeper::launch("disconnect-sleep", 10_000_000_000);
    std::thread::sleep(Duration::from_millis(50));
    let began = Instant::now();
    assert!(sleeper.disconnect());
    let took = began.elapsed();
    assert!(took < Duration::from_secs(1), "{took:?}");
}
