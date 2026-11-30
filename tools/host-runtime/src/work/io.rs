//! Inline `io_effects` entries over the application's io endpoints.
//!
//! Every member completes in its call, so no Work is entered. Io outcomes
//! are the checked `Result<_, io_types.Error>`; identity failures are
//! engine refusals, raised before any charge or native call.
use super::{
    interface::{Call, IoOp},
    routing::{Route, Running},
    Host, Refusal, State,
};
use crate::io::{stop, Budget, Caller, Endpoint, Failure, IoError, Kind};
use crate::io::{Progress, Read};
use crate::native_io::Right;
use fipe::{
    admission::Invocation,
    ir::{Meaning, Type},
    value::{resource::ResourceType, Record, Value},
};
use fipe_io::WriteProgress;
use std::rc::Rc;

/// The application streams [`Host::grant_io`] names, in slot order.
const STANDARD: [&str; 3] = ["stdin", "stdout", "stderr"];
/// `io_types.Kind` and `io_types.Dimension` constructors, in order.
const KINDS: [&str; 14] = [
    "Unavailable",
    "Denied",
    "Closed",
    "Busy",
    "InvalidRange",
    "Limit",
    "WouldBlock",
    "NoProgress",
    "Interrupted",
    "UnexpectedEof",
    "Native",
    "Cancelled",
    "TimedOut",
    "Protocol",
];
const DIMENSIONS: [&str; 14] = [
    "Tasks",
    "PhysicalJobs",
    "Backings",
    "BackingBytes",
    "Views",
    "CopyBytes",
    "InputBytes",
    "OutputBytes",
    "HandoffBytes",
    "DeliveryBytes",
    "CopiedBytes",
    "InFlightBytes",
    "NativeWrittenBytes",
    "Requests",
];

impl Host {
    /// Register `endpoint` as the application's `stdin`, `stdout` or
    /// `stderr`, returning the endpoint it replaces.
    ///
    /// `None` leaves that stream absent, so acquiring it is `Unavailable`;
    /// it is never registered implicitly. The Owner's read and write grants
    /// stay current: a revoked one is `Denied`. Registration survives reset.
    /// Another name is `Name`.
    pub fn grant_io(
        &mut self,
        name: &str,
        endpoint: Option<Endpoint>,
    ) -> Result<Option<Endpoint>, Refusal> {
        let slot = STANDARD
            .iter()
            .position(|known| *known == name)
            .ok_or(Refusal::Name)?;
        let mut state = self.state.borrow_mut();
        Ok(std::mem::replace(
            &mut state.native.standard[slot],
            endpoint,
        ))
    }
}

/// The meanings an io reply is built from, taken from the pending call's
/// own checked `Result<_, io_types.Error>`.
#[derive(Clone)]
pub(super) struct IoReply {
    /// Prelude `Result`: `Ok` 0, `Err` 1.
    result: usize,
    /// `io_types.Read`, for `read` only.
    read: Option<usize>,
    error: usize,
    kind: usize,
    dimension: usize,
    progress: usize,
    bool: usize,
}
impl IoReply {
    pub(super) fn new(call: &Invocation<'_>, read: bool) -> Option<Self> {
        let tables = call.tables();
        let meaning = |ty: &Type| -> Option<(usize, &Meaning)> {
            let Type::Meaning { index, .. } = ty else {
                return None;
            };
            Some((*index, tables.meanings.get(*index)?))
        };
        // The meaning `ty` names, if it has exactly these constructors.
        let named = |ty: &Type, namespace: Option<usize>, labels: &[&str]| {
            let (index, found) = meaning(ty)?;
            let labelled = found.constructors.iter().map(|c| c.label.as_str());
            (Some(found.namespace) == namespace
                && labelled.eq(labels.iter().copied()))
            .then_some((index, found))
        };
        let io_types = tables.namespaces.iter().position(|n| n == "io_types");
        let prelude = tables.prelude_namespace;
        let Type::Meaning { arguments, .. } = call.result() else {
            return None;
        };
        let (result, _) = named(call.result(), prelude, &["Ok", "Err"])?;
        let [value, error] = arguments.as_slice() else {
            return None;
        };
        let (error, found) = meaning(error)?;
        let fields = match found.constructors.as_slice() {
            [record]
                if Some(found.namespace) == io_types
                    && found.label == "Error" =>
            {
                &record.fields
            }
            _ => return None,
        };
        let [kind, progress, message] = fields.as_slice() else {
            return None;
        };
        if (
            kind.label.as_str(),
            progress.label.as_str(),
            message.label.as_str(),
        ) != ("kind", "progress", "message")
        {
            return None;
        }
        let (kind, kinds) = named(&kind.ty, io_types, &KINDS)?;
        let (dimension, _) = named(
            &kinds.constructors[5].fields.first()?.ty,
            io_types,
            &DIMENSIONS,
        )?;
        let (progress, progresses) = named(
            &progress.ty,
            io_types,
            &["None", "ReadPrefix", "WritePrefix"],
        )?;
        let uncertain = &progresses.constructors[1].fields.get(1)?.ty;
        let (bool, _) = named(uncertain, prelude, &["True", "False"])?;
        let read = if read {
            Some(named(value, io_types, &["Data", "Eof"])?.0)
        } else {
            None
        };
        Some(Self {
            result,
            read,
            error,
            kind,
            dimension,
            progress,
            bool,
        })
    }
    fn ok(&self, value: Value) -> Value {
        record(self.result, 0, vec![value])
    }
    fn err(&self, error: &IoError) -> Value {
        let label = format!("{:?}", error.kind);
        let label = label.split('(').next().unwrap_or_default();
        let fields = match error.kind {
            Kind::Limit(dimension) => {
                let label = format!("{dimension:?}");
                let index = DIMENSIONS.iter().position(|d| *d == label);
                vec![record(
                    self.dimension,
                    index.expect("io dimension"),
                    vec![],
                )]
            }
            _ => vec![],
        };
        let kind = KINDS.iter().position(|k| *k == label).expect("io kind");
        let progress = match &error.progress {
            Progress::None => record(self.progress, 0, vec![]),
            Progress::ReadPrefix { bytes, uncertain } => record(
                self.progress,
                1,
                vec![Value::bytes(bytes), self.bool(*uncertain)],
            ),
            Progress::WritePrefix {
                accepted,
                uncertain,
            } => record(
                self.progress,
                2,
                vec![natural(*accepted), self.bool(*uncertain)],
            ),
        };
        let fields = vec![
            record(self.kind, kind, fields),
            progress,
            Value::text(error.message()),
        ];
        record(self.result, 1, vec![record(self.error, 0, fields)])
    }
    fn bool(&self, value: bool) -> Value {
        record(self.bool, usize::from(!value), vec![])
    }
    fn read(&self, read: Read) -> Value {
        let meaning = self.read.expect("a read reply");
        match read {
            Read::Data(bytes) => record(meaning, 0, vec![Value::bytes(&bytes)]),
            Read::Eof => record(meaning, 1, vec![]),
        }
    }
}
fn record(meaning: usize, constructor: usize, fields: Vec<Value>) -> Value {
    Value::Record(Rc::new(Record {
        meaning,
        constructor,
        fields,
    }))
}
fn natural(count: usize) -> Value {
    Value::integer(false, (count as u64).into())
}
const fn refused(refusal: Refusal) -> Failure {
    Failure::Refused(refusal)
}

impl State {
    /// The registered endpoint that issued `alias`.
    fn endpoint(&self, alias: &Value) -> Result<&Endpoint, Failure> {
        self.native
            .standard
            .iter()
            .flatten()
            .find(|endpoint| endpoint.issued(alias))
            .ok_or(refused(Refusal::Issuer))
    }
    /// The running caller: the active scope's, or the standalone one (0).
    fn caller(&self) -> (u64, Option<Rc<Caller>>) {
        self.active_scope.as_ref().map_or_else(
            || (0, self.caller.clone()),
            |scope| (scope.0, Some(Rc::clone(&scope.1))),
        )
    }
    fn budget(&self, caller: Option<&Rc<Caller>>) -> Result<Budget, Failure> {
        Budget::acquire(
            &self.domain,
            self.generation,
            self.budget.as_ref(),
            caller,
        )
        .map_err(stop)
    }
    /// Resolve a Budget resource to the running caller it was issued to.
    fn spend(
        &self,
        value: &Value,
        witness: Option<&ResourceType>,
    ) -> Result<(Budget, Rc<Caller>), Failure> {
        let (id, ty) = self.identity(value).map_err(refused)?;
        if witness != Some(&ty) {
            return Err(refused(Refusal::Type));
        }
        let (active, caller) = self.caller();
        if id != active {
            return Err(refused(Refusal::Association));
        }
        let budget = self.budget(caller.as_ref())?;
        Ok((budget, caller.expect("an acquired budget has a caller")))
    }
}

impl Running {
    pub(super) fn route_io(host: &Host, call: &Call, op: IoOp) -> Route {
        let Some(reply) = &call.io_reply else {
            return Route::Encoded(Err("InvalidIoSchema".into()));
        };
        match io(host, call, op, reply) {
            Ok(value) => Route::Encoded(Ok(reply.ok(value))),
            Err(Failure::Io(error)) => Route::Encoded(Ok(reply.err(&error))),
            Err(Failure::Refused(refusal)) => Route::Reply(Err(refusal)),
        }
    }
}

fn io(
    host: &Host,
    call: &Call,
    op: IoOp,
    reply: &IoReply,
) -> Result<Value, Failure> {
    let witness = call.witness.as_ref();
    let standard = |slot: usize, right: Right| {
        let witness = witness.ok_or(refused(Refusal::Type))?;
        let mut state = host.state.borrow_mut();
        let endpoint = state.native.standard[slot]
            .as_mut()
            .ok_or_else(|| stop(Kind::Unavailable))?;
        endpoint.bind(right, witness)
    };
    // The inline members hold a shared borrow: budgets read the session.
    let state = || host.state.borrow();
    match (op, call.arguments.as_slice()) {
        (IoOp::Stdin, _) => standard(0, Right::Read),
        (IoOp::Stdout, _) => standard(1, Right::Write),
        (IoOp::Stderr, _) => standard(2, Right::Write),
        (IoOp::Budget, _) => {
            let state = state();
            let witness = witness.ok_or(refused(Refusal::Type))?;
            let (id, caller) = state.caller();
            state.budget(caller.as_ref())?;
            Ok(state.key(witness, id))
        }
        (IoOp::Read, [reader, max, budget]) => {
            let state = state();
            let endpoint = state.endpoint(reader)?;
            let (budget, caller) = state.spend(budget, witness)?;
            // Zero, or a count beyond memory, is `InvalidRange`.
            let max = match max {
                Value::Int(max) => usize::try_from(*max).unwrap_or(0),
                _ => 0,
            };
            endpoint
                .read(reader, max, &budget, host, &caller)
                .map(|read| reply.read(read))
        }
        (IoOp::Write, [writer, Value::Seq(bytes), budget]) => {
            let state = state();
            let endpoint = state.endpoint(writer)?;
            let (budget, caller) = state.spend(budget, witness)?;
            let bytes = bytes
                .iter()
                .map(|byte| match byte {
                    Value::Int(byte) => u8::try_from(*byte).ok(),
                    _ => None,
                })
                .collect::<Option<Vec<u8>>>()
                .ok_or(refused(Refusal::Type))?;
            let mut progress = WriteProgress::new(&bytes);
            endpoint
                .write(writer, &mut progress, &budget, host, &caller)
                .map(natural)
        }
        (IoOp::Flush, [writer, budget]) => {
            let state = state();
            let endpoint = state.endpoint(writer)?;
            let (budget, caller) = state.spend(budget, witness)?;
            endpoint
                .flush(writer, &budget, host, &caller)
                .map(|()| Value::Unit)
        }
        _ => Err(refused(Refusal::Type)),
    }
}
