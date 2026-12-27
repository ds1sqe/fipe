//! A second machine that goes on from the state of a first.
use super::Machine;

impl Machine {
    /// Another machine in the same state. Both share every value and the
    /// program; what one runs from here does not reach the other.
    #[doc(hidden)]
    #[must_use]
    pub fn copy(&self) -> Self {
        Self {
            globals: self.globals.clone(),
            initialized: self.initialized.clone(),
            budget: self.budget,
            charged: self.charged,
            ordinary_resources: self.ordinary_resources,
            admission_meter: self.admission_meter.clone(),
            admission_shapes: self.admission_shapes.clone(),
            frames: self.frames.copy(),
            natives: self.natives.clone(),
            prelude: self.prelude.clone(),
            stage: self.stage,
            waiting: self.waiting.clone(),
            environment: self.environment.clone(),
            program: self.program.clone(),
            stepping: self.stepping,
            stops: self.stops.clone(),
            lines: self.lines.clone(),
            input: self.input.clone(),
            retained_entry: self.retained_entry.clone(),
        }
    }
}

#[cfg(test)]
#[path = "copy_tests.rs"]
mod tests;
