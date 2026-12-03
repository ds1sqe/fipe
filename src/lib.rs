#![no_std]
#![forbid(unsafe_code)]
#![doc = include_str!("../README.md")]

extern crate alloc;

pub mod admission;
pub mod analysis;
pub use fipe_ast::ast;
pub use fipe_base::artifact;
mod capture;
pub mod check;
use fipe_base::{codec, meter};
pub use fipe_compile::compile;
pub mod decl;
pub use fipe_ast::documentation;
pub use fipe_embed::embed;
pub mod format;
mod frame;
/// Checked, indexed input to a backend. Names here are display labels;
/// every executable reference is a table index or a value slot.
///
/// # Examples
///
/// A checked unit indexes its literal.
///
/// ```
/// use fipe::{check, decl::Declarations, hir, lex::lex, parse::parse};
///
/// let module = parse(lex("1")).unwrap();
/// let unit: hir::Unit = check::check(
///     &module,
///     &Declarations::new(),
///     &[],
///     check::Options::default(),
/// ).unwrap();
/// let root = &unit.tables().nodes[unit.main[0]];
/// assert!(matches!(root.kind, hir::Kind::Literal { .. }));
/// ```
///
/// A checked program carries its host contracts.
///
/// ```
/// use fipe::{check, decl::Declarations, lex::lex, parse::parse};
///
/// let mut declarations = Declarations::new();
/// declarations.module("host", "pub echo: Integer -> Integer").unwrap();
/// let module = parse(lex("use host\nhost.echo 7")).unwrap();
/// let unit = check::check(&module, &declarations, &[], check::Options::default()).unwrap();
/// let program = check::program(&unit);
/// let contracts = program.host_contracts.as_deref().unwrap();
/// assert!(!contracts.body_operations(program.main).unwrap().is_empty());
/// ```
pub use fipe_hir::hir;
pub mod infer;
pub use fipe_lex::lex;
pub mod library;
pub mod limits;
mod lowering;
/// The graph below the checked unit, the one contract every backend
/// consumes.
///
/// # Examples
///
/// A program from `check::program` carries its host contracts;
/// one from `compile::compile` alone does not.
///
/// ```
/// use fipe::{check, compile, hir};
/// let unit = hir::Unit::default();
/// assert!(check::program(&unit).host_contracts.is_some());
/// assert!(compile::compile(&unit).host_contracts.is_none());
/// ```
pub use fipe_mir::mir;
pub use fipe_parse::parse;
pub mod resolve;
pub mod session;
pub use fipe_base::token;
pub mod typed;
pub mod types;
pub use fipe_value::value;
/// Run accepted session lines in order on the same [`vm::Machine`]: later
/// lines rely on values and member bodies delivered by earlier runs.
/// Lines may be checked ahead of their runs.
///
pub mod vm;
