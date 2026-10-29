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
