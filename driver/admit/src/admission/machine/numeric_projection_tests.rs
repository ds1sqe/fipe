use super::*;
use crate::admission::RunLimits;
use crate::value::typework;
use crate::vm::shape::normalize_projected;
use alloc::{boxed::Box, vec, vec::Vec};
fn sum() -> Type {
    Type::Sum(vec![Type::Number(3.into()), Type::Number(2.into())])
}
fn run(
    limits: RunLimits,
) -> (
    Result<Forest, crate::value::Reason>,
    crate::admission::Charges,
    Option<RunBound>,
) {
    let meter = Rc::new(RunMeter::new(limits));
    let work = typework::Work::bounded(Rc::clone(&meter));
    let mut tables = hir::Tables::default();
    tables.meanings.push(hir::Meaning {
        resource: false,
        parameter_kinds: vec![true, false],
        label: "Phantom".into(),
        namespace: 0,
        parameters: vec![0, 1],
        constructors: Vec::new(),
    });
    let mut roots = Forest(vec![
        sum(),
        Type::Sum(vec![Type::Tuple(vec![Type::Unit]), Type::Tuple(vec![])]),
        Type::Array {
            element: Box::new(Type::Unit),
            length: Box::new(Type::Sum(vec![
                Type::Session(usize::MAX),
                Type::Parameter(usize::MAX),
                Type::Number(2.into()),
                Type::Number(3.into()),
            ])),
        },
        Type::Meaning {
            index: 0,
            arguments: vec![
                Type::Array {
                    element: Box::new(Type::Unit),
                    length: Box::new(sum()),
                },
                sum(),
            ],
        },
    ]);
    let result =
        normalize_projected(&mut roots, &tables, &work).map(|()| roots);
    (result, meter.charges(), meter.exhausted())
}
#[test]
fn numeric_roles_preserve_original_ids_and_unclassified_roots_with_exact_quotas(
) {
    let (result, used, _) = run(RunLimits::default());
    let roots = result.unwrap();
    assert!(
        matches!(&roots.0[0],Type::Sum(parts) if matches!(parts.as_slice(),[Type::Number(a),Type::Number(b)] if a.to_u64()==Some(3)&&b.to_u64()==Some(2))),
        "standalone witness has no established numeric role"
    );
    assert!(
        matches!(&roots.0[1],Type::Sum(parts) if matches!(parts.as_slice(),[Type::Tuple(a),Type::Tuple(b)] if a.len()==1&&b.is_empty())),
        "contextual alternative order remains intact"
    );
    assert!(matches!(&roots.0[2],Type::Array {length,..} if matches!(&**length,Type::Sum(parts) if matches!(parts.as_slice(),[Type::Parameter(p),Type::Session(s),Type::Number(n)] if *p==usize::MAX&&*s==usize::MAX&&n.to_u64()==Some(5)))),"mechanical open syntax preserves usize identities above u32 without certifying references");
    assert!(
        matches!(&roots.0[3],Type::Meaning {arguments,..} if matches!(arguments.as_slice(),[Type::Array {length,..},Type::Number(n)] if matches!(&**length,Type::Number(m) if m.to_u64()==Some(5))&&n.to_u64()==Some(5))),
        "original nominal numeric roles include phantom parameters"
    );
    let exact = RunLimits {
        nodes: used.nodes,
        edges: used.edges,
        work: used.work,
        ..RunLimits::default()
    };
    run(exact).0.unwrap();
    for bound in [RunBound::Nodes, RunBound::Edges, RunBound::Work] {
        for zero in [false, true] {
            let mut limits = exact;
            match bound {
                RunBound::Nodes => {
                    limits.nodes = if zero { 0 } else { used.nodes - 1 }
                }
                RunBound::Edges => {
                    limits.edges = if zero { 0 } else { used.edges - 1 }
                }
                RunBound::Work => {
                    limits.work = if zero { 0 } else { used.work - 1 }
                }
                RunBound::Members => unreachable!(),
            }
            let (result, _, failed) = run(limits);
            assert!(result.is_err());
            assert_eq!(failed, Some(bound));
        }
    }
}
#[test]
fn large_numeric_normalization_and_deep_refusal_drop_use_original_kernel() {
    extern crate std;
    std::thread::Builder::new().stack_size(64*1024).spawn(|| {
        let large=crate::token::Magnitude::parse(&"9".repeat(1000),10).unwrap();let expected=crate::token::Magnitude::parse(&alloc::format!("1{}","0".repeat(1000)),10).unwrap();
        let mut roots=Forest(vec![Type::Array {element:Box::new(Type::Unit),length:Box::new(Type::Sum(vec![Type::Number(large),Type::Number(1.into())]))}]);
        for _ in 0..20_000 {let parts=core::mem::take(&mut roots.0);roots.0.push(Type::Tuple(parts));}
        let mut refused=Forest::default();let work=typework::Work::bounded(Rc::new(RunMeter::new(RunLimits::default())));refused.0.append(&mut typework::materialize(&roots.0[0],&[],&[],&hir::Tables::default(),&work,&mut Ok).unwrap().0);
        let meter=Rc::new(RunMeter::new(RunLimits {work:20_060,..RunLimits::default()}));assert!(normalize_projected(&mut refused,&hir::Tables::default(),&typework::Work::bounded(Rc::clone(&meter))).is_err());assert!(meter.exhausted().is_some());drop(refused);
        normalize_projected(&mut roots,&hir::Tables::default(),&work).unwrap();let mut ty=&roots.0[0];for _ in 0..20_000 {let Type::Tuple(parts)=ty else {panic!("original tuple structure")};ty=&parts[0];}
        assert!(matches!(ty,Type::Array {length,..} if matches!(&**length,Type::Number(n) if *n==expected)));drop(roots);
        let mut numeric=Forest(vec![sum()]);for _ in 0..20_000 {let parts=core::mem::take(&mut numeric.0);numeric.0.push(Type::Sum(parts));}let length=numeric.0.pop().unwrap();numeric.0.push(Type::Array {element:Box::new(Type::Unit),length:Box::new(length)});
        let meter=Rc::new(RunMeter::new(RunLimits {work:30_000,..RunLimits::default()}));assert!(normalize_projected(&mut numeric,&hir::Tables::default(),&typework::Work::bounded(Rc::clone(&meter))).is_err());assert_eq!(meter.exhausted(),Some(RunBound::Work));drop(numeric);
    }).unwrap().join().unwrap();
}
