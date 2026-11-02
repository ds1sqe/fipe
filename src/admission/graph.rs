//! Typed roots for the pure admission graph. Collecting roots is not admission.
use super::{Locator, RunError, RunMeter};
use crate::{ir, value::{resource::Forest, Prelude, Value}};
use alloc::{rc::Rc, vec::Vec};

pub(super) struct CallableRoot<'a> {
    pub(super) value: &'a Value,
    pub(super) expected: Option<Forest>,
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
        let mut roots=Self {callables:Vec::new()};
        let matches=crate::vm::admission::visit_typed(
            value,expected,tables,prelude,Rc::clone(&meter),|value,expected| {
                if matches!(expected.0.first(),Some(ir::Type::Function {..})) {
                    meter.nodes(1)?;
                    meter.edges(1)?;
                    roots.callables.push(CallableRoot {value,expected:Some(expected)});
                }
                Ok(())
            },
        )?;
        if !matches {
            return Err(RunError::InputMismatch {at:Locator::default()});
        }
        crate::vm::admission::visit_values(value,Rc::clone(&meter),|value| {
            let Value::Function(function)=value else {return Ok(())};
            for root in &roots.callables {
                meter.work(1)?;
                if matches!(root.value,Value::Function(prior) if Rc::ptr_eq(prior,function)) {
                    return Ok(());
                }
            }
            meter.nodes(1)?;
            meter.edges(1)?;
            roots.callables.push(CallableRoot {value,expected:None});
            Ok(())
        })?;
        Ok(roots)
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
        let nested=Value::Function(Rc::new(Closure {body:usize::MAX,captures:vec![function.clone()],meanings:Vec::new(),filled:vec![function.clone()],guards:Vec::new()}));
        let opaque=Value::Tuple(Rc::new(vec![Value::F64(f64::NAN),nested]));
        let opaque=InputRoots::collect(&opaque,&ir::Type::Parameter(0),&tables,&prelude,Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
        assert_eq!(opaque.callables.len(),2,"captures and filled aliases share the actual-value traversal");
        assert!(opaque.callables.iter().all(|root|root.expected.is_none()));

    }
}
