use super::{Kind, ParameterStyle, ParameterTarget, Text};
use crate::{
    ast::{
        Arm, ExprKind, ImplMember, ItemKind, Module, PatternId, PatternKind,
        TypeId, TypeKind,
    },
    token::Span,
};
use alloc::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    string::String,
    vec::Vec,
};

/// Attachment spelling and proven identity; a whole destructured slot has no name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Parameter {
    pub name: Option<String>,
    /// Requested guide depth, or the uniquely proven named slot.
    pub slot: Option<usize>,
    /// An explicitly written annotation label for this actual slot.
    pub label: Option<String>,
    pub pattern: Option<PatternId>,
    pub arm: Option<Span>,
    pub style: ParameterStyle,
}

/// One logical body; canonical entries are excluded from the parent's fragments.
#[derive(Clone, Debug)]
pub struct LogicalBlock<'a> {
    /// Definition or anonymous lambda owning this text's documentation context.
    pub owner: Option<Span>,
    pub name: Option<Span>,
    pub parameter: Option<Parameter>,
    pub text: Cow<'a, Text>,
}

/// Documentation mistakes never enter syntax, resolution or runtime errors.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Issue {
    pub span: Span,
    pub reason: IssueReason,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IssueReason {
    UnknownParameter(String),
    AmbiguousParameter(String),
    MissingParameter(usize),
    DuplicateParameter,
    DecreasingDepth,
}

impl Module {
    /// Enumerate owner-aware Markdown exactly once, in original source order.
    /// Raw `documentation_blocks` and AST fields remain source-preserving APIs.
    #[must_use]
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    pub fn logical_documentation_blocks(&self) -> Vec<LogicalBlock<'_>> {
        let mut result = Vec::new();
        let arms_by_owner = self.documentation_arm_owners();
        let header_owners = self.header_owners();
        let labels_by_owner = self.documentation_labels();
        for block in self.documentation_blocks() {
            if block.owner.is_none() {
                result.push(LogicalBlock {
                    owner: None,
                    name: None,
                    parameter: None,
                    text: Cow::Borrowed(block.text),
                });
                continue;
            }
            let arms = block.owner.and_then(|owner| {
                arms_by_owner.get(&(owner.start, owner.end)).copied()
            });
            for (parameter, text) in definition_parts(block.text) {
                result.push(LogicalBlock {
                    owner: block.owner,
                    name: block.name,
                    parameter: parameter.map(|name| {
                        identity(
                            self,
                            arms,
                            &ParameterTarget::Named(name),
                            labels_by_owner
                                .get(
                                    &block
                                        .owner
                                        .map(|owner| (owner.start, owner.end))
                                        .unwrap_or_default(),
                                )
                                .map(Vec::as_slice)
                                .unwrap_or_default(),
                            ParameterStyle::Entries,
                        )
                    }),
                    text,
                });
            }
        }
        for (index, expression) in self.expressions.iter().enumerate() {
            if let ExprKind::Arms(arms) = &expression.kind {
                if arms.iter().all(|arm| arm.documentation.is_empty()) {
                    continue;
                }
                let (owner, name) = header_owners
                    .get(&index)
                    .copied()
                    .unwrap_or((expression.span, None));
                for arm in arms {
                    header_blocks(
                        self,
                        arm,
                        owner,
                        name,
                        labels_by_owner
                            .get(&(owner.start, owner.end))
                            .map(Vec::as_slice)
                            .unwrap_or_default(),
                        &mut result,
                    );
                }
            }
        }
        for entry in &self.entries {
            if let crate::ast::Entry::Item(item) = entry {
                if let ItemKind::Impl { members, .. } = &item.kind {
                    for member in members {
                        if let ImplMember::Constructor { arm, .. } = member {
                            header_blocks(
                                self,
                                arm,
                                arm.span,
                                None,
                                &[],
                                &mut result,
                            );
                        }
                    }
                }
            }
        }
        result.retain(|block| {
            block.owner.is_none_or(|owner| {
                self.malformed
                    .iter()
                    .all(|bad| owner.end <= bad.start || bad.end <= owner.start)
            })
        });
        result.sort_by_key(|block| {
            block.text.lines.first().map(|line| line.source.start)
        });
        result
    }

    /// Separate attachment diagnostics, including preserved unknown bodies.
    #[must_use]
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    pub fn documentation_issues(&self) -> Vec<Issue> {
        let mut result = Vec::new();
        let arms_by_owner = self.documentation_arm_owners();
        let concrete_owners: BTreeSet<_> = self
            .header_owners()
            .values()
            .map(|(owner, _)| (owner.start, owner.end))
            .collect();
        let mut seen = BTreeSet::new();
        let mut depths = alloc::collections::BTreeMap::new();
        for block in self.logical_documentation_blocks() {
            let Some(parameter) = block.parameter else {
                continue;
            };
            let Some(first) = block.text.lines.first() else {
                continue;
            };
            let span = first.source;
            let owner = block.owner.unwrap_or_default();
            let arms = arms_by_owner.get(&(owner.start, owner.end)).copied();
            let mut duplicate = false;
            for context in documented_arms(&parameter, arms) {
                duplicate |= !seen.insert((
                    owner,
                    context,
                    parameter.slot,
                    parameter
                        .slot
                        .is_none()
                        .then(|| parameter.name.clone())
                        .flatten(),
                ));
            }
            if duplicate {
                result.push(Issue {
                    span,
                    reason: IssueReason::DuplicateParameter,
                });
            }
            if parameter.style == ParameterStyle::Staircase {
                if let Some(slot) = parameter.slot {
                    if depths
                        .insert((owner, parameter.arm), slot)
                        .is_some_and(|previous| previous > slot)
                    {
                        result.push(Issue {
                            span,
                            reason: IssueReason::DecreasingDepth,
                        });
                    }
                }
            }
            // Declarations retain their existing signature/spot validation.
            if let Some(arms) = arms {
                if parameter.slot.is_none() {
                    if let Some(name) = parameter.name {
                        let ambiguous = arms
                            .iter()
                            .filter(|arm| {
                                parameter
                                    .arm
                                    .is_none_or(|span| arm.span == span)
                            })
                            .any(|arm| {
                                arm.patterns.iter().any(|pattern| {
                                    parameter_name(self, *pattern)
                                        == Some(&name)
                                })
                            });
                        result.push(Issue {
                            span,
                            reason: if ambiguous {
                                IssueReason::AmbiguousParameter(name)
                            } else {
                                IssueReason::UnknownParameter(name)
                            },
                        });
                    }
                } else if let Some(slot) = parameter.slot {
                    if parameter.arm.is_some() && parameter.pattern.is_none() {
                        result.push(Issue {
                            span,
                            reason: IssueReason::MissingParameter(slot),
                        });
                    }
                }
            } else if (parameter.style != ParameterStyle::Entries
                || concrete_owners.contains(&(owner.start, owner.end)))
                && parameter.pattern.is_none()
            {
                let reason = parameter.name.map_or_else(
                    || {
                        IssueReason::MissingParameter(
                            parameter.slot.unwrap_or(0),
                        )
                    },
                    IssueReason::UnknownParameter,
                );
                result.push(Issue { span, reason });
            }
        }
        result
    }

    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn documentation_labels(
        &self,
    ) -> BTreeMap<(usize, usize), Vec<Option<String>>> {
        let mut owners = BTreeMap::new();
        for expression in &self.expressions {
            if let ExprKind::Bind {
                annotation: Some(annotation),
                ..
            } = expression.kind
            {
                owners.insert(
                    (expression.span.start, expression.span.end),
                    labels(self, annotation),
                );
            }
        }
        for entry in &self.entries {
            if let crate::ast::Entry::Item(item) = entry {
                if let ItemKind::Impl { members, .. } = &item.kind {
                    for member in members {
                        if let ImplMember::Named {
                            annotation: Some(annotation),
                            span,
                            ..
                        } = member
                        {
                            owners.insert(
                                (span.start, span.end),
                                labels(self, *annotation),
                            );
                        }
                    }
                }
            }
        }
        owners
    }

    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn documentation_arm_owners(&self) -> BTreeMap<(usize, usize), &[Arm]> {
        let mut owners = BTreeMap::new();
        for (index, (owner, _)) in self.header_owners() {
            if let ExprKind::Arms(arms) = &self.expressions[index].kind {
                owners.insert((owner.start, owner.end), arms.as_slice());
            }
        }
        for entry in &self.entries {
            if let crate::ast::Entry::Item(item) = entry {
                if let ItemKind::Impl { members, .. } = &item.kind {
                    for member in members {
                        if let ImplMember::Constructor { arm, .. } = member {
                            owners.insert(
                                (arm.span.start, arm.span.end),
                                core::slice::from_ref(arm),
                            );
                        }
                    }
                }
            }
        }
        owners
    }

    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn header_owners(&self) -> BTreeMap<usize, (Span, Option<Span>)> {
        let mut owners = BTreeMap::new();
        for expression in &self.expressions {
            if let ExprKind::Bind { value, pattern, .. } = expression.kind {
                owners.insert(
                    value.0,
                    (
                        expression.span,
                        self.pattern(pattern).map(|pattern| pattern.span),
                    ),
                );
            }
        }
        for entry in &self.entries {
            if let crate::ast::Entry::Item(item) = entry {
                if let ItemKind::Impl { members, .. } = &item.kind {
                    for member in members {
                        if let ImplMember::Named {
                            value: Some(value),
                            name,
                            span,
                            ..
                        } = member
                        {
                            owners.insert(value.0, (*span, Some(name.span)));
                        }
                    }
                }
            }
        }
        owners
    }
}

fn documented_arms(
    parameter: &Parameter,
    arms: Option<&[Arm]>,
) -> Vec<Option<Span>> {
    match (parameter.arm, parameter.slot, arms) {
        (Some(arm), _, _) => alloc::vec![Some(arm)],
        // A proven canonical slot documents that slot in every arm.
        (None, Some(_), Some(arms)) => {
            arms.iter().map(|arm| Some(arm.span)).collect()
        }
        _ => alloc::vec![None],
    }
}

fn header_blocks<'a>(
    module: &Module,
    arm: &'a Arm,
    owner: Span,
    name: Option<Span>,
    labels: &[Option<String>],
    result: &mut Vec<LogicalBlock<'a>>,
) {
    for doc in &arm.documentation {
        result.push(LogicalBlock {
            owner: Some(owner),
            name,
            parameter: Some(identity(
                module,
                Some(core::slice::from_ref(arm)),
                &doc.target,
                labels,
                doc.style,
            )),
            text: Cow::Borrowed(&doc.text),
        });
    }
}

fn identity(
    module: &Module,
    arms: Option<&[Arm]>,
    target: &ParameterTarget,
    labels: &[Option<String>],
    style: ParameterStyle,
) -> Parameter {
    let single = arms.and_then(|arms| match arms {
        [arm] => Some(arm),
        _ => None,
    });
    let slot = match target {
        ParameterTarget::Slot(slot) => Some(*slot),
        ParameterTarget::Named(name) => arms.and_then(|arms| {
            let first = arms.first()?;
            let mut matches = first.patterns.iter().enumerate().filter_map(
                |(slot, pattern)| {
                    let actual = parameter_name(module, *pattern) == Some(name)
                        && arms.iter().all(|arm| {
                            arm.patterns.get(slot).is_some_and(|pattern| {
                                parameter_name(module, *pattern) == Some(name)
                            })
                        });
                    let labeled = labels.get(slot).and_then(Option::as_deref)
                        == Some(name)
                        && arms
                            .iter()
                            .all(|arm| arm.patterns.get(slot).is_some());
                    let matches = if style == ParameterStyle::Entries
                        && labels.iter().any(Option::is_some)
                    {
                        labeled
                    } else {
                        actual
                    };
                    matches.then_some(slot)
                },
            );
            let slot = matches.next()?;
            matches.next().is_none().then_some(slot)
        }),
    };
    let pattern = single
        .and_then(|arm| slot.and_then(|slot| arm.patterns.get(slot).copied()));
    Parameter {
        name: match target {
            ParameterTarget::Named(name) => Some(name.clone()),
            ParameterTarget::Slot(_) => pattern.and_then(|pattern| {
                parameter_name(module, pattern).map(String::from)
            }),
        },
        label: slot
            .filter(|slot| {
                arms.is_some_and(|arms| {
                    !arms.is_empty()
                        && arms
                            .iter()
                            .all(|arm| arm.patterns.get(*slot).is_some())
                })
            })
            .and_then(|slot| labels.get(slot))
            .cloned()
            .flatten(),
        slot,
        pattern,
        arm: single.map(|arm| arm.span),
        style,
    }
}

fn parameter_name(module: &Module, mut pattern: PatternId) -> Option<&str> {
    loop {
        match &module.pattern(pattern)?.kind {
            PatternKind::Name(name) | PatternKind::Default { name, .. }
                if name.segments.len() == 1 && !name.is_uppercase() =>
            {
                return Some(&name.segments[0])
            }
            PatternKind::Group(inner) => pattern = *inner,
            _ => return None,
        }
    }
}

/// Split raw definition text, preserving unrelated prose and return entries.
#[doc(hidden)]
#[must_use]
pub fn definition_parts(text: &Text) -> Vec<(Option<String>, Cow<'_, Text>)> {
    // The ownership pass collects heads, never parent-body links or examples.
    let parsed = super::read(text, true, false);
    let parameters: Vec<_> = parsed
        .entries
        .into_iter()
        .filter(|entry| matches!(entry.kind, Kind::Parameter(_)))
        .collect();
    if parameters.is_empty() {
        return alloc::vec![(None, Cow::Borrowed(text))];
    }
    let mut result = Vec::new();
    let mut at = 0;
    for entry in parameters {
        if at < entry.span.start {
            let end = entry.span.start.saturating_sub(usize::from(
                text.as_bytes().get(entry.span.start.wrapping_sub(1))
                    == Some(&b'\n'),
            ));
            if at <= end {
                result.push((
                    None,
                    Cow::Owned(text.slice(Span { start: at, end })),
                ));
            }
        }
        let Kind::Parameter(name) = entry.kind else {
            unreachable!()
        };
        let body_start = entry.span.end - entry.description.len();
        let body = text.slice(Span {
            start: body_start,
            end: entry.span.end,
        });
        let mut decoded = Text::default();
        let mut offset = 0;
        for (index, value) in body.text.split('\n').enumerate() {
            let prefix = if index == 0 {
                0
            } else if value.starts_with("  \\ ") {
                4
            } else if value.starts_with("  ") {
                2
            } else {
                0
            };
            if index > 0 {
                decoded.text.push('\n');
            }
            let start = decoded.text.len();
            decoded.text.push_str(&value[prefix..]);
            if let Some(source) = body.source_span(Span {
                start: offset + prefix,
                end: offset + value.len(),
            }) {
                decoded.lines.push(super::Line {
                    text: Span {
                        start,
                        end: decoded.text.len(),
                    },
                    source,
                });
            }
            offset += value.len() + 1;
        }
        result.push((Some(String::from(name)), Cow::Owned(decoded)));
        at = entry.span.end;
        if text.as_bytes().get(at) == Some(&b'\n') {
            at += 1;
        }
    }
    if at < text.len() {
        result.push((
            None,
            Cow::Owned(text.slice(Span {
                start: at,
                end: text.len(),
            })),
        ));
    }
    result
}

impl core::fmt::Display for IssueReason {
    fn fmt(
        &self,
        formatter: &mut core::fmt::Formatter<'_>,
    ) -> core::fmt::Result {
        match self {
            Self::UnknownParameter(name) => write!(
                formatter,
                "documentation names unknown parameter '{name}'"
            ),
            Self::AmbiguousParameter(name) => write!(
                formatter,
                "documentation parameter '{name}' differs between arms"
            ),
            Self::MissingParameter(slot) => write!(
                formatter,
                "documentation guide depth {slot} has no parameter"
            ),
            Self::DuplicateParameter => {
                formatter.write_str("parameter has duplicate documentation")
            }
            Self::DecreasingDepth => {
                formatter.write_str("documentation guide depth decreases")
            }
        }
    }
}

#[doc(hidden)]
#[must_use]
pub fn labels(module: &Module, mut ty: TypeId) -> Vec<Option<String>> {
    if let Some(TypeKind::Qualified { ty: inner, .. }) =
        module.ty(ty).map(|node| &node.kind)
    {
        ty = *inner;
    }
    let mut result = Vec::new();
    while let Some(TypeKind::Function {
        parameter,
        result: next,
    }) = module.ty(ty).map(|node| &node.kind)
    {
        result.push(match module.ty(*parameter).map(|node| &node.kind) {
            Some(TypeKind::Labeled { name, .. })
                if name.segments.len() == 1 =>
            {
                Some(name.segments[0].clone())
            }
            _ => None,
        });
        ty = *next;
    }
    result
}
