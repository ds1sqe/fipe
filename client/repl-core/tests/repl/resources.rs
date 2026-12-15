//! Resource display, replay and ownership at driver boundaries.

use super::*;

fn resource_tool_repl() -> Hosted {
    let mut repl = hosted();
    written(
        test_host_sources(
            &mut repl,
            "resource-tool",
            &[(
                "commands",
                "pub type resource Table\npub acquire: () -> Table",
            )],
        )
        .unwrap(),
    );
    repl
}

fn resource_tool_answer(repl: &mut Hosted, id: &RequestId) -> Vec<Out> {
    use fipe_value::value::resource::{ResourceDomain, ResourceType};
    test_answer(repl, id, |call| {
        let tables = call.tables();
        assert_eq!(tables.declarations[call.declaration()].label, "acquire");
        let ty = ResourceType::registered(tables, "commands", "Table").unwrap();
        Reply::Value(Ok(ResourceDomain::new()
            .issue(&ty, std::rc::Rc::from(&b"SECRET-resource-tool-key"[..]))))
    })
    .unwrap()
}

#[test]
fn resource_tool_display_is_redacted_and_not_executable() {
    let mut repl = resource_tool_repl();
    let id = call_request(&test_feed(&mut repl, b"t = acquire ()\n\n"));
    assert_eq!(written(resource_tool_answer(&mut repl, &id)), "fipe> ");
    assert_eq!(
        written(test_feed(&mut repl, b"t\n\n")),
        "<resource>\nfipe> "
    );
    assert_eq!(
        written(test_feed(&mut repl, b"(7, t)\n\n")),
        "(7, <resource>)\nfipe> "
    );
    written(test_feed(
        &mut repl,
        b"type ResourceBox { value: Table }\n\n",
    ));
    assert_eq!(
        written(test_feed(&mut repl, b"ResourceBox t\n\n")),
        "ResourceBox <resource>\nfipe> "
    );
    assert_eq!(repl.host_mut().calls, 1);
    repl.host_mut().calls = 0;
    assert_eq!(
        written(test_feed(&mut repl, b"([t], (n => n + 1))\n\n")),
        "([<resource>], <function>)\nfipe> "
    );
    assert_eq!(repl.host_mut().calls, 0);
    let pasted = test_feed(&mut repl, b"<resource>\n\n");
    assert!(
        pasted.iter().all(|out| !matches!(out, Out::Call { .. })),
        "{pasted:?}"
    );
    let diagnostic = written(pasted);
    assert!(!diagnostic.contains("SECRET"));
    let errors = parse::parse(lex::lex("<resource>")).unwrap_err();
    assert!(!errors.is_empty());
    assert!(
        errors
            .iter()
            .any(|error| diagnostic.contains(&error.reason.to_string())),
        "{diagnostic}"
    );
    assert_eq!(
        written(test_feed(&mut repl, b"\"<resource>\"\n\n")),
        "\"<resource>\"\nfipe> "
    );
}

#[test]
fn resource_tool_replacement_replay_does_not_reacquire() {
    let mut repl = resource_tool_repl();
    let id = call_request(&test_feed(&mut repl, b"t = acquire ()\n\n"));
    written(resource_tool_answer(&mut repl, &id));
    let reset = reset_gate(
        &repl
            .host_sources(
                "replacement",
                &[(
                    "commands",
                    "pub type resource Table\npub acquire: () -> Table",
                )],
            )
            .unwrap(),
        fipe_repl_core::ResetReason::HostReplacement,
    );
    let (_, start) = start_gate(&repl.resume(&reset).unwrap());
    // Exact End shape rejects an unexpected Call/File without invoking any callback.
    let (_, result, end) = end_gate(&repl.resume(&start).unwrap());
    assert!(
        matches!(result, fipe_repl_core::RunEnd::Fault(_)),
        "{result:?}"
    );
    let output = written(repl.resume(&end).unwrap());
    assert!(!output.contains("<resource>"), "{output}");
    assert!(!output.contains("SECRET"), "{output}");
    assert!(!repl.complete("t").candidates.contains(&"t".to_owned()));
    assert!(written(test_feed(&mut repl, b"t\n\n")).contains("unknown name"));
}

// This small boundary fixture deliberately does not duplicate the Core grant registry.
struct ResourceOwnerRow {
    value: value::Value,
    payload: Option<String>,
}
struct ResourceOwnerPump {
    domain: value::resource::ResourceDomain,
    rows: Vec<ResourceOwnerRow>,
    new: Option<Vec<usize>>,
    events: Vec<&'static str>,
    reads: Vec<String>,
    released: usize,
    exited: bool,
}
impl ResourceOwnerPump {
    fn new() -> Self {
        Self {
            domain: value::resource::ResourceDomain::new(),
            rows: Vec::new(),
            new: None,
            events: Vec::new(),
            reads: Vec::new(),
            released: 0,
            exited: false,
        }
    }
    fn release(&mut self, index: usize) {
        if self.rows[index].payload.take().is_some() {
            self.released += 1;
            self.events.push("release");
        }
    }
    fn terminal(&mut self, result: &fipe_repl_core::RunEnd) {
        let created = self.new.take().expect("Start precedes End");
        match result {
            fipe_repl_core::RunEnd::Success => {
                self.events.push("end-success");
                for _ in created {
                    self.events.push("commit");
                }
            }
            fipe_repl_core::RunEnd::Abandoned => {
                self.events.push("end-abandon");
                for index in created {
                    self.events.push("revoke");
                    self.release(index);
                }
            }
            other @ fipe_repl_core::RunEnd::Fault(_) => {
                panic!("unexpected {other:?}")
            }
        }
    }
    fn answer(&mut self, call: &HostCall<'_>) -> Reply {
        use fipe_value::value::resource::ResourceType;
        assert!(self.new.is_some(), "owner opens before effects");
        let (tables, arguments) = (call.tables(), call.arguments());
        match tables.declarations[call.declaration()].label.as_str() {
            "acquire" => {
                let ty = ResourceType::registered(tables, "commands", "Table")
                    .unwrap();
                let index = self.rows.len();
                let key = u64::try_from(index).unwrap().to_le_bytes();
                let value = self.domain.issue(&ty, std::rc::Rc::from(&key[..]));
                self.rows.push(ResourceOwnerRow {
                    value: value.clone(),
                    payload: Some("repl private actual row".into()),
                });
                self.new.as_mut().unwrap().push(index);
                self.events.push("create");
                Reply::Value(Ok(value))
            }
            "read_table" => {
                let row = self
                    .rows
                    .iter()
                    .find(|row| row.value == arguments[0])
                    .expect("owned alias");
                let payload = row.payload.as_ref().expect("live payload");
                self.events.push("borrow");
                self.reads.push(payload.clone());
                Reply::Value(Ok(Value::text(payload)))
            }
            other => panic!("unexpected {other}"),
        }
    }
    /// The owner's offers cover each external declaration.
    fn offers(
        checked_declarations: CheckedDeclarations,
    ) -> Result<Offers<'static, Self, Reply>, RunError> {
        let offer_rows = (0..checked_declarations.members().len())
            .filter_map(|selector| checked_declarations.declaration(selector))
            .map(|member| {
                Offer::new(
                    member,
                    Transport::Value,
                    |owner: &mut Self, call| owner.answer(&call),
                )
            })
            .collect();
        Offers::new(checked_declarations, offer_rows, OfferLimits::default())
    }
}
type Owned = Repl<ResourceOwnerPump>;
impl ResourceOwnerPump {
    fn acknowledge(
        repl: &mut Owned,
        resume: &fipe_repl_core::ResumeId,
        event: &'static str,
    ) -> Vec<Out> {
        let outs = repl.resume(resume).unwrap();
        repl.host_mut().events.push(event);
        assert_eq!(repl.resume(resume), Err(DriveError::WrongContinuation));
        outs
    }
    fn interrupt(repl: &mut Owned, stale: &RequestId) {
        repl.host_mut().events.push("invalidate");
        let abandoned = repl.interrupt();
        assert!(Self::pump(repl, abandoned).is_none());
        assert_eq!(repl.answer(stale), Err(DriveError::WrongRequest));
        let owner = repl.host_mut();
        assert_eq!(owner.released, 1);
        assert!(owner.rows[0].payload.is_some());
        assert!(owner.rows[1].payload.is_none());
        assert!(owner.events.ends_with(&[
            "pause",
            "invalidate",
            "end-abandon",
            "revoke",
            "release",
            "resume-end"
        ]));
    }
    fn pump(repl: &mut Owned, outs: Vec<Out>) -> Option<RequestId> {
        let mut queue = VecDeque::from(outs);
        while let Some(out) = queue.pop_front() {
            match out {
                Out::Write(_) => {}
                Out::Start { resume, .. } => {
                    let owner = repl.host_mut();
                    assert!(owner.new.is_none());
                    owner.events.push("start");
                    owner.new = Some(Vec::new());
                    queue.extend(Self::acknowledge(
                        repl,
                        &resume,
                        "resume-start",
                    ));
                }
                Out::End { result, resume, .. } => {
                    repl.host_mut().terminal(&result);
                    queue.extend(Self::acknowledge(
                        repl,
                        &resume,
                        "resume-end",
                    ));
                }
                Out::Call { id } => {
                    // Out::Call exposes only a token; this fixed source pauses after read and acquire.
                    let owner = repl.host_mut();
                    if owner.new.as_ref().unwrap().len() == 1
                        && owner.rows.len() == 2
                    {
                        assert!(queue.is_empty());
                        owner.events.push("pause");
                        return Some(id);
                    }
                    queue.extend(repl.answer(&id).unwrap());
                }
                Out::Reset { resume, .. } => {
                    let owner = repl.host_mut();
                    assert!(owner.new.is_none());
                    owner.events.push("dispose");
                    for index in 0..owner.rows.len() {
                        owner.release(index);
                    }
                    queue.extend(Self::acknowledge(
                        repl,
                        &resume,
                        "resume-reset",
                    ));
                }
                Out::Exit => {
                    let owner = repl.host_mut();
                    owner.events.push("exit");
                    owner.exited = true;
                }
                other @ (Out::File { .. } | Out::Parked { .. }) => {
                    panic!("unexpected {other:?}")
                }
            }
        }
        None
    }
}

#[test]
fn resource_owner_boundaries_commit_abandon_and_dispose_real_tables() {
    let mut repl =
        Repl::with_host(ResourceOwnerPump::new(), ResourceOwnerPump::offers);
    let setup = repl.host_sources("resource-owner", &[("commands", "pub type resource Table\npub acquire: () -> Table\npub read_table: Table -> String\npub pause_table: Table -> ()")]).unwrap();
    assert!(ResourceOwnerPump::pump(&mut repl, setup).is_none());
    repl.host_mut().events.clear();
    let first = repl.feed(b"t = acquire ()\n\n");
    assert!(ResourceOwnerPump::pump(&mut repl, first).is_none());
    assert_eq!(
        repl.host_mut().events,
        [
            "start",
            "resume-start",
            "create",
            "end-success",
            "commit",
            "resume-end"
        ]
    );
    assert_eq!(repl.host_mut().released, 0);
    let next = repl.feed(
        b"{\nseen = read_table t\nfresh = acquire ()\npause_table fresh\n}\n\n",
    );
    let stale =
        ResourceOwnerPump::pump(&mut repl, next).expect("real pending pause");
    let owner = repl.host_mut();
    assert_eq!(owner.rows.len(), 2);
    assert_eq!(owner.released, 0);
    assert_eq!(owner.reads, ["repl private actual row"]);
    ResourceOwnerPump::interrupt(&mut repl, &stale);
    let read = repl.feed(b"read_table t\n\n");
    assert!(ResourceOwnerPump::pump(&mut repl, read).is_none());
    let owner = repl.host_mut();
    assert_eq!(owner.released, 1);
    assert_eq!(
        owner.reads,
        ["repl private actual row", "repl private actual row"]
    );
    let close = repl.close().unwrap();
    assert!(ResourceOwnerPump::pump(&mut repl, close).is_none());
    let owner = repl.host_mut();
    assert!(owner.exited);
    assert_eq!(owner.released, 2);
    assert!(owner.events.ends_with(&[
        "dispose",
        "release",
        "resume-reset",
        "exit"
    ]));
    assert!(repl.close().unwrap().is_empty());
    assert_eq!(repl.host_mut().released, 2);
}
