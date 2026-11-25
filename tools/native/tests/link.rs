//! Objects linked against the runtime with `cc` and run.
use fipe_native::{
    codec::{self, Recorded, Unit},
    elf::{self, Object, Relocation, RelocationKind, Section, Symbol},
    link, lower,
    x64::{self, Cond, Function, Inst, Label, Reg},
};
use std::{path::Path, process::Command};

mod common;

#[test]
fn an_object_holding_only_fipe_main_and_an_empty_unit_links_and_exits_zero() {
    let dir = common::scratch("only_main");
    let source = dir.join("main.s");
    // The runtime names `fipe_bodies`, which an empty unit leaves empty.
    std::fs::write(
        &source,
        ".intel_syntax noprefix\n.globl fipe_main\nfipe_main:\n\
         xor eax, eax\nret\n.section .rodata\n.globl fipe_unit\n\
         fipe_unit: .quad 0\n.globl fipe_bodies\nfipe_bodies:\n\
         .section .note.GNU-stack,\"\",@progbits\n",
    )
    .unwrap();
    let object = dir.join("main.o");
    let status = Command::new("as")
        .arg("-o")
        .arg(&object)
        .arg(&source)
        .status()
        .unwrap();
    assert!(status.success());
    let program = dir.join("main");
    link::link(&object, common::runtime(), &program).unwrap();
    assert_eq!(common::run(&program), 0);
}

/// `fipe_main` in the backend's frame: a slot at `[rbp-16]` that
/// `rt_unit` fills, its status the program's.
fn unit_main() -> Vec<Function> {
    let (fault, done) = (Label(0), Label(1));
    vec![Function {
        name: "fipe_main".into(),
        global: true,
        body: vec![
            Inst::Push(Reg::Rbp),
            Inst::Mov(Reg::Rbp, Reg::Rsp),
            // One slot, which keeps rsp 16-byte aligned at the call.
            Inst::SubRsp(16),
            Inst::Lea(Reg::Rdi, -16),
            Inst::Call("rt_unit".into()),
            Inst::TestEax,
            Inst::Jcc(Cond::Ne, fault),
            Inst::MovImm(Reg::Rax, 0),
            Inst::Jmp(done),
            Inst::Bind(fault),
            Inst::MovImm(Reg::Rax, 1),
            Inst::Bind(done),
            Inst::Mov(Reg::Rsp, Reg::Rbp),
            Inst::Pop(Reg::Rbp),
            Inst::Ret,
        ],
    }]
}

#[test]
fn a_hand_built_object_calling_rt_unit_links_and_exits_zero() {
    let functions = unit_main();
    common::golden("unit", &x64::listing(&functions));
    let text = x64::assemble(&functions).unwrap();
    let mut symbols = text.symbols;
    // An empty unit: an object with no Fipe source runs `fipe_main`
    // alone.
    symbols.push(Symbol {
        name: "fipe_unit".into(),
        section: Section::Rodata,
        offset: 0,
        size: 8,
        global: true,
    });
    symbols.push(Symbol {
        name: "fipe_source".into(),
        section: Section::Rodata,
        offset: 8,
        size: 5,
        global: false,
    });
    symbols.push(Symbol {
        name: "fipe_bodies".into(),
        section: Section::DataRelRo,
        offset: 0,
        size: 8,
        global: true,
    });
    let object = Object {
        text: text.bytes,
        text_relocations: text.relocations,
        rodata: b"\0\0\0\0\0\0\0\0unit\0".to_vec(),
        data: vec![0; 8],
        data_relocations: vec![Relocation {
            offset: 0,
            symbol: "fipe_main".into(),
            kind: RelocationKind::Absolute,
            addend: 0,
        }],
        symbols,
    };
    let dir = common::scratch("unit");
    let path = dir.join("unit.o");
    std::fs::write(&path, elf::write(&object).unwrap()).unwrap();

    let readelf = Command::new("readelf")
        .args(["-a", "-W"])
        .arg(&path)
        .output()
        .unwrap();
    let report = String::from_utf8(readelf.stdout).unwrap();
    assert!(readelf.status.success());
    assert_eq!(String::from_utf8_lossy(&readelf.stderr), "");
    assert!(!report.to_lowercase().contains("warning"), "{report}");
    for expected in [
        "R_X86_64_PLT32         0000000000000000 rt_unit - 4",
        "R_X86_64_64            0000000000000000 fipe_main + 0",
        "FUNC    GLOBAL DEFAULT    1 fipe_main",
        "OBJECT  LOCAL  DEFAULT    2 fipe_source",
        "OBJECT  GLOBAL DEFAULT    2 fipe_unit",
        "OBJECT  GLOBAL DEFAULT    3 fipe_bodies",
        "NOTYPE  GLOBAL DEFAULT  UND rt_unit",
    ] {
        assert!(report.contains(expected), "{expected} in\n{report}");
    }

    let program = dir.join("unit");
    link::link(&path, common::runtime(), &program).unwrap();
    assert_eq!(common::run(&program), 0);
}

#[test]
fn two_symbols_of_one_name_are_refused() {
    let symbol = Symbol {
        name: "twice".into(),
        section: Section::Rodata,
        offset: 0,
        size: 0,
        global: false,
    };
    let object = Object {
        symbols: vec![symbol.clone(), symbol],
        ..Object::default()
    };
    assert_eq!(
        elf::write(&object),
        Err(elf::Error::Duplicate("twice".into()))
    );
}

/// The bytes `fipe-native build` carries for a unit: its encoding and
/// the cache entries of its check.
fn carried(
    main: &str,
    host: Vec<(String, String)>,
    files: Vec<(String, String)>,
) -> Vec<u8> {
    let recorded = Recorded::default();
    let (unit, _) = Unit::new_cached(main, host, files, &recorded).unwrap();
    let legacy = codec::SourceProfile::Legacy;
    codec::embedded(&unit.encode(), legacy, recorded)
}

#[test]
fn the_cli_builds_an_object_and_an_executable_of_a_file() {
    let dir = common::scratch("cli");
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let host = fixtures.join("../../../tests/fixtures/host");
    let source = fixtures.join("fixtures/first.fipe");
    let cli = |output: &Path, more: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_fipe-native"))
            .arg("build")
            .arg(&source)
            .arg("-o")
            .arg(output)
            .arg("--host")
            .arg(&host)
            .args(more)
            .output()
            .unwrap()
    };
    // `--object` writes the object the library makes of the same unit.
    let object = dir.join("first.o");
    assert!(cli(&object, &["--object"]).status.success());
    let main = std::fs::read_to_string(&source).unwrap();
    let declarations = fipe_native::host_declarations(&host).unwrap();
    let (_, program) = Unit::new(&main, declarations.clone(), vec![]).unwrap();
    let expected =
        lower::object(&program, &carried(&main, declarations, vec![])).unwrap();
    assert_eq!(
        std::fs::read(&object).unwrap(),
        elf::write(&expected).unwrap()
    );
    // `--module` carries a file module the source may `use`.
    let examples = fixtures.join("../../../Documentation/examples");
    let geometry = examples.join("geometry.fipe");
    let modules = dir.join("modules.o");
    let built = Command::new(env!("CARGO_BIN_EXE_fipe-native"))
        .arg("build")
        .arg(examples.join("05-modules.fipe"))
        .args(["-o", modules.to_str().unwrap(), "--object", "--host"])
        .arg(&host)
        .arg("--module")
        .arg(&geometry)
        .output()
        .unwrap();
    assert!(built.status.success(), "{built:?}");
    let main =
        std::fs::read_to_string(examples.join("05-modules.fipe")).unwrap();
    let declarations = fipe_native::host_declarations(&host).unwrap();
    let files = vec![(
        String::from("geometry"),
        std::fs::read_to_string(&geometry).unwrap(),
    )];
    let (_, program) =
        Unit::new(&main, declarations.clone(), files.clone()).unwrap();
    let carried = carried(&main, declarations, files);
    let expected = lower::object(&program, &carried).unwrap();
    assert_eq!(
        std::fs::read(&modules).unwrap(),
        elf::write(&expected).unwrap()
    );
    // Linked and run with no host pipe, the std host admits the run
    // first, as `fipe run` does: the conformance host's constant is no
    // member it implements, so the run is refused before any output.
    let executable = dir.join("first");
    let runtime = common::runtime().to_str().unwrap();
    let built = cli(&executable, &["--runtime", runtime]);
    assert!(built.status.success(), "{built:?}");
    let run = Command::new(&executable).output().unwrap();
    assert_eq!(run.status.code(), Some(2));
    assert_eq!(String::from_utf8_lossy(&run.stdout), "");
    assert_eq!(
        String::from_utf8_lossy(&run.stderr),
        format!(
            "the run is not admitted for {}: the std host does not \
             implement this member\n",
            executable.display()
        )
    );
    // A request it cannot read is refused with the usage.
    let refused = Command::new(env!("CARGO_BIN_EXE_fipe-native"))
        .arg("run")
        .output()
        .unwrap();
    assert_eq!(refused.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&refused.stderr).contains("usage"));
}

#[test]
fn resource_cli_refuses_before_overwriting_an_object() {
    let dir = common::scratch("resource_refusal");
    let source = dir.join("main.fipe");
    let host = dir.join("host");
    let output = dir.join("sentinel.o");
    std::fs::create_dir(&host).unwrap();
    // A resource behind a callable is an open position; a closed one
    // (`get: () -> Table`) is carried and builds.
    std::fs::write(&source, "use private\nprivate.later ()").unwrap();
    std::fs::write(
        host.join("private.fipe"),
        "pub type resource Table\npub later: () -> ((() -> Table) * Integer)",
    )
    .unwrap();
    std::fs::write(&output, b"preserved").unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_fipe-native"))
        .arg("build")
        .arg(&source)
        .arg("--object")
        .arg("--host")
        .arg(&host)
        .arg("-o")
        .arg(&output)
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&result.stderr).contains(
        "native execution cannot carry this program's values at main bytes"
    ));
    assert_eq!(std::fs::read(&output).unwrap(), b"preserved");
}

#[test]
fn same_named_scratch_directories_preserve_other_callers() {
    let first = common::scratch("shared-scratch-proof");
    let sentinel = first.join("sentinel");
    std::fs::write(&sentinel, b"first caller").unwrap();
    let second = common::scratch("shared-scratch-proof");
    assert_ne!(first, second);
    assert_eq!(std::fs::read(&sentinel).unwrap(), b"first caller");
    let left = std::thread::spawn(|| common::scratch("shared-scratch-proof"));
    let right = std::thread::spawn(|| common::scratch("shared-scratch-proof"));
    let left = left.join().unwrap();
    let right = right.join().unwrap();
    let paths = [&first, &second, &left, &right];
    for (index, path) in paths.iter().enumerate() {
        assert_eq!(
            path.parent().unwrap(),
            std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        );
        assert!(path.is_dir());
        for other in &paths[index + 1..] {
            assert_ne!(path, other);
        }
    }
    assert_eq!(std::fs::read(sentinel).unwrap(), b"first caller");
}
