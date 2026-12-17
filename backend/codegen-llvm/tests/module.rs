//! The IR module of a program: its functions and data, and an object
//! `clang` compiles from it. Equivalence with the VM is the native
//! backend's suite, run with `FIPE_BACKEND=llvm` (README §Checks).
use fipe_check::check;
use fipe_lex::lex::lex;
use fipe_mir::mir;
use fipe_native::codec::NativeInput;
use fipe_parse::parse::parse;
use fipe_semantic::decl::Declarations;
use std::{fs, path::Path};

fn program(source: &str) -> mir::Program {
    let module = parse(lex(source)).unwrap();
    let unit = check::check(
        &module,
        &Declarations::new(),
        &[],
        check::Options::default(),
    )
    .unwrap();
    check::program(&unit)
}

#[test]
fn a_module_defines_each_body_the_main_and_the_unit() {
    let program = program("double = n => n * 2\ndouble 21\n");
    let ir = program
        .with_native_transport(|p| fipe_codegen_llvm::module(p, b"unit"))
        .unwrap();
    for index in 0..program.bodies.len() {
        assert!(ir.contains(&format!("define internal i32 @body_{index}(")));
    }
    assert!(ir.contains("define i32 @fipe_main(ptr %out)"));
    assert!(ir.contains(&format!(
        "@fipe_bodies = constant [{} x ptr]",
        program.bodies.len()
    )));
    assert!(ir.contains("[4 x i8] c\"\\75\\6E\\69\\74\""), "{ir}");
}

#[test]
fn clang_compiles_the_module_to_an_object() {
    let program = program("xs = [1, 2, 3]\nxs | map (n => n + 1) | sum\n");
    let ir = program
        .with_native_transport(|p| fipe_codegen_llvm::module(p, b""))
        .unwrap();
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("module");
    std::fs::create_dir_all(&dir).unwrap();
    let object = dir.join("sum.o");
    fipe_codegen_llvm::compile(&ir, &object).unwrap();
    let bytes = std::fs::read(&object).unwrap();
    assert_eq!(&bytes[..4], b"\x7fELF");
    assert!(!dir.join("sum.ll").exists(), "the IR file is removed");
}

#[test]
fn compile_keeps_the_neighbouring_ir_and_accepts_an_object_named_like_ll() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("LLVM output {}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let ir = "define i32 @answer() { ret i32 42 }\n";
    let object = dir.join("like.o");
    let neighbour = dir.join("like.ll");
    fs::write(&neighbour, b"keep this IR").unwrap();
    let refused = fipe_codegen_llvm::compile("other text", &object);
    assert!(matches!(refused, Err(fipe_codegen_llvm::Error::Failed(_))));
    assert_eq!(fs::read(&neighbour).unwrap(), b"keep this IR");
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);

    fipe_codegen_llvm::compile(ir, &object).unwrap();
    let bytes = fs::read(&object).unwrap();
    assert!(bytes.starts_with(b"\x7fELF"));
    fipe_codegen_llvm::compile(ir, &object).unwrap();
    assert_eq!(fs::read(&object).unwrap(), bytes);
    assert_eq!(fs::read(&neighbour).unwrap(), b"keep this IR");
    fipe_codegen_llvm::compile(ir, &neighbour).unwrap();
    assert_eq!(fs::read(&neighbour).unwrap(), bytes);
    assert_eq!(fs::read(&object).unwrap(), bytes);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn resource_program_module_refuses_private_unused_declarations() {
    let mut declarations = Declarations::new();
    declarations
        .module("private", "type resource Table")
        .unwrap();
    let main = parse(lex("1")).unwrap();
    let checked =
        check::check(&main, &declarations, &[], check::Options::default())
            .unwrap();
    let program = check::program(&checked);
    assert!(program.tables.borrow().has_resources);
    assert!(program
        .tables
        .borrow()
        .meanings
        .iter()
        .all(|meaning| !meaning.resource));
    assert_eq!(
        program
            .with_native_transport(|p| fipe_codegen_llvm::module(p, b""))
            .unwrap_err(),
        "error[NAT009] native.raw-resources: raw native input cannot use resource declarations"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn compile_keeps_the_requested_name_and_records_the_ir_file_name() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("LLVM names {}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let ir = "define i32 @answer() { ret i32 42 }\n";
    let long = "n".repeat(252);
    for (name, recorded) in [
        ("..answer".to_owned(), "..ll".to_owned()),
        ("...answer".into(), "...ll".into()),
        (long.clone(), format!("{long}.ll")),
        ("n".repeat(253), "x.ll".into()),
        ("n".repeat(255), "x.ll".into()),
    ] {
        let object = dir.join(name);
        let neighbour = dir.join(&recorded);
        fs::write(&neighbour, b"keep").unwrap();
        fipe_codegen_llvm::compile(ir, &object).unwrap();
        let bytes = fs::read(&object).unwrap();
        assert!(bytes.starts_with(b"\x7fELF"));
        assert!(bytes
            .split(|&byte| byte == 0)
            .any(|s| s == recorded.as_bytes()));
        fipe_codegen_llvm::compile(ir, &object).unwrap();
        assert_eq!(fs::read(&object).unwrap(), bytes);
        assert_eq!(fs::read(&neighbour).unwrap(), b"keep");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
        fs::remove_file(object).unwrap();
        fs::remove_file(neighbour).unwrap();
    }
    fs::remove_dir(dir).unwrap();
}

#[test]
fn llvm_diagnostics_keep_the_system_and_compiler_details() {
    use fipe_codegen_llvm::Error;

    let detail = "one é\ttwo\nthree\r\n";
    let path = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("absent-{}/main.o", std::process::id()));
    let error = fipe_codegen_llvm::compile("", &path).unwrap_err();
    assert!(matches!(error, Error::Write(_)));
    assert_eq!(error.entry().id, "NAT023");
    for (error, entry) in [
        (Error::Write(std::io::Error::other(detail)), "NAT023"),
        (Error::Spawn(std::io::Error::other(detail)), "NAT024"),
    ] {
        assert_eq!(error.entry().id, entry);
        assert_eq!(error.kind(), fipe_mir::Kind::Io);
        let line = error.diagnostic().to_string();
        assert!(line.ends_with("one é\\ttwo\\nthree\\r\\n"), "{line}");
        let (Error::Write(kept) | Error::Spawn(kept)) = error else {
            unreachable!()
        };
        assert_eq!(kept.to_string(), detail);
    }
    let error = Error::Failed(detail.into());
    assert_eq!(
        error.diagnostic().to_string(),
        "error[NAT025] native.clang-status: clang failed: one é\\ttwo\\nthree\\r\\n"
    );
    let Error::Failed(kept) = error else {
        unreachable!()
    };
    assert_eq!(kept, detail);
    let empty = Error::Failed(String::new());
    assert_eq!(empty.entry().id, "NAT025");
    assert!(empty.to_string().contains("without a message"));
}
