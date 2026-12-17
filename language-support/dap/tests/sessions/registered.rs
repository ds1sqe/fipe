//! Sources supplied by the Rust caller.
use fipe_admit::admit::{Executable, Limits, ProducerLimits};
use fipe_check::check::Options;
use fipe_dap::{
    debuggee::{Debuggee, Phase},
    lines::Files,
    protocol::Outgoing,
    run::Host,
};
use fipe_host::{Host as StdHost, Policy};
use fipe_semantic::resolve::Origin;
use serde_json::json;
use std::path::Path;

fn program(entry: &str, modules: Vec<(String, String)>) -> Executable {
    Executable::check_script(
        entry,
        "owner",
        modules,
        &fipe_host::declarations(),
        Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap()
    .into_executable()
    .unwrap()
}

fn launch(code: &Executable, files: Files) -> Debuggee {
    let host = Host::Live(
        Box::new(StdHost::new(Policy::none())),
        fipe_host::checked_declarations(),
    );
    Debuggee::new(code, files, host, None, None).unwrap()
}

#[test]
fn registering_the_entry_again_keeps_its_pipe_and_line_together() {
    let text = "# Here\nxs = [3, 1, 2]\nys = xs | sort\n(1).div 0\n";
    let code = program(text, vec![]);
    let path = Path::new("owner.fipe");
    let earlier = Path::new("earlier.fipe");
    for (prior, old) in [
        (path, text),
        (path, "n = 1"),
        (earlier, text),
        (earlier, "n = 1"),
    ] {
        let mut files = Files::default();
        files.push_origin(Origin::This, Some(prior.into()), old.into());
        files.push_origin(Origin::This, Some(path.into()), text.into());
        assert_eq!(files.source(&Origin::This), Some(("main", text)));
        assert_eq!(files.get("main").unwrap().path.as_deref(), Some(path));
        assert_eq!(files.position("main", text.find('|').unwrap()), (3, 9));
        assert_eq!(files.named(earlier), None);
        let mut run = launch(&code, files);
        assert!(run.locations(earlier, 1, 4).is_empty());
        let absent = run.set_breakpoints(earlier, &[json!({"line":4})]);
        assert_eq!(
            absent,
            [json!({"verified":false,
            "message":"error[CLI102] cli.dap.break-source: not a source of this program"})]
        );
        assert_eq!(run.locations(path, 1, 4), [json!({"line":3,"column":9})]);
        let points = run.set_breakpoints(
            path,
            &[json!({"line":3,"column":9}), json!({"line":4})],
        );
        assert_eq!(
            points,
            [
                json!({"verified":true,"line":3,"column":9,"id":1}),
                json!({"verified":true,"line":4,"id":2})
            ]
        );
        run.start(false);
        for line in [3, 4] {
            run.advance(100_000, &mut Outgoing::default());
            assert!(matches!(run.phase, Phase::Stopped));
            let frame = &run.stack()[0];
            assert_eq!(frame["line"], line);
            assert_eq!(frame["source"]["path"], json!(path));
            run.resume("continue").unwrap();
        }
        run.advance(100_000, &mut Outgoing::default());
        assert!(matches!(run.phase, Phase::Faulted(_)));
        let frame = &run.stack()[0];
        assert_eq!(frame["source"]["path"], json!(path));
        assert_eq!(frame["line"], 4);
        assert_eq!(frame["column"], 1);
    }
}

#[test]
fn a_plain_source_named_main_stays_separate_from_a_replaced_origin() {
    let entry = "use main as data\n\n\ndata.twice 3\n";
    let imported = "\n\npub twice: Integer -> Integer = n => {\n    stored = n + 1\n    stored * 2\n}\n";
    let code = program(entry, vec![("main".into(), imported.into())]);
    let owner = Path::new("owner.fipe");
    let file = Path::new("main.fipe");
    for (origin, path, text, plain, other) in [
        (Origin::This, owner, entry, file, imported),
        (Origin::File("main".into()), file, imported, owner, entry),
    ] {
        for plain_first in [true, false] {
            let mut files = Files::default();
            if plain_first {
                files.push("main", Some(plain.into()), other.into());
            }
            files.push_origin(
                origin.clone(),
                Some("earlier.fipe".into()),
                "n = 1".into(),
            );
            files.push_origin(origin.clone(), Some(path.into()), text.into());
            if !plain_first {
                files.push("main", Some(plain.into()), other.into());
            }
            let mut run = launch(&code, files);
            for (source, line) in [(file, 5), (owner, 4)] {
                let points =
                    run.set_breakpoints(source, &[json!({"line":line})]);
                assert_eq!(points[0]["verified"], true);
            }
            run.start(false);
            run.advance(1000, &mut Outgoing::default());
            assert_eq!(run.stack()[0]["source"]["path"], json!(owner));
            run.resume("continue").unwrap();
            run.advance(1000, &mut Outgoing::default());
            let stack = run.stack();
            assert_eq!(stack[0]["source"]["path"], json!(file));
            assert_eq!(stack[0]["line"], 5);
            assert_eq!(stack[1]["source"]["path"], json!(owner));
            assert_eq!(run.evaluate("stored", 0).unwrap()["result"], "4");
        }
    }
}
