use super::{
    declaration_index, BTreeMap, BTreeSet, Entry, ExprId, ExprKind, ItemKind,
    Module, Origin, Pass, PipeOp, Rc, Span, String, Type, TypeName, Vec,
};
use crate::limits::meanings::meaning;
use crate::typed::bindings::Bindings;
use crate::typed::known::{self, Known, Range};
use crate::typed::plan::Frequency;
/// The arm lists a signature declares: annotated bindings' values and
/// annotated `impl` members.
pub(super) fn signed(module: &Module) -> BTreeSet<usize> {
    let mut signed: BTreeSet<_> = module
        .expressions
        .iter()
        .filter_map(|e| match e.kind {
            ExprKind::Bind {
                value,
                annotation: Some(_),
                ..
            } => Some(value.0),
            _ => None,
        })
        .collect();
    for entry in &module.entries {
        let Entry::Item(item) = entry else { continue };
        let ItemKind::Impl { members, .. } = &item.kind else {
            continue;
        };
        for member in members {
            if let crate::ast::ImplMember::Named {
                annotation: Some(_),
                value: Some(value),
                ..
            } = member
            {
                signed.insert(value.0);
            }
        }
    }
    signed
}

/// A function type's result past `arity` parameters.
/// The expression whose value a group or block gives, which enters a
/// place for it.
pub(super) fn last_value(module: &Module, mut id: ExprId) -> ExprId {
    while let ExprKind::Group(lines) | ExprKind::Block(lines) =
        &module.expressions[id.0].kind
    {
        let Some(last) = lines.last() else { break };
        id = *last;
    }
    id
}

/// The parameter limits of a function value, in order across its
/// arrows: by what is known of it, else by its own type.
pub(super) fn own_limits(
    known: &Known,
    ty: Option<&Type>,
) -> Vec<Option<Type>> {
    if let Some(function) = known.function.as_deref() {
        let mut limits = function.parameters.clone();
        limits.extend(own_limits(&function.result, None));
        return limits;
    }
    let mut limits = Vec::new();
    let mut ty = ty.map(meaning);
    while let Some(Type::Function { parameter, result }) = ty {
        limits.push(has_limits(parameter).then(|| (**parameter).clone()));
        ty = Some(meaning(result));
    }
    limits
}

pub(super) fn peel(mut ty: &Type, arity: usize) -> Option<&Type> {
    for _ in 0..arity {
        let Type::Function { result, .. } = ty else {
            return None;
        };
        ty = result;
    }
    Some(ty)
}

/// Where the result variable of a scheme over `arity` parameters goes in
/// (07-checks §What is known 6): `None` when the result is no variable
/// of the scheme, or something may produce it unseen: a literal of its
/// type, a limit whose member may return it, a function argument
/// returning it inside another type, or an argument holding it in a
/// part, whose facts are not read one by one.
pub(super) fn feeds(
    scheme: &crate::types::Scheme,
    arity: usize,
) -> Option<Vec<known::Feed>> {
    let mut ty = &scheme.ty;
    let mut parameters = Vec::new();
    for _ in 0..arity {
        let Type::Function { parameter, result } = ty else {
            return None;
        };
        parameters.push(&**parameter);
        ty = result;
    }
    let Type::Var(var) = ty else {
        return None;
    };
    feeds_at(scheme, &parameters, *var)
}

/// Where a variable of a scheme goes in, over its first parameters.
fn feeds_at(
    scheme: &crate::types::Scheme,
    parameters: &[&Type],
    var: crate::types::Var,
) -> Option<Vec<known::Feed>> {
    let own = Type::Var(var);
    if !scheme.variables.contains(&var)
        || scheme.literals.iter().any(|(ty, ..)| ty.contains(var))
        || scheme.obligations.iter().any(|o| produces(o, var))
    {
        return None;
    }
    let mut feeds = Vec::new();
    for (spot, parameter) in parameters.iter().enumerate() {
        if **parameter == own {
            feeds.push(known::Feed::Value(spot));
            continue;
        }
        if !parameter.contains(var) {
            continue;
        }
        // A function argument: the variable only as one of its
        // parameters, which it takes, or as its result, which it gives.
        let mut arity = 0;
        let mut result = *parameter;
        while let Type::Function {
            parameter,
            result: rest,
        } = result
        {
            if parameter.contains(var) && **parameter != own {
                return None;
            }
            arity += 1;
            result = rest;
        }
        if arity == 0 || (result.contains(var) && *result != own) {
            return None;
        }
        if *result == own {
            feeds.push(known::Feed::Returns(spot, arity));
        }
    }
    Some(feeds)
}

/// Each parameter of a function parameter, among a scheme's first
/// `arity`, that is a variable whose feeds are known (07-checks §What is
/// known 8): what is known at it is what a function value passed there
/// meets.
pub(super) fn takes(
    scheme: &crate::types::Scheme,
    arity: usize,
) -> Vec<known::Take> {
    let mut parameters = Vec::new();
    let mut ty = &scheme.ty;
    for _ in 0..arity {
        let Type::Function { parameter, result } = ty else {
            break;
        };
        parameters.push(&**parameter);
        ty = result;
    }
    let mut takes = Vec::new();
    for (spot, mut argument) in parameters.iter().copied().enumerate() {
        let mut index = 0;
        while let Type::Function { parameter, result } = argument {
            if let Type::Var(var) = **parameter {
                if let Some(feeds) = feeds_at(scheme, &parameters, var) {
                    takes.push(known::Take {
                        spot,
                        parameter: index,
                        feeds,
                    });
                }
            }
            index += 1;
            argument = result;
        }
    }
    takes
}

/// The takes of a declared scheme's spots (07-checks §What is known 8),
/// its variables written names: a function spot's parameter at a
/// variable `v` is fed by each spot of type `v`, each sequence of `v`,
/// each argument `contents` says holds `v`, and each function spot's
/// declared result when it gives `v`. It is unknown when a spot holds
/// `v` otherwise.
pub(super) fn declared_takes(
    spots: &[Type],
    contents: &[(String, String)],
) -> Vec<known::Take> {
    let mut takes = Vec::new();
    for (spot, mut argument) in spots.iter().enumerate() {
        let mut index = 0;
        while let Type::Function { parameter, result } = argument {
            if let Some(v) = variable(parameter) {
                if let Some(feeds) = declared_feeds(spots, v, contents) {
                    takes.push(known::Take {
                        spot,
                        parameter: index,
                        feeds,
                    });
                }
            }
            index += 1;
            argument = result;
        }
    }
    takes
}

fn declared_feeds(
    spots: &[Type],
    v: &str,
    contents: &[(String, String)],
) -> Option<Vec<known::Feed>> {
    let mut feeds = Vec::new();
    for (spot, ty) in spots.iter().enumerate() {
        if let Type::Function { .. } = ty {
            // A function spot takes `v` only as a whole parameter and
            // gives it only as its whole result.
            let (mut tail, mut arity) = (ty, 0);
            while let Type::Function { parameter, result } = tail {
                if mentions(parameter, v) && variable(parameter) != Some(v) {
                    return None;
                }
                arity += 1;
                tail = result;
            }
            if variable(tail) == Some(v) {
                feeds.push(known::Feed::Returns(spot, arity));
            } else if mentions(tail, v) {
                return None;
            }
            continue;
        }
        let element = match meaning(ty) {
            Type::Array { element, .. } => Some(&**element),
            Type::Named { name, arguments }
                if name.origin == Origin::Prelude
                    && matches!(name.name.as_str(), "Vec" | "Deque") =>
            {
                arguments.first()
            }
            _ => None,
        };
        match variable(ty) {
            Some(n) if n == v => feeds.push(known::Feed::Value(spot)),
            Some(c) if contents.iter().any(|(a, held)| a == v && held == c) => {
                feeds.push(known::Feed::Element(spot));
            }
            _ if element.and_then(variable) == Some(v) => {
                feeds.push(known::Feed::Element(spot));
            }
            _ if mentions(ty, v) => return None,
            _ => (),
        }
    }
    Some(feeds)
}

/// A declared scheme's type variable by its written name: rigid, or a
/// lowercase name the declaration module does not declare.
pub(super) fn variable(ty: &Type) -> Option<&str> {
    match ty {
        Type::Rigid(n) => Some(n),
        Type::Named { name, arguments }
            if arguments.is_empty()
                && name.name.starts_with(|c: char| c.is_ascii_lowercase()) =>
        {
            Some(&name.name)
        }
        _ => None,
    }
}

/// Whether a declared type mentions the variable written `v`.
fn mentions(ty: &Type, v: &str) -> bool {
    if let Some(n) = variable(ty) {
        return n == v;
    }
    match ty {
        Type::Function { parameter, result } => {
            mentions(parameter, v) || mentions(result, v)
        }
        Type::Named { arguments, .. } => {
            arguments.iter().any(|a| mentions(a, v))
        }
        Type::Tuple(parts) | Type::Both(parts) | Type::Either(parts) => {
            parts.iter().any(|p| mentions(p, v))
        }
        Type::Array { element, .. } => mentions(element, v),
        Type::Limited { name, meaning } => {
            mentions(name, v) || mentions(meaning, v)
        }
        Type::Not(inner) => mentions(inner, v),
        _ => false,
    }
}

/// Whether a limit of a scheme may produce a value of `var`'s type: a
/// member whose result holds it, or a claim other than one whose
/// members return a fixed type.
fn produces(
    obligation: &crate::types::Obligation,
    var: crate::types::Var,
) -> bool {
    match obligation {
        crate::types::Obligation::Member { ty, .. } => {
            let mut ty = ty;
            while let Type::Function { result, .. } = ty {
                ty = result;
            }
            ty.contains(var)
        }
        crate::types::Obligation::Claim { head, class, .. } => {
            (head.contains(var) || class.contains(var))
                && !matches!(class, Type::Named { name, .. }
                    if name.origin == Origin::Prelude
                        && matches!(name.name.as_str(), "Eq" | "Ord" | "Show" | "Len"))
        }
    }
}

pub fn has_limits(ty: &Type) -> bool {
    match ty {
        Type::Limited { .. } => true,
        Type::Named { arguments, .. } => arguments.iter().any(has_limits),
        Type::Array { element, .. } => has_limits(element),
        Type::Tuple(parts) | Type::Both(parts) | Type::Either(parts) => {
            parts.iter().any(has_limits)
        }
        Type::Not(inner) => has_limits(inner),
        Type::Function { parameter, result } => {
            has_limits(parameter) || has_limits(result)
        }
        _ => false,
    }
}

pub(super) fn construction_fields<'a>(
    module: &'a Module,
    ty: &str,
    name: &str,
) -> Vec<&'a crate::ast::Field> {
    module
        .entries
        .iter()
        .find_map(|entry| {
            let Entry::Item(item) = entry else {
                return None;
            };
            let ItemKind::Type {
                name: n,
                members: Some(members),
                ..
            } = &item.kind
            else {
                return None;
            };
            if n.segments.last().is_none_or(|n| n != ty) {
                return None;
            }
            let fields: Vec<_> = if ty == name {
                members
                    .iter()
                    .filter_map(|m| {
                        if let crate::ast::Member::Field(field) = m {
                            Some(field)
                        } else {
                            None
                        }
                    })
                    .collect()
            } else {
                members
                    .iter()
                    .find_map(|m| {
                        if let crate::ast::Member::Constructor {
                            name: n,
                            fields,
                            ..
                        } = m
                        {
                            (n.segments.last().is_some_and(|n| n == name))
                                .then_some(fields.iter().collect())
                        } else {
                            None
                        }
                    })
                    .unwrap_or_default()
            };
            Some(fields)
        })
        .unwrap_or_default()
}

pub(super) fn call_head(module: &Module, id: ExprId) -> Option<ExprId> {
    match module.expressions[id.0].kind {
        ExprKind::Call { callee, .. } => Some(callee),
        ExprKind::Pipe {
            op: PipeOp::Plain,
            right,
            ..
        } => Some(call_head(module, right).unwrap_or(right)),
        _ => None,
    }
}

pub(super) fn first_input(module: &Module, id: ExprId) -> Option<ExprId> {
    match &module.expressions[id.0].kind {
        ExprKind::Call { arguments, .. } => {
            arguments.first().and_then(|argument| match argument.kind {
                crate::ast::ArgumentKind::Positional(id) => Some(id),
                crate::ast::ArgumentKind::Flag { .. } => None,
            })
        }
        ExprKind::Pipe {
            op: PipeOp::Plain,
            left,
            ..
        } => Some(*left),
        _ => None,
    }
}

pub fn frequency(module: &Module, span: Span) -> Frequency {
    if module.expressions.iter().any(|e| {
        matches!(e.kind, ExprKind::Arms(_))
            && e.span.start <= span.start
            && span.end <= e.span.end
    }) {
        Frequency::PerCall
    } else {
        Frequency::Once
    }
}

/// These limits carry no meaning and never participate in unification.
pub fn modifier(ty: &Type) -> bool {
    matches!(ty, Type::Named { name, .. } if name.origin == Origin::Prelude && matches!(name.name.as_str(), "Bits" | "Size" | "Compile" | "Init"))
}

pub(super) fn narrow_path(known: &mut Known, path: Vec<String>, range: &Range) {
    let part = path_part(known, path);
    if part
        .meaning
        .as_ref()
        .is_some_and(|n| n.origin == Origin::Prelude && n.name == "Integer")
        || part.range.is_some()
    {
        part.range
            .get_or_insert_with(Range::unknown)
            .intersect(range);
    }
}

/// Meet the part of `known` at `path` with `range`.
pub(super) fn meet_path(known: &mut Known, path: Vec<String>, range: &Range) {
    path_part(known, path)
        .range
        .get_or_insert_with(Range::unknown)
        .intersect(range);
}

/// The part of `known` at `path`, made when it is missing.
fn path_part(known: &mut Known, path: Vec<String>) -> &mut Known {
    let mut part = known;
    for name in path {
        let index = part
            .parts
            .iter()
            .position(|(n, _)| *n == name)
            .unwrap_or_else(|| {
                part.parts.push((name, Known::default()));
                part.parts.len() - 1
            });
        part = &mut part.parts[index].1;
    }
    part
}

impl Pass<'_> {
    pub(super) fn declarations_by_name(&self) -> &BTreeMap<TypeName, usize> {
        self.declarations_by_name.get_or_init(|| {
            declaration_index(
                self.module,
                self.declarations,
                self.files,
                self.frame,
            )
        })
    }

    /// `module`'s bindings: an accepted line's are kept by the frame,
    /// any other module's are found once per pass.
    pub(super) fn bindings_of(&self, module: &Module) -> Rc<Bindings> {
        let key = core::ptr::from_ref(module) as usize;
        if let Some(bindings) = self.bindings.borrow().get(&key) {
            return Rc::clone(bindings);
        }
        let bindings = self
            .frame
            .and_then(|frame| {
                let index = frame
                    .accepted
                    .modules()
                    .iter()
                    .position(|m| core::ptr::eq(m.as_ref(), module))?;
                frame.lines().get(index)
            })
            .map_or_else(
                || Rc::new(Bindings::of(module)),
                |line| Rc::clone(&line.bindings),
            );
        self.bindings.borrow_mut().insert(key, Rc::clone(&bindings));
        bindings
    }
}

pub(super) fn named_arguments<'a>(
    ty: &'a Type,
    target: &TypeName,
) -> Option<&'a [Type]> {
    match ty {
        Type::Named { name, arguments } if name == target => Some(arguments),
        Type::Limited { name, .. } => named_arguments(name, target),
        _ => None,
    }
}
