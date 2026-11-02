//! Typed roots for the pure admission graph. Collecting roots is not admission.
use super::{Locator, RunError, RunMeter};
use crate::{ir, value::{resource::Forest, Prelude, Value}};
use alloc::{rc::Rc, vec::Vec};

/// An instantiated call site; requirements are compared only after graph closure.
pub(super) struct Call {
    pub(super) site:(usize,usize),
    pub(super) context:usize,
    pub(super) shape:crate::vm::admission::InvocationShape,
}

pub(super) struct CallableRoot<'a> {
    pub(super) value: &'a Value,
    pub(super) expected: Option<Forest>,
    pub(super) meanings: Option<Rc<Forest>>,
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
            meter.nodes(1)?;
            self.callables[index].meanings=Some(Rc::new(meanings));
            index+=1;
        }
        Ok(())
    }

    pub(super) fn calls(
        &self,
        program:&'a crate::mir::Program,
        shapes:&[Option<Rc<crate::compile::admission::BodyShape>>],
        references:&[(usize,usize)],
        meter:Rc<RunMeter>,
    )->Result<Trace<'a>,RunError> {
        let mut trace=Trace {contexts:Vec::new(),calls:Vec::new()};
        for root in &self.callables {
            meter.work(1)?;
            let Value::Function(closure)=root.value else {unreachable!("collected callable")};
            let meanings=root.meanings.as_ref().ok_or(RunError::InvalidReference {at:Locator {body:Some(closure.body),..Locator::default()}})?;
            let origin=(!closure.captures.is_empty()||!closure.filled.is_empty()||!closure.guards.is_empty()).then_some(root.value);
            trace.insert(closure.body,Rc::clone(meanings),origin,&meter)?;
        }
        let mut cursor=0;
        while cursor<trace.contexts.len() {
            meter.work(1)?;
            let context=&trace.contexts[cursor];
            let body=context.body;
            let meanings=Rc::clone(&context.meanings);
            let origin=context.origin;
            let mut present=false;
            for &(current,block) in references {
                meter.work(1)?;
                if current!=body {continue;}
                present=true;
                let current=program.bodies.get(body).and_then(|body|body.blocks.get(block)).ok_or(RunError::InvalidReference {at:Locator {body:Some(body),block:Some(block),..Locator::default()}})?;
                let crate::mir::Terminator::Call {callee,..}=&current.terminator else {continue};
                meter.nodes(1)?;meter.edges(1)?;
                let shape=crate::vm::admission::call_context(program,shapes,(body,block),&meanings.0,Rc::clone(&meter))?;
                if matches!(callee,crate::mir::Callee::Body(_)) {
                    let (target,meanings)=crate::vm::admission::static_body_context(program,shapes,(body,block),&meanings.0,&shape,Rc::clone(&meter))?;
                    meter.nodes(1)?;
                    trace.insert(target,Rc::new(meanings),None,&meter)?;
                } else if let crate::mir::Callee::Value(operand)=callee {
                    for value in borrowed_values(program,body,(block,current.statements.len()),*operand,&[],origin,references,&meter)? {
                        let Value::Function(closure)=value else {return Err(RunError::InvalidInputReference {at:Locator {body:Some(body),block:Some(block),..Locator::default()}})};
                        let expected=crate::vm::admission::invocation_callable(&shape,&program.tables.borrow(),Rc::clone(&meter))?;
                        let prelude=Prelude::new(&program.tables.borrow());
                        let mut admitted=InputRoots::typed(value,&expected.0[0],&program.tables.borrow(),&prelude,Rc::clone(&meter)).map_err(|error|if matches!(error,RunError::InputMismatch {..}) {RunError::InvalidInputReference {at:Locator {body:Some(closure.body),..Locator::default()}}} else {error})?;
                        // The existing typed-root queue checks actual parts and
                        // preserves newly exposed nested callback expectations.
                        admitted.closure_parts(program,shapes,&prelude,Rc::clone(&meter))?;
                        for root in admitted.callables {
                            meter.work(1)?;
                            let Value::Function(closure)=root.value else {unreachable!("typed callable")};
                            let origin=(!closure.captures.is_empty()||!closure.filled.is_empty()||!closure.guards.is_empty()).then_some(root.value);
                            trace.insert(closure.body,root.meanings.expect("validated closure context"),origin,&meter)?;
                        }
                    }
                }
                trace.calls.push(Call {site:(body,block),context:cursor,shape});
            }
            if !present {return Err(RunError::InvalidReference {at:Locator {body:Some(body),..Locator::default()}});}
            cursor+=1;
        }
        Ok(trace)
    }

}

#[derive(PartialEq,Eq)]
struct OperandUse {
    block:usize,
    before:usize,
    operand:crate::mir::Operand,
    fields:Vec<usize>,
}

/// Borrowed source reach only. Calls and guard-producing transformations are
/// boundaries until their original result/guard provenance is supplied.
fn borrowed_values<'a>(
    program:&'a crate::mir::Program,
    body_index:usize,
    site:(usize,usize),
    operand:crate::mir::Operand,
    fields:&[usize],
    origin:Option<&'a Value>,
    references:&[(usize,usize)],
    meter:&Rc<RunMeter>,
)->Result<Vec<&'a Value>,RunError> {
    use crate::mir::{Operand,Rvalue,Statement,Terminator};
    let invalid=||RunError::InvalidReference {at:Locator {body:Some(body_index),block:Some(site.0),..Locator::default()}};
    let body=program.bodies.get(body_index).ok_or_else(invalid)?;
    let mut pending=Vec::new();let mut visited:Vec<OperandUse>=Vec::new();let mut values=Vec::new();
    let push=|pending:&mut Vec<OperandUse>,block,before,operand,fields:&[usize]|->Result<(),RunError> {
        meter.nodes(1)?;meter.edges(fields.len().checked_add(1).ok_or_else(||meter.refuse(super::RunBound::Edges))?)?;
        meter.work(u64::try_from(fields.len()).map_err(|_|meter.refuse(super::RunBound::Work))?)?;
        pending.push(OperandUse {block,before,operand,fields:fields.to_vec()});Ok(())
    };
    push(&mut pending,site.0,site.1,operand,fields)?;
    'walk: while let Some(mut item)=pending.pop() {
        meter.work(1)?;
        let mut known=false;
        for prior in &visited {
            meter.work(u64::try_from(item.fields.len()).map_err(|_|meter.refuse(super::RunBound::Work))?.checked_add(1).ok_or_else(||meter.refuse(super::RunBound::Work))?)?;
            if prior==&item {known=true;break;}
        }
        if known {continue;}
        meter.nodes(1)?;meter.edges(item.fields.len().checked_add(1).ok_or_else(||meter.refuse(super::RunBound::Edges))?)?;
        meter.work(u64::try_from(item.fields.len()).map_err(|_|meter.refuse(super::RunBound::Work))?)?;
        visited.push(OperandUse {block:item.block,before:item.before,operand:item.operand,fields:item.fields.clone()});
        let block=body.blocks.get(item.block).ok_or_else(invalid)?;
        if item.before>block.statements.len() {return Err(invalid());}
        let mut actual=match item.operand {
            Operand::Const(index)=>Some(program.constants.get(index).ok_or_else(invalid)?),
            Operand::Capture(index)=>match origin {Some(Value::Function(closure))=>Some(closure.captures.get(index).ok_or_else(invalid)?),_=>None},
            Operand::Global(_)|Operand::Hidden(_)=>None,
            Operand::Local(local)=>{
                if local>=body.locals.len() {return Err(invalid());}
                let mut defined=false;
                for index in (0..item.before).rev() {
                    meter.work(1)?;
                    match &block.statements[index] {
                        Statement::Assign(target,value) if *target==local=>{
                            defined=true;
                            match value {
                                Rvalue::Use(operand)=>push(&mut pending,item.block,index,*operand,&item.fields)?,
                                Rvalue::Field(operand,field)=>{
                                    meter.edges(1)?;item.fields.push(*field);
                                    push(&mut pending,item.block,index,*operand,&item.fields)?;
                                },
                                Rvalue::Tuple(parts)|Rvalue::Array(parts)|Rvalue::Construct {fields:parts,..}=>{
                                    if let Some(field)=item.fields.pop() {if let Some(operand)=parts.get(field) {push(&mut pending,item.block,index,*operand,&item.fields)?;}}
                                },
                                Rvalue::Repeat {value,length:crate::mir::Length::Fixed(length)}=>{
                                    if let Some(field)=item.fields.pop() {
                                        if u64::try_from(field).map_err(|_|invalid())?>=*length {continue 'walk;}
                                        push(&mut pending,item.block,index,*value,&item.fields)?;
                                    }
                                },
                                Rvalue::Pack {value,..}=>{
                                    if item.fields.pop().is_some() {push(&mut pending,item.block,index,*value,&item.fields)?;}
                                },
                                // Admit/Convert/Check can change guards or values;
                                // retaining their input Rc as output would be false.
                                _=>(),
                            }
                            break;
                        },
                        Statement::Enter {value:Operand::Local(target),..} if *target==local=>{defined=true;break;},
                        _=>(),
                    }
                }
                let mut initial=None;
                if !defined {
                    // Entry values are used only after all preceding definitions
                    // have been excluded. Argument local numbers alone prove none.
                    if item.block==0 && local>0 {
                        if let Some(Value::Function(closure))=origin {
                            initial=closure.filled.get(local-1);
                        }
                    }
                    for &(current,predecessor) in references {
                        meter.work(1)?;
                        if current!=body_index {continue;}
                        let prior=body.blocks.get(predecessor).ok_or_else(invalid)?;
                        let reaches=match &prior.terminator {
                            Terminator::Goto(target)=>*target==item.block,
                            Terminator::Call {target,..}=>*target==item.block,
                            Terminator::Switch {cases,otherwise,..}=>{
                                meter.work(u64::try_from(cases.len()).map_err(|_|meter.refuse(super::RunBound::Work))?)?;
                                otherwise==&Some(item.block)||cases.iter().any(|(_,target)|*target==item.block)
                            },
                            Terminator::Test {pass,fail,..}=>*pass==item.block||*fail==item.block,
                            Terminator::Return|Terminator::Unreachable=>false,
                        };
                        if reaches && !matches!(prior.terminator,Terminator::Call {dest,..} if dest==local) {
                            push(&mut pending,predecessor,prior.statements.len(),item.operand,&item.fields)?;
                        }
                    }
                }
                initial
            },
        };
        if let Some(mut value)=actual.take() {
            while let Some(field)=item.fields.pop() {
                meter.work(1)?;
                let Some(next)= (match value {Value::Record(record)=>record.fields.get(field),Value::Tuple(parts)|Value::Seq(parts)=>parts.get(field),Value::Packed(packed)=>Some(packed.value()),_=>None}) else {continue 'walk;};
                value=next;
            }
            meter.edges(1)?;values.push(value);
        }
    }
    Ok(values)
}

/// Static Body edges share the semantic queue, rather than the physical site key.
/// Value/dispatch/native edges extend this queue when their provenance is known.
pub(super) struct Trace<'a> {
    pub(super) contexts:Vec<Context<'a>>,
    pub(super) calls:Vec<Call>,
}
pub(super) struct Context<'a> {
    pub(super) body:usize,
    pub(super) meanings:Rc<Forest>,
    pub(super) origin:Option<&'a Value>,
}
impl<'a> Trace<'a> {
    fn insert(&mut self,body:usize,meanings:Rc<Forest>,origin:Option<&'a Value>,meter:&Rc<RunMeter>)->Result<(),RunError> {
        for prior in &self.contexts {
            meter.work(1)?;
            let same=match (prior.origin,origin) {
                (None,None)=>true,
                (Some(Value::Function(a)),Some(Value::Function(b)))=>Rc::ptr_eq(a,b),
                _=>false,
            };
            if prior.body!=body || !same || prior.meanings.0.len()!=meanings.0.len() {continue;}
            let mut equal=true;
            for (a,b) in prior.meanings.0.iter().zip(&meanings.0) {
                if !crate::vm::admission::types_equal(a,b,meter)? {equal=false;break;}
            }
            if equal {return Ok(());}
        }
        meter.nodes(1)?;meter.edges(1)?;
        self.contexts.push(Context {body,meanings,origin});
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

    #[test]
    fn genuine_generic_callable_contexts_keep_integer_and_string_calls_separate() {
        let mut declarations=crate::decl::Declarations::new();
        declarations.commands("pub echo: a -> a").unwrap();
        let module=crate::parse::parse(crate::lex::lex("f = x => echo x\n(f, 7, \"s\")")).unwrap();
        let unit=crate::check::check(&module,&declarations,&[],crate::check::Options::default()).unwrap();
        let compiled=crate::compile::admission::compile(&unit,Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
        let mut machine=Machine::new(None);
        let mut shapes=Vec::new();
        let outcome=crate::vm::admission::evaluate_prepared(&mut machine,&compiled.program,|_,program,mapping| {
            shapes.resize_with(program.bodies.len(),||None);
            for (original,physical) in mapping.iter().enumerate() {if let Some(physical)=physical {shapes[*physical]=Some(Rc::clone(&compiled.shapes[original]));}}
            Ok::<_,crate::admission::PrepareError>(())
        }).unwrap();
        let Outcome::Done(Ok(Value::Tuple(result)))=outcome else {panic!("uninvoked stored generic callback")};
        let Value::Function(function)=&result[0] else {panic!("source function")};
        let [ir::Type::Parameter(original_witness)]=function.meanings.as_slice() else {panic!("actual original hidden fresh witness")};
        let original_witness=*original_witness;
        let program=machine.program().unwrap();
        let tables=program.tables.borrow();
        let prelude=Prelude::new(&tables);
        let scalar=|index|ir::Type::Meaning {index,arguments:Vec::new()};
        let integer=prelude.integer.unwrap();let string=prelude.string.unwrap();
        let callable=|index|ir::Type::Function {parameter:Box::new(scalar(index)),result:Box::new(scalar(index))};
        let expected=ir::Type::Tuple(vec![callable(integer),callable(string)]);
        let input=Value::Tuple(Rc::new(vec![result[0].clone(),result[0].clone()]));
        let mut roots=InputRoots::collect(&input,&expected,&tables,&prelude,Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
        drop(tables);
        roots.closure_parts(program,&shapes,&prelude,Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
        let references=crate::vm::admission::program_references(program,&shapes,&[function.body],Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
        let fuel=machine.charged();
        let meter=Rc::new(RunMeter::new(RunLimits::default()));
        let calls=roots.calls(program,&shapes,&references,Rc::clone(&meter)).unwrap();
        assert_eq!(calls.calls.len(),2);
        let mut actual=Vec::new();
        for call in &calls.calls {
            let crate::mir::Terminator::Call {callee:crate::mir::Callee::Host(declaration),..}=&program.bodies[call.site.0].blocks[call.site.1].terminator else {panic!("actual original Host call")};
            assert_eq!(program.tables.borrow().declarations[*declaration].label,"echo");
            let [ir::Type::Meaning {index,arguments}]=call.shape.parameters() else {
                let body=&program.bodies[call.site.0];
                let descriptor=shapes[call.site.0].as_ref().unwrap();
                let root=roots.callables.iter().find(|root|matches!(root.value,Value::Function(value) if value.body==call.site.0)).unwrap();
                panic!("one concrete parameter: actual={:?}, hidden={:?}, suffix={:?}, owner={:?}, context={:?}, callable={:?}",call.shape.parameters(),body.hidden,descriptor.parameters,descriptor.owner,root.meanings.as_ref().unwrap().0,descriptor.callable.0);
            };
            assert!(arguments.is_empty());
            assert!(matches!(call.shape.result(),ir::Type::Meaning {index:result,arguments} if result==index && arguments.is_empty()));
            assert!(matches!(call.shape.witnesses(),[ir::Type::Meaning {index:witness,arguments}] if witness==index && arguments.is_empty()));
            actual.push(*index);
        }
        assert!(actual.contains(&integer)&&actual.contains(&string));
        let used=meter.charges();
        let exact=RunLimits {nodes:used.nodes,edges:used.edges,members:used.members,work:used.work};
        assert_eq!(roots.calls(program,&shapes,&references,Rc::new(RunMeter::new(exact))).unwrap().calls.len(),2);
        for bound in [RunBound::Nodes,RunBound::Edges,RunBound::Work] {
            let mut limits=exact;
            match bound {RunBound::Nodes=>limits.nodes-=1,RunBound::Edges=>limits.edges-=1,RunBound::Work=>limits.work-=1,_=>unreachable!()}
            assert!(matches!(roots.calls(program,&shapes,&references,Rc::new(RunMeter::new(limits))),Err(RunError::LimitExceeded {bound:actual,..}) if actual==bound));
        }
        assert_eq!(machine.charged(),fuel);
        assert!(matches!(function.meanings.as_slice(),[ir::Type::Parameter(actual)] if *actual==original_witness),"the stored polymorphic Rc retains its original existing prefix");
    }

    #[test]
    fn returned_partial_adapters_project_body_results_without_changing_stored_callables() {
        use crate::embed::{Request,Reply};
        let mut declarations=crate::decl::Declarations::new();
        declarations.module("host","pub type M { pub n: Integer }\npub save: a -> ()\nimpl M { op: Integer -> Integer -> (self: Self) -> a }").unwrap();
        let module=crate::parse::parse(crate::lex::lex("use host\npartial = m => m.op\n[f] = [partial (host.M 7)]\ng = f 3\nhost.save (f,g)\nx: Integer = g 4\nx")).unwrap();
        let unit=crate::check::check(&module,&declarations,&[],crate::check::Options::default()).unwrap();
        let compiled=crate::compile::admission::compile(&unit,Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
        let mut fuel=None;
        for checked in [false,true] {
            let mut machine=Machine::new(None);
            let mut shapes=Vec::new();
            let outcome=crate::vm::admission::evaluate_prepared(&mut machine,&compiled.program,|machine,program,mapping| {
                shapes.resize_with(program.bodies.len(),||None);
                for (original,physical) in mapping.iter().enumerate() {if let Some(physical)=physical {shapes[*physical]=Some(Rc::clone(&compiled.shapes[original]));}}
                if checked {
                    crate::vm::admission::install_shapes(machine,program,mapping,&compiled.shapes,&RunMeter::new(RunLimits::default()))?;
                    crate::vm::admission::install_meter(machine,Rc::new(RunMeter::new(RunLimits::default())));
                }
                Ok::<_,crate::admission::PrepareError>(())
            }).unwrap();
            let Outcome::Request(Request::Call {declaration,arguments,..})=outcome else {panic!("stored partial save request")};
            {
                let program=machine.program().unwrap();
                assert_eq!(program.tables.borrow().declarations[declaration].label,"save");
                let [Value::Tuple(parts)]=arguments.as_slice() else {panic!("two actual returned/partial adapters")};
                for (value,filled) in parts.iter().zip([1,2]) {
                    let Value::Function(closure)=value else {panic!("adapter")};
                    assert_eq!(closure.filled.len(),filled);
                    let result=program.receiver_contexts[closure.body].as_ref().unwrap().protocol_result.as_ref().unwrap();
                    let mut callable=&closure.meanings[result.meaning];
                    for _ in 0..result.arity {let ir::Type::Function {result,..}=callable else {panic!("original full caller callable")};callable=result;}
                    assert!(matches!(callable,ir::Type::Meaning {..}|ir::Type::Session(_)));
                }
                if checked {
                    for value in parts.iter() {
                        let Value::Function(closure)=value else {unreachable!()};
                        let meter=Rc::new(RunMeter::new(RunLimits::default()));
                        crate::vm::admission::closure_context(program,&shapes,closure,None,Rc::clone(&meter)).unwrap();
                        let used=meter.charges();
                        let exact=RunLimits {nodes:used.nodes,edges:used.edges,members:used.members,work:used.work};
                        crate::vm::admission::closure_context(program,&shapes,closure,None,Rc::new(RunMeter::new(exact))).unwrap();
                        // With no callable specialization, the peel is the last
                        // allocating step: one less edge refuses its final layer.
                        assert!(matches!(crate::vm::admission::closure_context(program,&shapes,closure,None,Rc::new(RunMeter::new(RunLimits {edges:exact.edges-1,..exact}))),Err(RunError::LimitExceeded {bound:RunBound::Edges,..})));
                    }
                    let (parameters,_,_)=crate::vm::admission::pending_shape(&machine).unwrap();
                    assert_eq!(parameters.len(),1);
                    let prelude=Prelude::new(&program.tables.borrow());
                    let mut roots=InputRoots::collect(&arguments[0],&parameters[0],&program.tables.borrow(),&prelude,Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
                    let meter=Rc::new(RunMeter::new(RunLimits::default()));
                    let before=machine.charged();
                    roots.closure_parts(program,&shapes,&prelude,Rc::clone(&meter)).unwrap();
                    let used=meter.charges();
                    let exact=RunLimits {nodes:used.nodes,edges:used.edges,members:used.members,work:used.work};
                    for bound in [None,Some(RunBound::Nodes),Some(RunBound::Edges),Some(RunBound::Work)] {
                        let mut limits=exact;
                        match bound {Some(RunBound::Nodes)=>limits.nodes-=1,Some(RunBound::Edges)=>limits.edges-=1,Some(RunBound::Work)=>limits.work-=1,_=>()}
                        let mut trial=InputRoots::collect(&arguments[0],&parameters[0],&program.tables.borrow(),&prelude,Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
                        let result=trial.closure_parts(program,&shapes,&prelude,Rc::new(RunMeter::new(limits)));
                        if let Some(bound)=bound {assert!(matches!(result,Err(RunError::LimitExceeded {bound:actual,..}) if actual==bound));} else {result.unwrap();}
                        assert_eq!(machine.charged(),before);
                    }
                    assert_eq!(roots.callables.len(),2);
                    for root in &roots.callables {
                        let Value::Function(closure)=root.value else {unreachable!()};
                        let result=program.receiver_contexts[closure.body].as_ref().unwrap().protocol_result.as_ref().unwrap();
                        assert!(matches!(closure.meanings[result.meaning],ir::Type::Function {..}),"pure body projection never peels the stored callable");
                        assert!(matches!(&root.meanings.as_ref().unwrap().0[result.meaning],ir::Type::Meaning {index,arguments} if Some(*index)==prelude.integer && arguments.is_empty()),"scratch uses the entered Integer result");
                    }
                    let bodies=roots.callables.iter().map(|root|if let Value::Function(closure)=root.value {closure.body}else{unreachable!()}).collect::<Vec<_>>();
                    let references=crate::vm::admission::program_references(program,&shapes,&bodies,Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
                    let calls=roots.calls(program,&shapes,&references,Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
                    assert_eq!(calls.calls.len(),2);
                    for call in calls.calls {
                        assert_eq!(call.shape.parameters().len(),3);
                        assert!(matches!(call.shape.result(),ir::Type::Meaning {index,..} if Some(*index)==prelude.integer));
                        assert!(matches!(call.shape.witnesses(),[ir::Type::Meaning {index,..}] if Some(*index)==prelude.integer),"adapter witnesses: {:?}",call.shape.witnesses());
                    }
                }
            }
            let Outcome::Request(Request::Call {declaration,arguments,..})=machine.reply(&compiled.program,Reply::Value(Ok(Value::Unit))) else {panic!("full adapter invocation")};
            assert_eq!(machine.program().unwrap().tables.borrow().declarations[declaration].label,"op");
            assert!(matches!(arguments.as_slice(),[Value::Int(3),Value::Int(4),Value::Record(_)]));
            if checked {
                let (parameters,result,witnesses)=crate::vm::admission::pending_shape(&machine).unwrap();
                let prelude=Prelude::new(&machine.program().unwrap().tables.borrow());
                assert_eq!(parameters.len(),3);
                assert!(matches!(result,ir::Type::Meaning {index,..} if Some(*index)==prelude.integer));
                assert!(matches!(witnesses,[ir::Type::Meaning {index,..}] if Some(*index)==prelude.integer));
            }
            assert!(matches!(machine.reply(&compiled.program,Reply::Value(Ok(Value::Int(42)))),Outcome::Done(Ok(Value::Int(42)))));
            if let Some(previous)=fuel {assert_eq!(machine.charged(),previous,"shared peel preserves original runtime fuel");} else {fuel=Some(machine.charged());}
        }
    }

    #[test]
    fn two_hop_body_calls_keep_distinct_inner_contexts_and_recursive_contexts_terminate() {
        for (source,recursive) in [
            ("inner = x => echo x\nouter = x => inner x\n(outer, 7, \"s\")",false),
            ("f = n => if n == 0 { n } else { f (n - 1) }\n(f, 7, \"s\")",true),
        ] {
            let mut declarations=crate::decl::Declarations::new();declarations.commands("pub echo: a -> a").unwrap();
            let module=crate::parse::parse(crate::lex::lex(source)).unwrap();
            let unit=crate::check::check(&module,&declarations,&[],crate::check::Options::default()).unwrap();
            let compiled=crate::compile::admission::compile(&unit,Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
            let mut machine=Machine::new(None);let mut shapes=Vec::new();
            let outcome=crate::vm::admission::evaluate_prepared(&mut machine,&compiled.program,|_,program,mapping| {
                shapes.resize_with(program.bodies.len(),||None);
                for (original,physical) in mapping.iter().enumerate() {if let Some(physical)=physical {shapes[*physical]=Some(Rc::clone(&compiled.shapes[original]));}}
                Ok::<_,crate::admission::PrepareError>(())
            }).unwrap();
            let Outcome::Done(Ok(Value::Tuple(result)))=outcome else {panic!("genuine stored source functions")};
            let Value::Function(function)=&result[0] else {panic!("root function")};
            let program=machine.program().unwrap();let tables=program.tables.borrow();let prelude=Prelude::new(&tables);
            let integer=prelude.integer.unwrap();let string=prelude.string.unwrap();
            let scalar=|index|ir::Type::Meaning {index,arguments:Vec::new()};
            let callable=|index|ir::Type::Function {parameter:Box::new(scalar(index)),result:Box::new(scalar(index))};
            let input=if recursive {result[0].clone()} else {Value::Tuple(Rc::new(vec![result[0].clone(),result[0].clone()]))};
            let expected=if recursive {callable(integer)} else {ir::Type::Tuple(vec![callable(integer),callable(string)])};
            let mut roots=InputRoots::collect(&input,&expected,&tables,&prelude,Rc::new(RunMeter::new(RunLimits::default()))).unwrap();drop(tables);
            roots.closure_parts(program,&shapes,&prelude,Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
            let references=crate::vm::admission::program_references(program,&shapes,&[function.body],Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
            let meter=Rc::new(RunMeter::new(RunLimits::default()));let fuel=machine.charged();
            let trace=roots.calls(program,&shapes,&references,Rc::clone(&meter)).unwrap();
            if recursive {
                assert_eq!(trace.contexts.len(),1,"same recursive body/witness/provenance reaches the existing context");
                assert!(trace.calls.iter().any(|call|matches!(program.bodies[call.site.0].blocks[call.site.1].terminator,crate::mir::Terminator::Call {callee:crate::mir::Callee::Body(target),..} if target==function.body)));
                assert!(trace.calls.iter().all(|call|call.context==0));
            } else {
                let host=trace.calls.iter().filter(|call|matches!(program.bodies[call.site.0].blocks[call.site.1].terminator,crate::mir::Terminator::Call {callee:crate::mir::Callee::Host(_),..})).collect::<Vec<_>>();
                assert_eq!(host.len(),2,"inner Host site under two outer invocations");
                assert_eq!(host[0].site,host[1].site);assert_ne!(host[0].context,host[1].context);
                assert_eq!(trace.contexts[host[0].context].body,trace.contexts[host[1].context].body);
                let mut actual=Vec::new();
                for call in host {
                    let [ir::Type::Meaning {index,..}]=call.shape.parameters() else {panic!("concrete inner parameter")};
                    assert!(matches!(call.shape.result(),ir::Type::Meaning {index:result,..} if result==index));
                    assert!(matches!(call.shape.witnesses(),[ir::Type::Meaning {index:witness,..}] if witness==index));
                    actual.push(*index);
                }
                assert!(actual.contains(&integer)&&actual.contains(&string));
            }
            let used=meter.charges();let exact=RunLimits {nodes:used.nodes,edges:used.edges,members:used.members,work:used.work};
            assert_eq!(roots.calls(program,&shapes,&references,Rc::new(RunMeter::new(exact))).unwrap().contexts.len(),trace.contexts.len());
            for bound in [RunBound::Nodes,RunBound::Edges,RunBound::Work] {
                let mut limits=exact;
                match bound {RunBound::Nodes=>limits.nodes-=1,RunBound::Edges=>limits.edges-=1,RunBound::Work=>limits.work-=1,_=>unreachable!()}
                assert!(matches!(roots.calls(program,&shapes,&references,Rc::new(RunMeter::new(limits))),Err(RunError::LimitExceeded {bound:actual,..}) if actual==bound));
            }
            assert_eq!(machine.charged(),fuel);
        }
    }

    #[test]
    fn original_generic_value_thunks_and_written_receiver_adapters_enter_static_contexts() {
        for (source,adapter) in [
            ("echoer = x => echo x\nalias = echoer\nouter = x => alias x\n(outer, 7, \"s\")",false),
            ("type Token<T>: Eq { unit: () }\nimpl Token<a>: Eq { eq = other self => { ignored = tick ()\nTrue } }\nx: Token<Integer> = Token ()\n(x.eq, 7, \"s\")",true),
        ] {
            let mut declarations=crate::decl::Declarations::new();
            declarations.commands("pub echo: a -> a\npub tick: () -> Integer").unwrap();
            let module=crate::parse::parse(crate::lex::lex(source)).unwrap();
            let unit=crate::check::check(&module,&declarations,&[],crate::check::Options::default()).unwrap();
            let compiled=crate::compile::admission::compile(&unit,Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
            let mut machine=Machine::new(None);let mut shapes=Vec::new();
            let outcome=crate::vm::admission::evaluate_prepared(&mut machine,&compiled.program,|_,program,mapping| {
                shapes.resize_with(program.bodies.len(),||None);
                for (original,physical) in mapping.iter().enumerate() {if let Some(physical)=physical {shapes[*physical]=Some(Rc::clone(&compiled.shapes[original]));}}
                Ok::<_,crate::admission::PrepareError>(())
            }).unwrap();
            let Outcome::Done(Ok(Value::Tuple(result)))=outcome else {panic!("original stored callable")};
            let Value::Function(function)=&result[0] else {panic!("actual function")};
            let program=machine.program().unwrap();let tables=program.tables.borrow();let prelude=Prelude::new(&tables);
            let integer=prelude.integer.unwrap();
            let parameter=if adapter {
                let token=tables.meanings.iter().position(|meaning|meaning.label=="Token").unwrap();
                ir::Type::Meaning {index:token,arguments:vec![ir::Type::Meaning {index:integer,arguments:Vec::new()}]}
            } else {ir::Type::Meaning {index:integer,arguments:Vec::new()}};
            let result_type=if adapter {prelude.bool.unwrap()} else {integer};
            let expected=ir::Type::Function {parameter:Box::new(parameter),result:Box::new(ir::Type::Meaning {index:result_type,arguments:Vec::new()})};
            let mut roots=InputRoots::collect(&result[0],&expected,&tables,&prelude,Rc::new(RunMeter::new(RunLimits::default()))).unwrap();drop(tables);
            roots.closure_parts(program,&shapes,&prelude,Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
            let references=crate::vm::admission::program_references(program,&shapes,&[function.body],Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
            let fuel=machine.charged();
            let trace=roots.calls(program,&shapes,&references,Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
            let static_calls=trace.calls.iter().filter(|call|matches!(program.bodies[call.site.0].blocks[call.site.1].terminator,crate::mir::Terminator::Call {callee:crate::mir::Callee::Body(_),..})).collect::<Vec<_>>();
            assert!(!static_calls.is_empty(),"fixture must reach original static producer");
            if adapter {
                assert!(static_calls.iter().any(|call|shapes[call.site.0].as_ref().unwrap().calls.iter().any(|original|original.block==call.site.1&&original.instantiation.is_none())),"written adapter has authentic absent direct-use evidence");
                assert!(trace.calls.iter().any(|call|matches!(&program.bodies[call.site.0].blocks[call.site.1].terminator,crate::mir::Terminator::Call {callee:crate::mir::Callee::Host(index),..} if program.tables.borrow().declarations[*index].label=="tick") && matches!(call.shape.parameters(),[ir::Type::Unit]) && matches!(call.shape.result(),ir::Type::Meaning {index,..} if *index==integer)));
            } else {
                assert!(static_calls.iter().any(|call|matches!(&program.bodies[call.site.0].blocks[call.site.1].terminator,crate::mir::Terminator::Call {callee:crate::mir::Callee::Body(target),args,..} if args.is_empty()&&program.bodies[*target].arity==0)),"generic alias uses the original zero-argument value thunk");
            }
            assert_eq!(machine.charged(),fuel);
        }
    }

    #[test]
    fn original_open_wrapper_capture_enters_the_actual_callback_context() {
        let mut declarations=crate::decl::Declarations::new();declarations.commands("pub echo: a -> a").unwrap();
        let module=crate::parse::parse(crate::lex::lex("make = _ => { pair = a b => echo (a,b)\npair --b 2 }\n(make (), 7, \"s\")")).unwrap();
        let unit=crate::check::check(&module,&declarations,&[],crate::check::Options::default()).unwrap();
        let compiled=crate::compile::admission::compile(&unit,Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
        let mut machine=Machine::new(None);let mut shapes=Vec::new();
        let outcome=crate::vm::admission::evaluate_prepared(&mut machine,&compiled.program,|_,program,mapping| {
            shapes.resize_with(program.bodies.len(),||None);
            for (original,physical) in mapping.iter().enumerate() {if let Some(physical)=physical {shapes[*physical]=Some(Rc::clone(&compiled.shapes[original]));}}
            Ok::<_,crate::admission::PrepareError>(())
        }).unwrap();
        let Outcome::Done(Ok(Value::Tuple(result)))=outcome else {panic!("source open callback")};
        let Value::Function(wrapper)=&result[0] else {panic!("open wrapper")};
        let program=machine.program().unwrap();let tables=program.tables.borrow();let prelude=Prelude::new(&tables);
        let integer=prelude.integer.unwrap();let string=prelude.string.unwrap();
        let scalar=|index|ir::Type::Meaning {index,arguments:Vec::new()};
        let original=wrapper.meanings.clone();let strong=Rc::strong_count(wrapper);let fuel=machine.charged();
        for expected_first in [integer,string] {
            let expected=ir::Type::Function {parameter:Box::new(scalar(expected_first)),result:Box::new(ir::Type::Tuple(vec![scalar(expected_first),scalar(integer)]))};
            let mut roots=InputRoots::collect(&result[0],&expected,&tables,&prelude,Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
            roots.closure_parts(program,&shapes,&prelude,Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
            let bodies=roots.callables.iter().map(|root|{let Value::Function(closure)=root.value else {unreachable!()};closure.body}).collect::<Vec<_>>();
            assert!(bodies.iter().any(|body|*body!=wrapper.body),"actual captured callback is structurally validated");
            let references=crate::vm::admission::program_references(program,&shapes,&bodies,Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
            // Start semantic execution at the requested outer callback only.
            // Its previously validated captured functions must be reached by edges.
            roots.callables.truncate(1);
            let meter=Rc::new(RunMeter::new(RunLimits::default()));
            let trace=roots.calls(program,&shapes,&references,Rc::clone(&meter)).unwrap();
            assert!(trace.calls.iter().any(|call|call.site.0==wrapper.body&&matches!(program.bodies[call.site.0].blocks[call.site.1].terminator,crate::mir::Terminator::Call {callee:crate::mir::Callee::Value(crate::mir::Operand::Capture(_)),..})),"actual original wrapper captures its value callee");
            let host=trace.calls.iter().find(|call|matches!(program.bodies[call.site.0].blocks[call.site.1].terminator,crate::mir::Terminator::Call {callee:crate::mir::Callee::Host(_),..})).expect("Value edge reaches inner Host code");
            assert_ne!(host.site.0,wrapper.body);
            let pair=|ty:&ir::Type|assert!(matches!(ty,ir::Type::Tuple(parts) if matches!(parts.as_slice(),[ir::Type::Meaning {index:first,..},ir::Type::Meaning {index:second,..}] if *first==expected_first&&*second==integer)));
            assert_eq!(host.shape.parameters().len(),1);pair(&host.shape.parameters()[0]);pair(host.shape.result());
            assert_eq!(host.shape.witnesses().len(),1);pair(&host.shape.witnesses()[0]);
            let used=meter.charges();let exact=RunLimits {nodes:used.nodes,edges:used.edges,members:used.members,work:used.work};
            roots.calls(program,&shapes,&references,Rc::new(RunMeter::new(exact))).unwrap();
            for bound in [RunBound::Nodes,RunBound::Edges,RunBound::Work] {
                let mut limits=exact;match bound {RunBound::Nodes=>limits.nodes-=1,RunBound::Edges=>limits.edges-=1,RunBound::Work=>limits.work-=1,_=>unreachable!()}
                assert!(matches!(roots.calls(program,&shapes,&references,Rc::new(RunMeter::new(limits))),Err(RunError::LimitExceeded {bound:actual,..}) if actual==bound));
            }
            assert_eq!(wrapper.meanings,original);assert_eq!(Rc::strong_count(wrapper),strong);assert_eq!(machine.charged(),fuel);
        }
    }

    #[test]
    fn borrowed_local_sources_follow_reachable_branch_and_constructor_definitions() {
        for (source,roots_count) in [
            ("make = callback => { flag => { v = if flag { Just callback } else { Nothing }\nv | { Just f => f, Nothing => callback } } }\n(make (x => echo x), 7, \"s\")",1),
            ("make = boxed callback => { _ => boxed | { Just f => f, Nothing => callback } }\ncallback = x => echo x\n(make (Just callback) callback, make Nothing callback, 7, \"s\")",2),
        ] {
        let mut declarations=crate::decl::Declarations::new();declarations.commands("pub echo: a -> a").unwrap();
        let module=crate::parse::parse(crate::lex::lex(source)).unwrap();
        let unit=crate::check::check(&module,&declarations,&[],crate::check::Options::default()).unwrap();
        let compiled=crate::compile::admission::compile(&unit,Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
        let mut machine=Machine::new(None);let mut shapes=Vec::new();
        let outcome=crate::vm::admission::evaluate_prepared(&mut machine,&compiled.program,|_,program,mapping| {
            shapes.resize_with(program.bodies.len(),||None);
            for (original,physical) in mapping.iter().enumerate() {if let Some(physical)=physical {shapes[*physical]=Some(Rc::clone(&compiled.shapes[original]));}}
            Ok::<_,crate::admission::PrepareError>(())
        }).unwrap();
        let Outcome::Done(Ok(Value::Tuple(result)))=outcome else {panic!("genuine captured branch function")};
        for value in result.iter().take(roots_count) {
        let Value::Function(wrapper)=value else {panic!("branch callback")};
        let mut callbacks=Vec::new();
        crate::vm::admission::visit_values(value,Rc::new(RunMeter::new(RunLimits::default())),|value| {
            if let Value::Function(closure)=value {if !Rc::ptr_eq(closure,wrapper) {callbacks.push(closure);}}
            Ok(())
        }).unwrap();
        assert!(!callbacks.is_empty());
        let program=machine.program().unwrap();let body=&program.bodies[wrapper.body];
        let mut bodies=vec![wrapper.body];bodies.extend(callbacks.iter().map(|closure|closure.body));
        let references=crate::vm::admission::program_references(program,&shapes,&bodies,Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
        assert!(body.blocks.iter().any(|block|block.statements.iter().any(|statement|matches!(statement,crate::mir::Statement::Assign(_,crate::mir::Rvalue::Field(..))))));
        let projection=body.blocks.iter().enumerate().find_map(|(block,current)|current.statements.iter().enumerate().find_map(|(statement,operation)| {
            let crate::mir::Statement::Assign(_,crate::mir::Rvalue::Admit {values,..})=operation else {return None};
            let crate::mir::Operand::Local(local)=values[1] else {return None};
            matches!(&body.locals[local].ty,ir::Type::Meaning {index,..} if program.tables.borrow().meanings[*index].label=="Maybe").then_some(((block,statement),values[1]))
        })).expect("original pattern-call supply has typed Maybe provenance");
        let (site,operand)=projection;
        let fuel=machine.charged();let strong=Rc::strong_count(wrapper);
        let meter=Rc::new(RunMeter::new(RunLimits::default()));
        let values=borrowed_values(program,wrapper.body,site,operand,&[0],Some(value),&references,&meter).unwrap();
        let boxed=wrapper.captures.iter().find_map(|value|if let Value::Record(record)=value {Some(record)}else{None});
        if boxed.is_some_and(|record|record.fields.is_empty()) {assert!(values.is_empty(),"Nothing contributes no field source and is not an invalid reference");}
        else {
            assert!(!values.is_empty(),"Just constructor projects its actual captured callback");
            assert!(values.iter().all(|value|matches!(value,Value::Function(actual) if callbacks.iter().any(|callback|Rc::ptr_eq(actual,callback)))));
        }
            let used=meter.charges();let exact=RunLimits {nodes:used.nodes,edges:used.edges,members:used.members,work:used.work};
            borrowed_values(program,wrapper.body,site,operand,&[0],Some(value),&references,&Rc::new(RunMeter::new(exact))).unwrap();
            for bound in [RunBound::Nodes,RunBound::Edges,RunBound::Work] {
                let mut limits=exact;match bound {RunBound::Nodes=>limits.nodes-=1,RunBound::Edges=>limits.edges-=1,RunBound::Work=>limits.work-=1,_=>unreachable!()}
                assert!(matches!(borrowed_values(program,wrapper.body,site,operand,&[0],Some(value),&references,&Rc::new(RunMeter::new(limits))),Err(RunError::LimitExceeded {bound:actual,..}) if actual==bound));
            }
        // The original Return-local query crosses a real Call.dest. Its full
        // result edge remains a separate requirement, not a borrowed alias.
        for (block,current) in body.blocks.iter().enumerate() {
            if matches!(current.terminator,crate::mir::Terminator::Return) {
                assert!(borrowed_values(program,wrapper.body,(block,current.statements.len()),crate::mir::Operand::Local(0),&[],Some(value),&references,&Rc::new(RunMeter::new(RunLimits::default()))).unwrap().is_empty());
            }
        }
        if roots_count==1 {
            // Mechanical definition/CFG negatives, never compiled, admitted, or
            // executed. The genuine branch discovery assertions are above.
            use crate::mir::{Block,Operand,Rvalue,Statement,Terminator};
            let mut graph=program.clone();let node=body.node;
            let constant=graph.constants.iter().position(|value|matches!(value,Value::Int(7))).unwrap();
            let capture=wrapper.captures.iter().position(|value|matches!(value,Value::Function(_))).unwrap();
            let mut filled=wrapper.as_ref().clone();filled.filled=vec![Value::Function(Rc::clone(callbacks[0]))];
            let filled=Value::Function(Rc::new(filled));
            let reachable=[(wrapper.body,0),(wrapper.body,1)];
            for boundary in 0..4 {
                graph.bodies[wrapper.body].blocks=vec![
                    Block {statements:vec![Statement::Assign(1,Rvalue::Use(Operand::Const(constant)))],nodes:vec![node;2],terminator:Terminator::Goto(1)},
                    Block {statements:Vec::new(),nodes:vec![node],terminator:Terminator::Return},
                    Block {statements:vec![Statement::Assign(1,Rvalue::Use(Operand::Capture(capture)))],nodes:vec![node;2],terminator:Terminator::Goto(1)},
                ];
                match boundary {
                    0=>graph.bodies[wrapper.body].blocks[1].statements.push(Statement::Assign(1,Rvalue::Use(Operand::Const(constant)))),
                    1=>graph.bodies[wrapper.body].blocks[1].statements.push(Statement::Enter {entry:usize::MAX,value:Operand::Local(1)}),
                    2=>graph.bodies[wrapper.body].blocks[0].terminator=Terminator::Call {callee:crate::mir::Callee::Body(wrapper.body),args:Vec::new(),meanings:Vec::new(),dest:1,target:1},
                    3=>graph.bodies[wrapper.body].blocks[1].statements.push(Statement::Assign(1,Rvalue::Admit {values:[Operand::Capture(capture),Operand::Const(constant)],spot:0})),
                    _=>unreachable!(),
                }
                let before=graph.bodies[wrapper.body].blocks[1].statements.len();
                let sources=borrowed_values(&graph,wrapper.body,(1,before),Operand::Local(1),&[],Some(&filled),&reachable,&Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
                if boundary==0 {assert!(matches!(sources.as_slice(),[Value::Int(7)]),"last Assign replaces the initial filled source");}
                else {assert!(sources.is_empty(),"guard/call definitions and unreachable predecessors cannot resurrect a stale filled source: {boundary}");}
            }
        }
        assert_eq!(Rc::strong_count(wrapper),strong);assert_eq!(machine.charged(),fuel);
        }
        }
    }

    #[test]
    fn created_admitted_returned_callables_reach_their_actual_host_context() {
        let mut declarations=crate::decl::Declarations::new();declarations.commands("pub echo: a -> a").unwrap();
        let module=crate::parse::parse(crate::lex::lex("make = callback => { flag => { v = if flag { Just callback } else { Nothing }\nselected = v | { Just f => f, Nothing => callback }\nn: Integer = 7\nselected n } }\n(make (x => echo x), 7, \"s\")")).unwrap();
        let unit=crate::check::check(&module,&declarations,&[],crate::check::Options::default()).unwrap();
        let compiled=crate::compile::admission::compile(&unit,Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
        let mut machine=Machine::new(None);let mut shapes=Vec::new();
        let outcome=crate::vm::admission::evaluate_prepared(&mut machine,&compiled.program,|_,program,mapping| {
            shapes.resize_with(program.bodies.len(),||None);
            for (original,physical) in mapping.iter().enumerate() {if let Some(physical)=physical {shapes[*physical]=Some(Rc::clone(&compiled.shapes[original]));}}
            Ok::<_,crate::admission::PrepareError>(())
        }).unwrap();
        let Outcome::Done(Ok(Value::Tuple(result)))=outcome else {panic!("original higher-order source")};
        let Value::Function(wrapper)=&result[0] else {panic!("actual source wrapper")};
        let program=machine.program().unwrap();let tables=program.tables.borrow();let prelude=Prelude::new(&tables);
        let integer=prelude.integer.unwrap();
        let expected=ir::Type::Function {parameter:Box::new(ir::Type::Meaning {index:prelude.bool.unwrap(),arguments:Vec::new()}),result:Box::new(ir::Type::Meaning {index:integer,arguments:Vec::new()})};
        let mut roots=InputRoots::collect(&result[0],&expected,&tables,&prelude,Rc::new(RunMeter::new(RunLimits::default()))).unwrap();drop(tables);
        roots.closure_parts(program,&shapes,&prelude,Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
        let bodies=roots.callables.iter().map(|root|{let Value::Function(closure)=root.value else {unreachable!()};closure.body}).collect::<Vec<_>>();
        let references=crate::vm::admission::program_references(program,&shapes,&bodies,Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
        roots.callables.truncate(1);
        let fuel=machine.charged();let trace=roots.calls(program,&shapes,&references,Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
        let host=trace.calls.iter().find(|call|matches!(program.bodies[call.site.0].blocks[call.site.1].terminator,crate::mir::Terminator::Call {callee:crate::mir::Callee::Host(_),..})).expect("created/admitted/returned Value path reaches actual callback Host");
        assert_ne!(host.site.0,wrapper.body);
        assert!(matches!(host.shape.parameters(),[ir::Type::Meaning {index,..}] if *index==integer));
        assert!(matches!(host.shape.result(),ir::Type::Meaning {index,..} if *index==integer));
        assert!(matches!(host.shape.witnesses(),[ir::Type::Meaning {index,..}] if *index==integer));
        assert_eq!(machine.charged(),fuel);
    }

}
