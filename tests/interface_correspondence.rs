use fipe::{admission::{Interface,Limits,Error,Bound},decl::Declarations,lex::lex,parse::parse,types::{Type,Var}};
fn host(text:&str)->Declarations {let mut d=Declarations::new();d.module("host",text).unwrap();d}
fn interface(text:&str)->Interface {Interface::check(&host(text),&[],Limits::default()).unwrap()}
fn index(interface:&Interface,name:&str)->usize {interface.members().iter().position(|s|s.member.name==name).unwrap()}
fn matches(a:&str,b:&str,name:&str){let a=interface(a);let b=interface(b);b.compatible(&a,&[index(&a,name)],Limits::default()).unwrap();}
fn refuses(a:&str,b:&str,name:&str){let a=interface(a);let b=interface(b);assert!(matches!(b.compatible(&a,&[index(&a,name)],Limits::default()),Err(Error::IncompatibleInterface{..})|Err(Error::MissingMember{..})));}
#[test]
fn generic_catalog_is_original_and_subset_ignores_extra(){
 let a=interface("pub echo: a -> a");let b=interface("## shifted\npub extra: Bool\npub echo: b -> b");
 let echo=&a.members()[index(&a,"echo")];assert_eq!(echo.scheme.variables,[Var(0)]);assert_eq!(echo.scheme.ty,Type::function(Type::Var(Var(0)),Type::Var(Var(0))));
 b.compatible(&a,&[index(&a,"echo")],Limits::default()).unwrap();
 refuses("pub echo: a -> a","pub echo: a -> String","echo");
 refuses("pub echo: a -> a","pub echo: Show a => a -> a","echo");
}
#[test]
fn labels_defaults_receiver_and_lazy_invalid_defaults(){
 matches("pub f: (value: Integer = 10) -> Integer","## shifted\npub other: String\npub f: (value: Integer = 10) -> Integer","f");
 refuses("pub f: (value: Integer = 10) -> Integer","pub f: (value: Integer = 11) -> Integer","f");
 refuses("pub f: (value: Integer) -> Integer","pub f: (other: Integer) -> Integer","f");
 matches("pub f: (value: Integer = (nonexistent ())) -> Integer","pub f: (value: Integer = (nonexistent ())) -> Integer","f");
}
#[test]
fn named_limits_layout_resource_and_parameters(){
 matches("pub type Small: Integer where self < 10\npub take: Small -> Integer","## shifted\npub type Small: Integer where self < 10\npub take: Small -> Integer","take");
 refuses("pub type Small: Integer where self < 10\npub take: Small -> Integer","pub type Small: Integer where self < 11\npub take: Small -> Integer","take");
 refuses("pub type R {pub x: Integer}\npub take: R -> Integer","pub type R {pub x: String}\npub take: R -> Integer","take");
 refuses("pub type R\npub take: R -> Integer","pub type resource R\npub take: R -> Integer","take");
}
#[test]
fn helper_bodies_are_rooted_and_local_binders_are_canonical(){
 matches("helper = x => (local = x + 1\n local)\nother = x => x + 2\npub f: (value: Integer = (helper 3)) -> Integer","## shift\nhelper = x => (renamed = x + 1\n renamed)\nother = x => x + 900\npub f: (value: Integer = (helper 3)) -> Integer","f");
 refuses("helper = x => x + 1\npub f: (value: Integer = (helper 3)) -> Integer","helper = x => x + 2\npub f: (value: Integer = (helper 3)) -> Integer","f");
 matches("pub f: Integer -> Integer = x => x + 1","pub f: Integer -> Integer = x => x + 2","f");
}
#[test]
fn checked_catalog_owns_snapshots_and_refuses_indices_and_bounds(){
 let mut d=host("pub f: Integer -> Integer");let a=Interface::check(&d,&[],Limits::default()).unwrap();
 d.modules.clear();let b=interface("pub f: Integer -> Integer");b.compatible(&a,&[index(&a,"f")],Limits::default()).unwrap();
 assert_eq!(b.compatible(&a,&[usize::MAX],Limits::default()),Err(Error::InvalidMember{required:usize::MAX}));
 for (limits,bound) in [(Limits{modules:0,..Limits::default()},Bound::Modules),(Limits{members:0,..Limits::default()},Bound::Members),(Limits{nodes:0,..Limits::default()},Bound::Nodes),(Limits{work:0,..Limits::default()},Bound::Work)] {
  assert!(matches!(Interface::check(&host("pub f: Integer -> Integer"),&[],limits),Err(Error::LimitExceeded{bound:actual}) if actual==bound));
 }
 let files=vec![("helper".into(),parse(lex("pub value = 3")).unwrap())];
 assert!(Interface::check(&host("pub f: Integer -> Integer"),&files,Limits::default()).is_ok());
}
#[test]
fn supplied_owners_defaults_and_annotation_limits_are_original(){
 let a="pub type Probe where self.inspect: Integer\npub type resource Rd<T>\nimpl Rd<a>: Probe {inspect: (self: Self) -> Integer}";
 let b="pub type Probe where self.inspect: Integer\npub type resource Rd<U>\nimpl Rd<b>: Probe {inspect: (self: Self) -> Integer}";
 matches(a,b,"inspect");let i=interface(a);let c=&i.members()[index(&i,"inspect")];assert!(matches!(&c.member.owner,Some(Type::Named{arguments,..}) if arguments==&[Type::Var(Var(0))]));
 refuses(a,"pub type Probe where self.inspect: String\npub type resource Rd<T>\nimpl Rd<a>: Probe {inspect: (self: Self) -> String}","inspect");
 refuses("pub type Mark where self.mark: Integer\npub f: Mark a => a -> a","pub type Mark where self.mark: String\npub f: Mark a => a -> a","f");
 matches("pub type R<T = Integer> {pub value: T}\npub f: R<a> -> a","pub type R<U = Integer> {pub value: U}\npub f: R<b> -> b","f");
 refuses("pub type R<T = Integer> {pub value: T}\npub f: R<a> -> a","pub type R<T = String> {pub value: T}\npub f: R<a> -> a","f");
}
#[test]
fn method_code_defaults_follow_actual_selected_helpers(){
 let a="pub type R {pub n: Integer}\nimpl R {pub pick: (self: Self) -> Integer = self => self.n + 1}\npub f: (seed: R) -> (copy: Integer = seed.pick) -> Integer";
 let b="pub type R {pub n: Integer}\nimpl R {pub pick: (self: Self) -> Integer = self => self.n + 2}\npub f: (seed: R) -> (copy: Integer = seed.pick) -> Integer";
 refuses(a,b,"f");
 matches(a,&format!("{a}\npub unrelated: R -> Integer = seed => f seed"),"f");
}
#[test]
fn recursive_code_and_aliases_use_original_identity(){
 let a="helper: Integer -> Integer = n => if n == 0 { 0 } else { helper (n - 1) }\npub f: (value: Integer = (helper 2)) -> Integer";
 matches(a,a,"f");
 let mut a=Declarations::new();a.module("source","pub helper: Integer -> Integer = n => n + 1").unwrap();a.module("host","use source.helper as first\npub f: (value: Integer = (first 3)) -> Integer").unwrap();
 let mut b=Declarations::new();b.module("source","## shifted\npub helper: Integer -> Integer = n => n + 1").unwrap();b.module("host","use source.helper as second\npub f: (value: Integer = (second 3)) -> Integer").unwrap();
 let a=Interface::check(&a,&[],Limits::default()).unwrap();let b=Interface::check(&b,&[],Limits::default()).unwrap();b.compatible(&a,&[index(&a,"f")],Limits::default()).unwrap();
}
#[test]
fn provided_files_participate_in_default_helper_contracts(){
 let declarations=host("pub f: (value: Integer = (helper.value 3)) -> Integer");
 let a=vec![("helper".into(),parse(lex("pub value: Integer -> Integer = n => n + 1")).unwrap())];
 let b=vec![("helper".into(),parse(lex("## shifted\npub unrelated = 90\npub value: Integer -> Integer = n => n + 1")).unwrap())];
 let changed=vec![("helper".into(),parse(lex("pub value: Integer -> Integer = n => n + 2")).unwrap())];
 let a=Interface::check(&declarations,&a,Limits::default()).unwrap();let b=Interface::check(&declarations,&b,Limits::default()).unwrap();let changed=Interface::check(&declarations,&changed,Limits::default()).unwrap();
 b.compatible(&a,&[index(&a,"f")],Limits::default()).unwrap();
 assert!(matches!(changed.compatible(&a,&[index(&a,"f")],Limits::default()),Err(Error::IncompatibleInterface{..})));
}
