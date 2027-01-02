//! Root ownership during deep predicate execution and abandonment.
use super::*;

const PUBLIC_DEEP_HOST: &str = "pub type Box<T>: Ord { pub payload: Vec<T>, pub rank: Integer }\nimpl Box<a>: Eq { eq: Self -> (self: Self) -> Bool = other self => self.rank == other.rank }\nimpl Box<a>: Ord { cmp: Self -> (self: Self) -> Ordering = other self => self.rank.cmp other.rank }\npub relay: a -> a\npub items: [a; 2] -> Vec<a>\npub after: () -> Integer\n";
const PUBLIC_DEEP_SAVED: &str = "use host\nstep = { (b, Nothing) x => (b, Just x), (b, Just p) x => (if p <= x { b } else { False }, Just x) }\nis_sorted: Ord a => Vec<a> -> Bool = xs => { (b, _) = xs | fold (True, Nothing) step\n b }\ntype Sorted<T: Ord>: Vec<T> where is_sorted self\nkeep: Ord a => Integer -> Sorted<a> -> Integer = n xs => host.after ()\nmake_guard: Ord a => [a; 2] -> (Integer -> Sorted<a> -> Integer) = sample => host.relay keep<a>\nv0: Integer = 7\nv1 = [v0]\nv2 = [v1]\nv3 = [v2]\nv4 = [v3]\nv5 = [v4]\nv6 = [v5]\nv7 = [v6]\nv8 = [v7]\nv9 = [v8]\nv10 = [v9]\nv11 = [v10]\nv12 = [v11]\nv13 = [v12]\nv14 = [v13]\nv15 = [v14]\nv16 = [v15]\nv17 = [v16]\nv18 = [v17]\nv19 = [v18]\nv20 = [v19]\nv21 = [v20]\nv22 = [v21]\nv23 = [v22]\nv24 = [v23]\nv25 = [v24]\nv26 = [v25]\nv27 = [v26]\nv28 = [v27]\nv29 = [v28]\nv30 = [v29]\nv31 = [v30]\nv32 = [v31]\nv33 = [v32]\nv34 = [v33]\nv35 = [v34]\nv36 = [v35]\nv37 = [v36]\nv38 = [v37]\nv39 = [v38]\nv40 = [v39]\nv41 = [v40]\nv42 = [v41]\nv43 = [v42]\nv44 = [v43]\nv45 = [v44]\nv46 = [v45]\nv47 = [v46]\nv48 = [v47]\nv49 = [v48]\nv50 = [v49]\nv51 = [v50]\nv52 = [v51]\nv53 = [v52]\nv54 = [v53]\nv55 = [v54]\nv56 = [v55]\nv57 = [v56]\nv58 = [v57]\nsample = [host.Box [v58] 1, host.Box [v58] 2]\nmake_guard sample 7\n";
const PUBLIC_DEEP_ACTIVE: &str = "use host\nstep = { (b, Nothing) x => (b, Just x), (b, Just p) x => (if p <= x { b } else { False }, Just x) }\nis_sorted: Ord a => Vec<a> -> Bool = xs => { (b, _) = xs | fold (True, Nothing) step\n b }\ntype Sorted<T: Ord>: Vec<T> where is_sorted self\nkeep: Ord a => Integer -> Sorted<a> -> Integer = n xs => host.after ()\nmake_guard: Ord a => [a; 2] -> (Integer -> Sorted<a> -> Integer) = sample => host.relay keep<a>\nv0: Integer = 7\nv1 = [v0]\nv2 = [v1]\nv3 = [v2]\nv4 = [v3]\nv5 = [v4]\nv6 = [v5]\nv7 = [v6]\nv8 = [v7]\nv9 = [v8]\nv10 = [v9]\nv11 = [v10]\nv12 = [v11]\nv13 = [v12]\nv14 = [v13]\nv15 = [v14]\nv16 = [v15]\nv17 = [v16]\nv18 = [v17]\nv19 = [v18]\nv20 = [v19]\nv21 = [v20]\nv22 = [v21]\nv23 = [v22]\nv24 = [v23]\nv25 = [v24]\nv26 = [v25]\nv27 = [v26]\nv28 = [v27]\nv29 = [v28]\nv30 = [v29]\nv31 = [v30]\nv32 = [v31]\nv33 = [v32]\nv34 = [v33]\nv35 = [v34]\nv36 = [v35]\nv37 = [v36]\nv38 = [v37]\nv39 = [v38]\nv40 = [v39]\nv41 = [v40]\nv42 = [v41]\nv43 = [v42]\nv44 = [v43]\nv45 = [v44]\nv46 = [v45]\nv47 = [v46]\nv48 = [v47]\nv49 = [v48]\nv50 = [v49]\nv51 = [v50]\nv52 = [v51]\nv53 = [v52]\nv54 = [v53]\nv55 = [v54]\nv56 = [v55]\nv57 = [v56]\nv58 = [v57]\nsample = [host.Box [v58] 1, host.Box [v58] 2]\nmake_guard sample 7 (host.items sample)\n";

struct PublicDeepGuard {
    association: std::rc::Weak<[(usize, std::rc::Rc<fipe::value::Meaning>)]>,
    roots: Vec<std::rc::Weak<fipe::value::Meaning>>,
    test: usize,
    test_body: usize,
    keep_body: usize,
}

fn public_deep_type(ty: &fipe::hir::Type, tables: &fipe::hir::Tables) {
    use fipe::hir::Type;
    let Type::Meaning { index, arguments } = ty else {
        panic!("captured root must be nominal Box")
    };
    assert_eq!(tables.namespaces[tables.meanings[*index].namespace], "host");
    assert_eq!(tables.meanings[*index].label, "Box");
    let [inner] = arguments.as_slice() else {
        panic!("Box has exactly one actual argument")
    };
    let mut inner = inner;
    for depth in 0..58 {
        let Type::Array { element, length } = inner else {
            panic!("expected source Array layer {depth}")
        };
        assert!(
            matches!(length.as_ref(), Type::Number(n) if n == &1u64.into())
        );
        inner = element;
    }
    let Type::Meaning { index, arguments } = inner else {
        panic!("Array58 must terminate in nominal Integer")
    };
    assert_eq!(
        tables.namespaces[tables.meanings[*index].namespace],
        "prelude"
    );
    assert_eq!(tables.meanings[*index].label, "Integer");
    assert!(arguments.is_empty());
}

fn public_deep_creator(module: &fipe::ast::Module) -> fipe::token::Span {
    use fipe::ast::{Entry, ExprKind, PatternKind};
    let sites: Vec<_> = module
        .entries
        .iter()
        .filter_map(|entry| {
            let Entry::Line(id) = entry else {
                return None;
            };
            let ExprKind::Bind { pattern, .. } = module.expr(*id).unwrap().kind
            else {
                return None;
            };
            let PatternKind::Name(name) =
                &module.pattern(pattern).unwrap().kind
            else {
                return None;
            };
            (name
                .segments
                .last()
                .is_some_and(|name| name == "make_guard"))
            .then_some(name.span)
        })
        .collect();
    let [site] = sites.as_slice() else {
        panic!("one actual make_guard binding");
    };
    *site
}

fn public_deep_capture(
    machine: &Machine,
    arguments: &[fipe::value::Value],
    source: &str,
    creator_site: fipe::token::Span,
) -> PublicDeepGuard {
    use fipe::{value::Value, vm::Frame};
    let [Value::Function(function)] = arguments else {
        panic!("relay receives actual guarded callable");
    };
    let program = machine.program().unwrap();
    let (test, test_body) = sorted_runtime_test_identity(program, source);
    let tables = program.tables.borrow();
    let keep = &program.bodies[function.body];
    let node = &tables.nodes[keep.node];
    assert_eq!(tables.namespaces[node.namespace], "main");
    assert_eq!(
        source.get(node.span.start..node.span.end),
        Some("n xs => host.after ()")
    );
    assert_eq!(keep.arity, 2);
    assert!(function.filled.is_empty());
    let guards: Vec<_> = function
        .guards
        .iter()
        .filter_map(|guard| {
            fully_applied_partial_test_parameters(&guard.predicate, test)
                .map(|ids| (guard, ids))
        })
        .collect();
    let [(guard, ids)] = guards.as_slice() else {
        panic!("one source-linked Sorted Guard");
    };
    assert_eq!(guard.spot, 1);
    assert_eq!(ids.len(), 1);
    assert_eq!(guard.witnesses.len(), 1);
    let creators: Vec<_> = tables
        .definitions
        .iter()
        .enumerate()
        .filter_map(|(index, definition)| {
            (definition.span == creator_site
                && tables.namespaces[definition.namespace] == "main")
                .then_some(index)
        })
        .collect();
    let [creator] = creators.as_slice() else {
        panic!("exact creator source owns one definition");
    };
    let creator = program.definitions[*creator].unwrap();
    let frames: Vec<_> = machine
        .frames()
        .iter()
        .filter_map(|frame| match frame {
            Frame::Body(frame) if frame.body == creator => Some(frame),
            _ => None,
        })
        .collect();
    let [frame] = frames.as_slice() else {
        panic!("actual creator frame at relay");
    };
    assert_eq!(program.bodies[creator].hidden.len(), frame.meanings.len());
    let mut roots = Vec::new();
    for id in ids {
        let position = program.bodies[creator]
            .hidden
            .iter()
            .position(|known| known == id)
            .unwrap();
        public_deep_type(&frame.meanings[position], &tables);
        let captured: Vec<_> = guard
            .witnesses
            .iter()
            .filter(|(known, _)| known == id)
            .collect();
        let [(_, meaning)] = captured.as_slice() else {
            panic!("exact demanded creator association");
        };
        public_deep_type(meaning.as_type(), &tables);
        roots.push(std::rc::Rc::downgrade(meaning));
    }
    PublicDeepGuard {
        association: std::rc::Rc::downgrade(&guard.witnesses),
        roots,
        test,
        test_body,
        keep_body: function.body,
    }
}

fn public_deep_test_started(
    machine: &Machine,
    observed: &PublicDeepGuard,
) -> bool {
    use fipe::vm::Frame;
    let Some(Frame::Body(frame)) = machine.frames().last() else {
        return false;
    };
    if frame.body != observed.test_body {
        return false;
    }
    let program = machine.program().unwrap();
    assert_eq!(program.tests[observed.test], Some(frame.body));
    assert_eq!(program.bodies[frame.body].hidden.len(), 1);
    assert_eq!(frame.meanings.len(), 1);
    public_deep_type(&frame.meanings[0], &program.tables.borrow());
    assert!(observed.association.strong_count() > 0);
    assert!(observed.roots.iter().all(|root| root.strong_count() > 0));
    true
}

fn public_deep_dead(observed: &PublicDeepGuard) {
    assert!(
        observed.association.upgrade().is_none(),
        "captured association retained"
    );
    for root in &observed.roots {
        assert!(root.upgrade().is_none(), "captured root retained");
    }
}

fn public_deep_saved(value: &fipe::value::Value, observed: &PublicDeepGuard) {
    use fipe::value::Value;
    let Value::Function(function) = value else {
        panic!("saved actual partial");
    };
    assert_eq!(function.body, observed.keep_body);
    assert_eq!(function.filled, [Value::Int(7)]);
    let guards: Vec<_> = function
        .guards
        .iter()
        .filter(|guard| {
            fully_applied_partial_test_parameters(
                &guard.predicate,
                observed.test,
            )
            .is_some()
        })
        .collect();
    let [guard] = guards.as_slice() else {
        panic!("saved semantic Sorted Guard");
    };
    assert_eq!(guard.spot, 1);
    assert!(std::ptr::eq(
        std::rc::Rc::as_ptr(&guard.witnesses),
        observed.association.as_ptr()
    ));
}

fn public_deep_finish_saved(
    value: fipe::value::Value,
    observed: &PublicDeepGuard,
    callbacks: &[String],
) {
    assert_eq!(callbacks, ["relay"]);
    public_deep_saved(&value, observed);
    assert_eq!(
        observed.association.strong_count(),
        1,
        "only returned Guard owns association"
    );
    for root in &observed.roots {
        assert_eq!(
            root.strong_count(),
            1,
            "only association owns demanded root"
        );
    }
    eprintln!("PUBLIC_DEEP FINAL_OWNER_READY DROP_BEGIN");
    drop(value);
    public_deep_dead(observed);
    eprintln!("PUBLIC_DEEP DROP_END");
}

fn public_deep_setup(
    source: &str,
) -> (
    fipe::ast::Module,
    Declarations,
    fipe::hir::Unit,
    fipe::mir::Program,
) {
    let mut declarations = Declarations::new();
    declarations.module("host", PUBLIC_DEEP_HOST).unwrap();
    let module = parse(lex(source)).unwrap();
    let unit = check::check(&module, &declarations, &[], check::Options::default()).unwrap_or_else(|errors| {
        for error in &errors {
            match error {
                check::Error::Type(error) => eprintln!("PUBLIC_DEEP CHECK_ERROR span={:?} TypeDepth={} reason_variant={:?}", error.span, matches!(error.reason, fipe::infer::Reason::TypeDepth), std::mem::discriminant(&error.reason)),
                other => eprintln!("PUBLIC_DEEP CHECK_ERROR variant={:?}", std::mem::discriminant(other)),
            }
        }
        panic!("public58 admission failed; preserve fixture, do not shorten")
    });
    let program = check::program(&unit);
    eprintln!("PUBLIC_DEEP CHECKED");
    (module, declarations, unit, program)
}

fn public_deep_reply(
    machine: &Machine,
    request: fipe::embed::Request,
    source: &str,
    creator_site: fipe::token::Span,
    observed: &mut Option<PublicDeepGuard>,
    callbacks: &mut Vec<String>,
    test_seen: bool,
) -> fipe::value::Value {
    use fipe::{embed::Request, value::Value};
    let Request::Call {
        declaration,
        arguments,
        environment,
    } = request
    else {
        panic!("only declared callback");
    };
    assert!(environment.is_empty());
    let (namespace, label) = {
        let tables = machine.program().unwrap().tables.borrow();
        let declaration = &tables.declarations[declaration];
        (
            tables.namespaces[declaration.namespace].clone(),
            declaration.label.clone(),
        )
    };
    assert_eq!(namespace, "host");
    callbacks.push(label.clone());
    match label.as_str() {
        "relay" => {
            assert_eq!(callbacks, &["relay"]);
            assert!(observed.is_none());
            *observed = Some(public_deep_capture(
                machine,
                &arguments,
                source,
                creator_site,
            ));
            eprintln!("PUBLIC_DEEP CAPTURED");
            arguments.into_iter().next().unwrap()
        }
        "items" => {
            assert_eq!(callbacks, &["relay", "items"]);
            let [Value::Seq(sample)] = arguments.as_slice() else {
                panic!("actual source Array sample");
            };
            assert_eq!(sample.len(), 2);
            for (rank, value) in sample.iter().enumerate() {
                let Value::Record(record) = value else {
                    panic!("actual Box sample record");
                };
                let tables = machine.program().unwrap().tables.borrow();
                assert_eq!(tables.meanings[record.meaning].label, "Box");
                assert_eq!(
                    tables.namespaces
                        [tables.meanings[record.meaning].namespace],
                    "host"
                );
                assert_eq!(
                    record.fields[1],
                    Value::Int(i64::try_from(rank + 1).unwrap())
                );
            }
            arguments.into_iter().next().unwrap()
        }
        "after" => {
            assert!(test_seen, "actual semantic Test must execute");
            assert_eq!(callbacks, &["relay", "items", "after"]);
            assert_eq!(arguments, [Value::Unit]);
            Value::Int(7)
        }
        _ => panic!("unexpected public deep effect"),
    }
}

fn public_deep_run(mode: &'static str) {
    use fipe::{embed::Reply, value::Value, vm::Stop};
    let source = if mode == "saved" {
        PUBLIC_DEEP_SAVED
    } else {
        PUBLIC_DEEP_ACTIVE
    };
    let (module, declarations, unit, program) = public_deep_setup(source);
    let creator_site = public_deep_creator(&module);
    let mut machine = Machine::new(None);
    machine.begin(&program);
    let mut observed = None;
    let mut callbacks = Vec::new();
    let mut test_seen = false;
    for _ in 0..100_000 {
        let stop = machine.next_stop();
        if matches!(stop, Stop::Before(_)) {
            if let Some(guard) = &observed {
                if public_deep_test_started(&machine, guard) {
                    test_seen = true;
                    if mode == "abandon" {
                        eprintln!("PUBLIC_DEEP TEST_STARTED DROP_BEGIN");
                        drop(stop);
                        assert_eq!(callbacks, ["relay", "items"]);
                        let charged = machine.charged();
                        assert!(machine.abandon());
                        assert!(machine.frames().is_empty());
                        assert_eq!(machine.charged(), charged);
                        public_deep_dead(guard);
                        assert!(!machine.abandon());
                        eprintln!("PUBLIC_DEEP DROP_END");
                        return;
                    }
                }
            }
        }
        match stop {
            Stop::Before(_) | Stop::After(..) => {}
            Stop::Request(request) => {
                let reply = public_deep_reply(
                    &machine,
                    request,
                    source,
                    creator_site,
                    &mut observed,
                    &mut callbacks,
                    test_seen,
                );
                machine.answer(Reply::Value(Ok(reply)));
            }
            Stop::Done(result) => {
                let value = result.unwrap_or_else(|fault| panic!("public deep runtime fault namespace={} span={:?} reason_variant={:?}", fault.namespace, fault.span, std::mem::discriminant(&fault.reason)));
                let observed = observed.unwrap();
                if mode == "saved" {
                    assert!(!test_seen);
                    public_deep_saved(&value, &observed);
                    drop(machine);
                    drop(program);
                    drop(unit);
                    drop(module);
                    drop(declarations);
                    public_deep_finish_saved(value, &observed, &callbacks);
                } else {
                    assert_eq!(mode, "finish");
                    assert!(test_seen);
                    assert_eq!(value, Value::Int(7));
                    assert_eq!(callbacks, ["relay", "items", "after"]);
                    drop(value);
                    assert!(!machine.abandon());
                    public_deep_dead(&observed);
                    eprintln!("PUBLIC_DEEP HEALTHY_DROP_END");
                }
                return;
            }
        }
    }
    panic!("bounded public deep driver did not terminate");
}

fn public_deep_probe(mode: &'static str, selector: &'static str) {
    const CHILD: &str = "FIPE_PUBLIC_PREDICATE_DEEP_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let mut passed = true;
        for stack in ["normal", "small"] {
            let mut child =
                std::process::Command::new(std::env::current_exe().unwrap())
                    .args([
                        "--exact",
                        selector,
                        "--nocapture",
                        "--test-threads=1",
                    ])
                    .env(CHILD, stack)
                    .stdout(std::process::Stdio::piped())
                    .spawn()
                    .unwrap();
            // Read while polling: a child blocked on a full pipe would time out.
            let mut pipe = child.stdout.take().unwrap();
            let reader = std::thread::spawn(move || {
                let mut stdout = Vec::new();
                std::io::Read::read_to_end(&mut pipe, &mut stdout).unwrap();
                stdout
            });
            // Only ends a child that does not end.
            let deadline =
                std::time::Instant::now() + std::time::Duration::from_secs(60);
            let (status, timed_out) = loop {
                if let Some(status) = child.try_wait().unwrap() {
                    break (status, false);
                }
                if std::time::Instant::now() >= deadline {
                    let killed = child.kill();
                    let status = child.wait().unwrap();
                    eprintln!(
                        "PUBLIC_DEEP child deadline reached; kill={killed:?}"
                    );
                    break (status, true);
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            };
            let stdout = reader.join().unwrap();
            eprintln!("PUBLIC_DEEP mode={mode} stack={stack} status={status} timed_out={timed_out}");
            passed &= !timed_out && status.success();
            if status.success() {
                // A selector that matches nothing runs zero tests and exits 0.
                let stdout = String::from_utf8_lossy(&stdout);
                assert!(
                    stdout.lines().any(|line| line == "running 1 test")
                        && stdout.lines().any(|line| {
                            line.starts_with("test result: ok. 1 passed;")
                        }),
                    "child did not run exactly one test; its stdout:\n{stdout}"
                );
            }
        }
        assert!(passed, "public58 child failure; preserve reached phase");
        return;
    }
    let stack = if std::env::var(CHILD).unwrap() == "normal" {
        8 * 1024 * 1024
    } else {
        512 * 1024
    };
    std::thread::Builder::new()
        .stack_size(stack)
        .spawn(move || public_deep_run(mode))
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn public_deep_guard_saved_partial_is_the_last_captured_root_owner() {
    public_deep_probe("saved", "entries::public_deep::public_deep_guard_saved_partial_is_the_last_captured_root_owner");
}
#[test]
fn public_deep_active_predicate_abandon_releases_machine_owned_roots() {
    public_deep_probe("abandon", "entries::public_deep::public_deep_active_predicate_abandon_releases_machine_owned_roots");
}
#[test]
fn public_deep_healthy_predicate_finish_releases_machine_owned_roots() {
    public_deep_probe("finish", "entries::public_deep::public_deep_healthy_predicate_finish_releases_machine_owned_roots");
}
