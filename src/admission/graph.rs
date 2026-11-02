//! Typed roots for the pure admission graph. Collecting roots is not admission.
use super::{Locator, RunError, RunMeter};
use crate::{ir, value::{resource::Forest, Prelude, Value}};
use alloc::{rc::Rc, vec::Vec};

pub(super) struct CallableRoot<'a> {
    pub(super) value: &'a Value,
    pub(super) expected: Option<Forest>,
    pub(super) meanings: Option<Forest>,
}

/// Owned expectations outlive the matcher's work item; values remain borrowed
/// from the untouched event input. Different expectations keep distinct roots.
pub(super) struct InputRoots<'a> {
    pub(super) callables: Vec<CallableRoot<'a>>,
}
impl<'a> InputRoots<'a> {
    pub(super) fn collect(
        value: &'a Value,
        expected: &ir::Type,
        tables: &ir::Tables,
        prelude: &Prelude,
        meter: Rc<RunMeter>,
    ) -> Result<Self, RunError> {
        let mut roots=Self::typed(value,expected,tables,prelude,Rc::clone(&meter))?;
        crate::vm::admission::visit_values(value,Rc::clone(&meter),|value| {
            crate::vm::admission::value_references(value,tables,Rc::clone(&meter))?;
            let Value::Function(function)=value else {return Ok(())};
            for root in &roots.callables {
                meter.work(1)?;
                if matches!(root.value,Value::Function(prior) if Rc::ptr_eq(prior,function)) {
                    return Ok(());
                }
            }
            meter.nodes(1)?;
            meter.edges(1)?;
            roots.callables.push(CallableRoot {value,expected:None,meanings:None});
            Ok(())
        })?;
        Ok(roots)
    }
    fn typed(
        value: &'a Value,
        expected: &ir::Type,
        tables: &ir::Tables,
        prelude: &Prelude,
        meter: Rc<RunMeter>,
    ) -> Result<Self, RunError> {
        let mut roots=Self {callables:Vec::new()};
        let matches=crate::vm::admission::visit_typed(
            value,expected,tables,prelude,Rc::clone(&meter),|value,expected| {
                if matches!(expected.0.first(),Some(ir::Type::Function {..})) {
                    meter.nodes(1)?;
                    meter.edges(1)?;
                    roots.callables.push(CallableRoot {value,expected:Some(expected),meanings:None});
                }
                Ok(())
            },
        )?;
        if !matches {
            return Err(RunError::InputMismatch {at:Locator::default()});
        }
        Ok(roots)
    }
    /// Validate actual captured and supplied values before any code requirement
    /// can be published. Each new typed callback joins this same bounded queue.
    pub(super) fn closure_parts(
        &mut self,
        program:&crate::mir::Program,
        shapes:&[Option<Rc<crate::compile::admission::BodyShape>>],
        prelude:&Prelude,
        meter:Rc<RunMeter>,
    )->Result<(),RunError> {
        let mut index=0;
        while index<self.callables.len() {
            meter.work(1)?;
            let value=self.callables[index].value;
            let Value::Function(closure)=value else {unreachable!("collected callable")};
            let expected=self.callables[index].expected.as_ref().map(|forest|&forest.0[0]);
            let meanings=crate::vm::admission::closure_context(program,shapes,closure,expected,Rc::clone(&meter))?;
            crate::vm::admission::visit_closure_parts(program,shapes,closure,&meanings.0,Rc::clone(&meter),|value,ty| {
                // collect already scanned every actual descendant; only its new
                // projected expectation needs another domain traversal here.
                let mut parts=Self::typed(value,&ty.0[0],&program.tables.borrow(),prelude,Rc::clone(&meter)).map_err(|error| {
                    if matches!(error,RunError::InputMismatch {..}) {RunError::InvalidInputReference {at:Locator {body:Some(closure.body),..Locator::default()}}} else {error}
                })?;
                for root in parts.callables.drain(..) {
                    let mut known=false;
                    for prior in &self.callables {
                        meter.work(1)?;
                        if !matches!((prior.value,root.value),(Value::Function(a),Value::Function(b)) if Rc::ptr_eq(a,b)) {continue;}
                        known=match (&prior.expected,&root.expected) {
                            (None,None)=>true,
                            (Some(a),Some(b))=>crate::vm::admission::types_equal(&a.0[0],&b.0[0],&meter)?,
                            _=>false,
                        };
                        if known {break;}
                    }
                    if !known {
                        meter.edges(1)?;
                        self.callables.push(root);
                    }
                }
                Ok(())
            })?;
            self.callables[index].meanings=Some(meanings);
            index+=1;
        }
        Ok(())
    }

}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{admission::{Limits, ProducerLimits, RunBound, RunLimits, producer::Executable}, value::Closure, embed::Outcome, vm::Machine};
    use alloc::{boxed::Box, vec};

    #[test]
    fn typed_input_roots_preserve_domain_precedence_aliases_and_quotas() {
        let executable=Executable::check_source(
            "identity = x => x\n(identity 7, identity \"s\", identity)",crate::decl::Declarations::new(),Vec::new(),
            crate::check::Options::default(),Limits::default(),ProducerLimits::default(),
        ).unwrap();
        let code=&executable.0;
        let mut machine=Machine::new(None);
        let Outcome::Done(Ok(Value::Tuple(result)))=machine.run(&code.program) else {panic!("original generic closure and primitive uses")};
        assert!(matches!(result[0],Value::Int(7)));
        assert!(matches!(&result[1],Value::Text(text) if text.as_str()=="s"));
        let function=result[2].clone();
        let Value::Function(closure)=&function else {panic!("function result")};
        let tables=code.program.tables.borrow();
        let prelude=Prelude::new(&tables);
        let callable=|index|ir::Type::Function {
            parameter:Box::new(ir::Type::Meaning {index,arguments:Vec::new()}),
            result:Box::new(ir::Type::Meaning {index,arguments:Vec::new()}),
        };
        let expected=ir::Type::Tuple(vec![callable(prelude.integer.unwrap()),callable(prelude.string.unwrap())]);
        let input=Value::Tuple(Rc::new(vec![function.clone(),function.clone()]));
        let meter=Rc::new(RunMeter::new(RunLimits::default()));
        let roots=InputRoots::collect(&input,&expected,&tables,&prelude,Rc::clone(&meter)).unwrap();
        assert_eq!(roots.callables.len(),2,"one alias at two actual callable types");
        for root in &roots.callables {
            let Value::Function(actual)=root.value else {panic!("typed callable root")};
            assert!(Rc::ptr_eq(actual,closure),"collection preserves original closure identity");
        }
        assert!(matches!(&roots.callables[0].expected.as_ref().unwrap().0[0],ir::Type::Function {parameter,..} if matches!(parameter.as_ref(),ir::Type::Meaning {index,..} if Some(*index)==prelude.string)));
        assert!(matches!(&roots.callables[1].expected.as_ref().unwrap().0[0],ir::Type::Function {parameter,..} if matches!(parameter.as_ref(),ir::Type::Meaning {index,..} if Some(*index)==prelude.integer)));
        let used=meter.charges();
        let exact=RunLimits {nodes:used.nodes,edges:used.edges,members:used.members,work:used.work};
        InputRoots::collect(&input,&expected,&tables,&prelude,Rc::new(RunMeter::new(exact))).unwrap();
        for bound in [RunBound::Nodes,RunBound::Edges,RunBound::Work] {
            let mut limits=exact;
            match bound {RunBound::Nodes=>limits.nodes-=1,RunBound::Edges=>limits.edges-=1,RunBound::Work=>limits.work-=1,_=>unreachable!()}
            assert!(matches!(InputRoots::collect(&input,&expected,&tables,&prelude,Rc::new(RunMeter::new(limits))),Err(RunError::LimitExceeded {bound:actual,..}) if actual==bound));
        }
        let malformed=Value::Function(Rc::new(Closure {body:usize::MAX,captures:Vec::new(),meanings:Vec::new(),filled:Vec::new(),guards:Vec::new()}));
        let input=Value::Tuple(Rc::new(vec![Value::Int(7),malformed]));
        let expected=ir::Type::Tuple(vec![ir::Type::Unit,callable(prelude.integer.unwrap())]);
        assert!(matches!(InputRoots::collect(&input,&expected,&tables,&prelude,Rc::new(RunMeter::new(RunLimits::default()))),Err(RunError::InputMismatch {..})),"a collected malformed function cannot outrank the later domain mismatch");
        let opaque=InputRoots::collect(&input,&ir::Type::Parameter(0),&tables,&prelude,Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
        assert_eq!(opaque.callables.len(),1,"transparent Core function is still an actual reference root");
        assert!(opaque.callables[0].expected.is_none(),"opaque data shape does not invent typed callback evidence");
        for malformed in [
            Value::Record(Rc::new(crate::value::Record {meaning:usize::MAX,constructor:0,fields:Vec::new()})),
            Value::Meaning(Rc::new(crate::value::Meaning::new(ir::Type::Session(usize::MAX)))),
            Value::Meaning(Rc::new(crate::value::Meaning::new(ir::Type::Meaning {index:prelude.integer.unwrap(),arguments:vec![ir::Type::Unit]}))),
        ] {
            assert!(matches!(InputRoots::collect(&malformed,&ir::Type::Unit,&tables,&prelude,Rc::new(RunMeter::new(RunLimits::default()))),Err(RunError::InputMismatch {..})),"domain mismatch precedes actual opaque reference validation");
            assert!(matches!(InputRoots::collect(&malformed,&ir::Type::Parameter(0),&tables,&prelude,Rc::new(RunMeter::new(RunLimits::default()))),Err(RunError::InvalidInputReference {..})));
        }
        let nested=Value::Function(Rc::new(Closure {body:usize::MAX,captures:vec![function.clone()],meanings:Vec::new(),filled:vec![function.clone()],guards:Vec::new()}));
        let opaque=Value::Tuple(Rc::new(vec![Value::F64(f64::NAN),nested]));
        let opaque=InputRoots::collect(&opaque,&ir::Type::Parameter(0),&tables,&prelude,Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
        assert_eq!(opaque.callables.len(),2,"captures and filled aliases share the actual-value traversal");
        assert!(opaque.callables.iter().all(|root|root.expected.is_none()));

    }
    #[test]
    fn capture_parts_require_actual_values_to_match_projected_places() {
        let module=crate::parse::parse(crate::lex::lex("make = x => { y => (x,y) }\n(make 7, \"s\")")).unwrap();
        let unit=crate::check::check(&module,&crate::decl::Declarations::new(),&[],crate::check::Options::default()).unwrap();
        let compiled=crate::compile::admission::compile(&unit,Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
        let mut machine=Machine::new(None);
        let mut shapes=Vec::new();
        let outcome=crate::vm::admission::evaluate_prepared(&mut machine,&compiled.program,|_,program,mapping| {
            shapes.resize_with(program.bodies.len(),||None);
            for (original,physical) in mapping.iter().enumerate() {
                if let Some(physical)=physical {shapes[*physical]=Some(Rc::clone(&compiled.shapes[original]));}
            }
            Ok::<_,crate::admission::PrepareError>(())
        }).unwrap();
        let Outcome::Done(Ok(Value::Tuple(result)))=outcome else {panic!("genuine returned capture")};
        let Value::Function(closure)=&result[0] else {panic!("returned function")};
        assert!(matches!(closure.captures.as_slice(),[Value::Int(7)]));
        let program=machine.program().unwrap();
        let tables=program.tables.borrow();
        let prelude=Prelude::new(&tables);
        let scalar=|index|ir::Type::Meaning {index,arguments:Vec::new()};
        let expected=ir::Type::Function {parameter:Box::new(scalar(prelude.string.unwrap())),result:Box::new(ir::Type::Tuple(vec![scalar(prelude.integer.unwrap()),scalar(prelude.string.unwrap())]))};
        let mut valid=InputRoots::collect(&result[0],&expected,&tables,&prelude,Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
        drop(tables);
        let fuel=machine.charged();
        let meter=Rc::new(RunMeter::new(RunLimits::default()));
        valid.closure_parts(program,&shapes,&prelude,Rc::clone(&meter)).unwrap();
        assert!(valid.callables.iter().all(|root|root.meanings.is_some()));
        let used=meter.charges();
        let exact=RunLimits {nodes:used.nodes,edges:used.edges,members:used.members,work:used.work};
        for bound in [None,Some(RunBound::Nodes),Some(RunBound::Edges),Some(RunBound::Work)] {
            let mut limits=exact;
            match bound {Some(RunBound::Nodes)=>limits.nodes-=1,Some(RunBound::Edges)=>limits.edges-=1,Some(RunBound::Work)=>limits.work-=1,_=>()}
            let mut roots=InputRoots::collect(&result[0],&expected,&program.tables.borrow(),&prelude,Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
            let outcome=roots.closure_parts(program,&shapes,&prelude,Rc::new(RunMeter::new(limits)));
            if let Some(bound)=bound {
                assert!(matches!(outcome,Err(RunError::LimitExceeded {bound:actual,..}) if actual==bound));
            } else {outcome.unwrap();}
            assert_eq!(machine.charged(),fuel,"pure capture traversal never charges original VM fuel");
            assert!(matches!(closure.captures.as_slice(),[Value::Int(7)]));
        }
        let mut forged=closure.as_ref().clone();
        forged.captures[0]=result[1].clone();
        let forged=Value::Function(Rc::new(forged));
        let mut roots=InputRoots::collect(&forged,&expected,&program.tables.borrow(),&prelude,Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
        assert!(matches!(roots.closure_parts(program,&shapes,&prelude,Rc::new(RunMeter::new(RunLimits::default()))),Err(RunError::InvalidInputReference {..})),"matching callable syntax cannot certify a wrong actual capture");
        assert!(roots.callables.iter().all(|root|root.meanings.is_none()));
        assert!(matches!(closure.captures.as_slice(),[Value::Int(7)]),"original surviving closure stays healthy");
    }

}
