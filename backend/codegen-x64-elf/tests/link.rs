//! Objects linked against the runtime with `cc` and run.
use fipe_codegen_x64_elf::{
    elf::{self, Object, Relocation, RelocationKind, Section, Symbol},
    link,
    x64::{self, Cond, Function, Inst, Label, Reg},
};
use std::process::Command;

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

#[test]
fn linker_errors_keep_the_original_detail_and_show_a_single_line() {
    let detail = "Sam's \"tool\"\\name é\tpart\nnext line\r\n";
    let error = link::Error::Spawn(std::io::Error::other(detail));
    assert_eq!(error.kind(), fipe_mir::Kind::Io);
    assert_eq!(
        error.diagnostic().to_string(),
        "error[NAT019] native.cc-invoke: cannot run cc or collect its result: Sam's \"tool\"\\name é\\tpart\\nnext line\\r\\n"
    );
    let link::Error::Spawn(kept) = error else {
        unreachable!()
    };
    assert_eq!(kept.to_string(), detail);
    let error = link::Error::Failed(detail.into());
    assert_eq!(
        error.diagnostic().to_string(),
        "error[NAT020] native.cc-status: cc failed: Sam's \"tool\"\\name é\\tpart\\nnext line\\r\\n"
    );
    let link::Error::Failed(kept) = error else {
        unreachable!()
    };
    assert_eq!(kept, detail);
    let empty = link::Error::Failed(String::new());
    assert_eq!(empty.entry().id, "NAT020");
    assert!(empty.to_string().contains("without a message"));
}

#[test]
fn duplicate_symbol_diagnostic_keeps_the_name() {
    let name = "sum é\nnext\tpart";
    let symbol = Symbol {
        name: name.into(),
        section: Section::Text,
        offset: 0,
        size: 0,
        global: false,
    };
    let object = Object {
        symbols: vec![symbol; 2],
        ..Object::default()
    };
    let error = elf::write(&object).unwrap_err();
    assert_eq!(error, elf::Error::Duplicate(name.into()));
    assert_eq!(error.kind(), fipe_mir::Kind::Name);
    assert_eq!(
        error.diagnostic().to_string(),
        "error[NAT018] native.duplicate-symbol: symbol sum é\\nnext\\tpart defined twice"
    );
}
