use super::InvocationShape;

/// A checked entry consumed after its selected initializers, in place of main.
#[derive(Debug)]
pub(in crate::vm) struct RetainedCall {
    pub(super) root: crate::value::Value,
    pub(super) input: Option<crate::value::Value>,
    pub(super) shape: InvocationShape,
    pub(super) modules: alloc::vec::Vec<bool>,
}
impl RetainedCall {
    pub(in crate::vm) fn allows_module(&self, module: usize) -> bool {
        self.modules.get(module) == Some(&true)
    }
}
impl Drop for RetainedCall {
    fn drop(&mut self) {
        crate::value::resource::Values::drain(core::mem::replace(
            &mut self.root,
            crate::value::Value::Unit,
        ));
        if let Some(value) = self.input.take() {
            crate::value::resource::Values::drain(value);
        }
    }
}

impl super::Machine {
    pub(in crate::vm) fn enter_retained(
        &mut self,
        program: &crate::mir::Program,
    ) {
        let mut call =
            self.retained_entry.take().expect("checked retained entry");
        let crate::value::Value::Function(function) = &call.root else {
            unreachable!("checked root callable")
        };
        let node = program.bodies[function.body].node;
        let args = call.input.take().into_iter().collect();
        let flow = self.call_value_shaped(
            program,
            &call.root,
            args,
            Some(&call.shape),
            super::Return::Finish,
            node,
        );
        let settled = self.settle(program, flow);
        self.queue(settled);
    }
}
