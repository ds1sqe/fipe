// Explicit field mappings of the original checked products.
product_struct!(FrozenAstModule, crate::ast::Module, {
    doc: Option<crate::documentation::Text>,
    comments: Vec<crate::token::Span>,
    span: crate::token::Span,
    entries: Vec<crate::ast::Entry>,
    malformed: Vec<crate::token::Span>,
    errors: Vec<crate::parse::Error>,
    expressions: Vec<crate::ast::Expr>,
    patterns: Vec<crate::ast::Pattern>,
    types: Vec<crate::ast::Type>,
});

product_enum!(FrozenAstEntry, crate::ast::Entry,
    {
    },
    {
        Item(v0: crate::ast::Item),
        Line(v0: crate::ast::ExprId),
    },
    {  });

product_struct!(FrozenAstName, crate::ast::Name, {
    segments: Vec<String>,
    span: crate::token::Span,
});

product_struct!(FrozenAstExpr, crate::ast::Expr, {
    kind: crate::ast::ExprKind,
    span: crate::token::Span,
});

product_enum!(FrozenAstExprKind, crate::ast::ExprKind,
    {
        Outcome { good: bool, payload: Option<crate::ast::ExprId> },
        Instance { name: crate::ast::Name, arguments: Vec<crate::ast::TypeId> },
        Record { name: crate::ast::Name, fields: Vec<crate::ast::FieldValue> },
        Call { callee: crate::ast::ExprId, arguments: Vec<crate::ast::Argument>, style: crate::ast::CallStyle },
        Field { value: crate::ast::ExprId, field: crate::ast::Name },
        Not { operator: crate::token::Span, value: crate::ast::ExprId },
        Binary { op: crate::ast::BinaryOp, operator: crate::token::Span, left: crate::ast::ExprId, right: crate::ast::ExprId },
        Pipe { op: crate::ast::PipeOp, operator: crate::token::Span, left: crate::ast::ExprId, right: crate::ast::ExprId },
        Bind { doc: Option<crate::documentation::Text>, public: bool, pattern: crate::ast::PatternId, annotation: Option<crate::ast::TypeId>, value: crate::ast::ExprId },
        With { key: crate::ast::Name, value: crate::ast::ExprId, body: crate::ast::ExprId },
        If { condition: crate::ast::ExprId, then_body: crate::ast::ExprId, else_body: Option<crate::ast::ExprId> },
    },
    {
        Literal(v0: crate::ast::Literal),
        Name(v0: crate::ast::Name),
        Word(v0: String),
        Path(v0: String),
        Selector(v0: crate::ast::Name),
        Group(v0: Vec<crate::ast::ExprId>),
        Tuple(v0: Vec<crate::ast::ExprId>),
        List(v0: Vec<crate::ast::ExprId>),
        Block(v0: Vec<crate::ast::ExprId>),
        Arms(v0: Vec<crate::ast::Arm>),
    },
    {  });

product_struct!(FrozenAstArgument, crate::ast::Argument, {
    kind: crate::ast::ArgumentKind,
    span: crate::token::Span,
});

product_enum!(FrozenAstArgumentKind, crate::ast::ArgumentKind,
    {
        Flag { name: String, value: Option<crate::ast::ExprId> },
    },
    {
        Positional(v0: crate::ast::ExprId),
    },
    {  });

product_struct!(FrozenAstFieldValue, crate::ast::FieldValue, {
    name: crate::ast::Name,
    value: crate::ast::ExprId,
    span: crate::token::Span,
});

product_struct!(FrozenAstArm, crate::ast::Arm, {
    patterns: Vec<crate::ast::PatternId>,
    documentation: Vec<crate::documentation::ParameterDocumentation>,
    guard: Option<crate::ast::ExprId>,
    body: crate::ast::ExprId,
    span: crate::token::Span,
});

product_struct!(FrozenAstPattern, crate::ast::Pattern, {
    kind: crate::ast::PatternKind,
    span: crate::token::Span,
});

product_enum!(FrozenAstPatternKind, crate::ast::PatternKind,
    {
        Constructor { name: crate::ast::Name, payload: crate::ast::PatternId },
        Default { name: crate::ast::Name, value: crate::ast::ExprId },
        Outcome { good: bool, payload: Option<crate::ast::PatternId> },
        Record { name: crate::ast::Name, fields: Vec<crate::ast::PatternField>, rest: Option<crate::token::Span> },
    },
    {
        Name(v0: crate::ast::Name),
        Literal(v0: crate::ast::Literal),
        Group(v0: crate::ast::PatternId),
        Tuple(v0: Vec<crate::ast::PatternId>),
        List(v0: Vec<crate::ast::PatternId>),
    },
    { Wildcard });

product_struct!(FrozenAstPatternField, crate::ast::PatternField, {
    name: crate::ast::Name,
    pattern: Option<crate::ast::PatternId>,
    span: crate::token::Span,
});

product_struct!(FrozenAstType, crate::ast::Type, {
    kind: crate::ast::TypeKind,
    span: crate::token::Span,
});

product_enum!(FrozenAstTypeKind, crate::ast::TypeKind,
    {
        Named { name: crate::ast::Name, arguments: Vec<crate::ast::TypeId> },
        Array { element: crate::ast::TypeId, length: crate::ast::TypeId },
        Function { parameter: crate::ast::TypeId, result: crate::ast::TypeId },
        Qualified { constraints: Vec<crate::ast::Constraint>, ty: crate::ast::TypeId },
        Labeled { name: crate::ast::Name, ty: crate::ast::TypeId, default: Option<crate::ast::ExprId> },
    },
    {
        Number(v0: crate::token::Magnitude),
        Sum(v0: Vec<crate::ast::TypeId>),
        Tuple(v0: Vec<crate::ast::TypeId>),
        Both(v0: Vec<crate::ast::TypeId>),
        Either(v0: Vec<crate::ast::TypeId>),
        Not(v0: crate::ast::TypeId),
    },
    { Unit });

product_struct!(FrozenAstConstraint, crate::ast::Constraint, {
    kind: crate::ast::ConstraintKind,
    span: crate::token::Span,
});

product_enum!(FrozenAstConstraintKind, crate::ast::ConstraintKind,
    {
        Named { class: crate::ast::TypeId, variable: crate::ast::Name },
        Member { member: crate::ast::Name, ty: crate::ast::TypeId },
    },
    {
    },
    {  });

product_struct!(FrozenAstItem, crate::ast::Item, {
    doc: Option<crate::documentation::Text>,
    kind: crate::ast::ItemKind,
    public: bool,
    span: crate::token::Span,
});

product_struct!(FrozenAstImportName, crate::ast::ImportName, {
    segments: Vec<String>,
    span: crate::token::Span,
    parts: Vec<crate::token::Span>,
    alias: Option<crate::ast::Name>,
});

product_enum!(FrozenAstItemKind, crate::ast::ItemKind,
    {
        Use { names: Vec<crate::ast::ImportName> },
        Type { resource: bool, name: crate::ast::Name, parameters: Vec<crate::ast::TypeParameter>, base: Option<crate::ast::TypeId>, members: Option<Vec<crate::ast::Member>>, limits: Vec<crate::ast::Limit> },
        Impl { target: crate::ast::TypeId, claim: Option<crate::ast::TypeId>, members: Vec<crate::ast::ImplMember> },
        Declare { name: crate::ast::Name, ty: crate::ast::TypeId },
    },
    {
    },
    {  });

product_enum!(FrozenAstMember, crate::ast::Member,
    {
        Constructor { doc: Option<crate::documentation::Text>, name: crate::ast::Name, fields: Vec<crate::ast::Field>, span: crate::token::Span },
    },
    {
        Field(v0: crate::ast::Field),
    },
    {  });

product_struct!(FrozenAstField, crate::ast::Field, {
    doc: Option<crate::documentation::Text>,
    public: bool,
    name: crate::ast::Name,
    ty: crate::ast::TypeId,
    default: Option<crate::ast::ExprId>,
    span: crate::token::Span,
});

product_enum!(FrozenAstLimit, crate::ast::Limit,
    {
        Member { name: crate::ast::Name, ty: crate::ast::TypeId, span: crate::token::Span },
    },
    {
        Test(v0: crate::ast::ExprId),
    },
    {  });

product_enum!(FrozenAstImplMember, crate::ast::ImplMember,
    {
        Named { doc: Option<crate::documentation::Text>, public: bool, name: crate::ast::Name, annotation: Option<crate::ast::TypeId>, value: Option<crate::ast::ExprId>, span: crate::token::Span },
        Constructor { doc: Option<crate::documentation::Text>, arm: crate::ast::Arm },
    },
    {
    },
    {  });

product_struct!(FrozenAstTypeParameter, crate::ast::TypeParameter, {
    name: crate::ast::Name,
    bound: Option<crate::ast::TypeId>,
    default: Option<crate::ast::TypeId>,
    span: crate::token::Span,
});

product_struct!(FrozenTypedTyped, crate::typed::Typed, {
    host_uses: alloc::collections::BTreeMap<
        crate::admission::UseSite,
        crate::admission::ContractUse,
    >,
    documentation: Vec<crate::typed::DocumentationLink>,
    member_contracts: alloc::collections::BTreeMap<crate::typed::MemberContractUse, crate::typed::MemberContract>,
    member_contract_reads: alloc::collections::BTreeMap<
        (usize, usize),
        Vec<Vec<crate::typed::MemberContractRead>>,
    >,
    constructor_fields: alloc::collections::BTreeMap<(usize, usize), Vec<usize>>,
    derived_defaults: alloc::collections::BTreeMap<(usize, usize), crate::typed::DefaultValue>,
    conversions: alloc::collections::BTreeMap<(usize, usize), crate::typed::Conversion>,
    pattern_equals: alloc::collections::BTreeMap<usize, crate::typed::Comparison>,
    body_parameters: alloc::collections::BTreeMap<(usize, usize), Vec<crate::types::Type>>,
    tests: Vec<crate::typed::Test>,
    dispatch: Vec<crate::typed::Dispatch>,
    accesses: alloc::collections::BTreeMap<(usize, usize), Vec<crate::typed::Access>>,
    roots: alloc::collections::BTreeMap<(usize, usize), crate::typed::Root>,
    session_variables: alloc::collections::BTreeMap<u32, usize>,
    weak_before: u32,
    hidden: alloc::collections::BTreeMap<(usize, usize), Vec<usize>>,
    schemes: alloc::collections::BTreeMap<(usize, usize), crate::types::Scheme>,
    pattern_types: alloc::collections::BTreeMap<usize, crate::types::Type>,
    shapes: Vec<crate::typed::Shape>,
    default_instances: alloc::collections::BTreeMap<(usize, usize, usize), crate::typed::DeclaredExpression>,
    declared: Vec<crate::typed::DeclaredExpression>,
    constructors: Vec<crate::typed::DeclaredConstructor>,
    meaning_arguments: alloc::collections::BTreeMap<(usize, usize), Vec<crate::types::Type>>,
    selected: alloc::collections::BTreeMap<(usize, usize), crate::typed::Selected>,
    main: Option<crate::types::Type>,
    callee_types: alloc::collections::BTreeMap<(usize, usize), crate::types::Type>,
    rebuild_types: alloc::collections::BTreeMap<(usize, usize), crate::types::Type>,
    rebuilds: alloc::collections::BTreeMap<(usize, usize), crate::ir::Rebuild>,
    modes: alloc::collections::BTreeMap<(usize, usize), crate::ir::Mode>,
    casts: Vec<Option<alloc::boxed::Box<crate::typed::Cast>>>,
    warnings: Vec<crate::typed::Warning>,
    bound: alloc::collections::BTreeMap<(usize, usize), crate::typed::Bound>,
    expressions: Vec<Option<crate::types::Type>>,
    bindings: Vec<Option<crate::types::Scheme>>,
    unsolved: Vec<crate::types::Obligation>,
    checks: Vec<crate::limits::Check>,
    known: Vec<crate::limits::known::Known>,
    supplied: alloc::collections::BTreeMap<
        (usize, usize),
        Vec<(alloc::string::String, crate::infer::Supply)>,
    >,
    facts: Vec<((usize, usize), crate::limits::known::Known)>,
    frozen: Vec<((usize, usize), crate::infer::Local)>,
    weak: crate::types::Subst,
});

product_struct!(FrozenTypedDocumentationLink, crate::typed::DocumentationLink, {
    span: crate::token::Span,
    members: Vec<crate::typed::DocumentationMember>,
    issues: Vec<crate::typed::DocumentationIssue>,
});

product_struct!(FrozenTypedDocumentationMember, crate::typed::DocumentationMember, {
    span: crate::token::Span,
    destination: Option<(crate::resolve::Origin, crate::token::Span)>,
});

product_enum!(FrozenTypedDocumentationIssue, crate::typed::DocumentationIssue,
    {
    },
    {
        Inference(v0: crate::infer::Error),
        NoWrittenProvider(v0: crate::token::Span),
    },
    {  });

product_struct!(FrozenTypedWarning, crate::typed::Warning, {
    span: crate::token::Span,
    style: crate::ast::CallStyle,
});

product_struct!(FrozenTypedBound, crate::typed::Bound, {
    spots: Vec<(crate::token::Span, crate::types::Type)>,
    supplies: Vec<(usize, crate::typed::Supply)>,
    defaults: Vec<(usize, crate::typed::DefaultValue)>,
    open: Vec<usize>,
    applied: Vec<(crate::types::Type, crate::ast::ExprId)>,
});

product_enum!(FrozenTypedSupply, crate::typed::Supply,
    {
    },
    {
        Expression(v0: crate::ast::ExprId),
        Flag(v0: crate::token::Span),
        Pipe(v0: crate::token::Span),
        Head(v0: crate::token::Span),
        Element(v0: crate::ast::ExprId),
    },
    {  });

product_struct!(FrozenTypedCast, crate::typed::Cast, {
    operation: Option<crate::typed::Comparison>,
    row: crate::typed::CastRow,
    from: crate::types::Type,
    to: crate::types::Type,
});

product_enum!(FrozenTypedSelected, crate::typed::Selected,
    {
        Static { head: crate::types::Type, name: alloc::string::String },
        Field { head: crate::types::Type, index: usize },
        Member { head: crate::types::Type, name: alloc::string::String, argument: Option<crate::types::Type> },
        Value { origin: crate::resolve::Origin, site: crate::token::Span },
        Declared { origin: crate::resolve::Origin, site: crate::token::Span },
        Constructor { ty: crate::types::Type, name: alloc::string::String },
        Derived { ty: crate::types::Type, kind: crate::ir::Derived },
    },
    {
    },
    {  });

product_struct!(FrozenTypedDeclaredExpression, crate::typed::DeclaredExpression, {
    origin: crate::resolve::Origin,
    value: crate::ast::ExprId,
    resolved: alloc::rc::Rc<crate::resolve::Resolved>,
    typed: crate::typed::TypedLink,
});

product_struct!(FrozenTypedDeclaredConstructor, crate::typed::DeclaredConstructor, {
    dependencies: Vec<(crate::resolve::Origin, crate::token::Span)>,
    home: crate::resolve::Origin,
    roots: Vec<crate::ast::ExprId>,
    resolved: alloc::rc::Rc<crate::resolve::Resolved>,
    typed: crate::typed::TypedLink,
});

product_struct!(FrozenTypedShape, crate::typed::Shape, {
    resource: bool,
    parameter_kinds: Vec<bool>,
    ty: crate::types::Type,
    bases: Vec<crate::types::Type>,
    constructors: Vec<crate::typed::ConstructorShape>,
});

product_struct!(FrozenTypedConstructorShape, crate::typed::ConstructorShape, {
    name: alloc::string::String,
    fields: Vec<crate::typed::FieldShape>,
});

product_struct!(FrozenTypedFieldShape, crate::typed::FieldShape, {
    name: alloc::string::String,
    ty: crate::types::Type,
    default: Option<crate::typed::DefaultValue>,
    public: bool,
});

product_struct!(FrozenTypedRoot, crate::typed::Root, {
    selected: crate::typed::Selected,
    meanings: Vec<crate::types::Type>,
    bound: Option<crate::typed::Bound>,
});

product_struct!(FrozenTypedAccess, crate::typed::Access, {
    head: crate::types::Type,
    callee: crate::types::Type,
    result: crate::types::Type,
    selected: crate::typed::Selected,
    meanings: Vec<crate::types::Type>,
    bound: Option<crate::typed::Bound>,
});

product_struct!(FrozenTypedDispatch, crate::typed::Dispatch, {
    name: alloc::string::String,
    receiverless: bool,
    rows: Vec<crate::typed::DispatchRow>,
});

product_struct!(FrozenTypedDispatchRow, crate::typed::DispatchRow, {
    default: Option<crate::typed::DefaultValue>,
    host_contract: Option<crate::admission::ContractUse>,
    receiver: crate::types::Type,
    receiver_spot: Option<usize>,
    argument: Option<crate::types::Type>,
    selected: crate::typed::Selected,
    meanings: Vec<crate::types::Type>,
    ty: crate::types::Type,
});

product_struct!(FrozenTypedTest, crate::typed::Test, {
    origin: crate::resolve::Origin,
    owner: crate::types::Type,
    self_site: crate::token::Span,
    value: crate::ast::ExprId,
    expression: Option<crate::typed::DeclaredExpression>,
});

product_struct!(FrozenTypedComparison, crate::typed::Comparison, {
    selected: crate::typed::Selected,
    meanings: Vec<crate::types::Type>,
    ty: crate::types::Type,
    self_slot: usize,
});

product_struct!(FrozenTypedConversion, crate::typed::Conversion, {
    result: crate::types::Type,
    mode: crate::ir::ConversionMode,
    from: crate::types::Type,
    to: crate::types::Type,
    parameter: crate::types::Type,
});

product_struct!(FrozenTypedMemberContractRead, crate::typed::MemberContractRead, {
    span: crate::token::Span,
    step: usize,
});

product_struct!(FrozenTypedMemberContractUse, crate::typed::MemberContractUse, {
    origin: crate::resolve::Origin,
    binding: crate::token::Span,
    at: crate::token::Span,
    obligation: usize,
});

product_struct!(FrozenTypedMemberContract, crate::typed::MemberContract, {
    selected: crate::typed::Selected,
    home: crate::resolve::Origin,
    meanings: Vec<crate::types::Type>,
    receiver: crate::types::Type,
    callable: crate::types::Type,
    reads: Vec<crate::typed::MemberContractRead>,
});

product_struct!(FrozenIrUnit, crate::ir::Unit, {
    tables: Rc<core::cell::RefCell<crate::ir::Tables>>,
    written_members: Vec<usize>,
    parameters: Vec<usize>,
    main: Vec<usize>,
    plan: Vec<crate::ir::Entry>,
});

product_struct!(FrozenIrTables, crate::ir::Tables, {
    instantiations: Vec<crate::ir::Instantiation>,
    host_targets: Vec<crate::admission::IndexedTarget>,
    host_uses: Vec<crate::admission::IndexedUse>,
    host_rows: Vec<crate::admission::IndexedRow>,
    host_checked: Vec<crate::typed::DeclaredExpression>,
    resource_cache: crate::value::resource::ResourceCache,
    has_resources: bool,
    namespaces: Vec<String>,
    prelude_namespace: Option<usize>,
    keys: Vec<String>,
    meanings: Vec<crate::ir::Meaning>,
    dispatch: Vec<crate::ir::Dispatch>,
    definitions: Vec<crate::ir::Definition>,
    declarations: Vec<crate::ir::Declaration>,
    modules: Vec<crate::ir::Module>,
    tests: Vec<crate::ir::Test>,
    entries: Vec<crate::ir::Entry>,
    nodes: Vec<crate::ir::Node>,
    slots: Vec<crate::ir::Slot>,
    session_meanings: Vec<Option<crate::ir::Type>>,
    prepared: BTreeMap<usize, crate::ir::Constant>,
});

product_struct!(FrozenIrInstantiation, crate::ir::Instantiation, {
    node: usize,
    target: crate::ir::InstantiationTarget,
    row: Option<(usize, usize)>,
    bindings: Rc<crate::ir::InstantiationBindings>,
});

product_struct!(FrozenIrInstantiationBindings, crate::ir::InstantiationBindings, {
    parameters: Vec<usize>,
    arguments: crate::value::resource::Forest,
});

product_struct!(FrozenIrSlot, crate::ir::Slot, {
    ty: crate::ir::Type,
    parameters: Vec<usize>,
    hidden: Vec<usize>,
    definition: Option<usize>,
    name: Option<(usize, crate::token::Span)>,
});

product_struct!(FrozenIrMeaning, crate::ir::Meaning, {
    resource: bool,
    parameter_kinds: Vec<bool>,
    label: String,
    namespace: usize,
    parameters: Vec<usize>,
    constructors: Vec<crate::ir::Constructor>,
});

product_struct!(FrozenIrConstructor, crate::ir::Constructor, {
    label: String,
    fields: Vec<crate::ir::Field>,
});

product_struct!(FrozenIrField, crate::ir::Field, {
    label: String,
    ty: crate::ir::Type,
});

product_struct!(FrozenIrDefinition, crate::ir::Definition, {
    derived_default: bool,
    namespace: usize,
    label: String,
    span: crate::token::Span,
    parameters: Vec<usize>,
    hidden: Vec<usize>,
    ty: crate::ir::Type,
    body: usize,
    slot: usize,
});

product_struct!(FrozenIrDeclaration, crate::ir::Declaration, {
    namespace: usize,
    index: usize,
    label: String,
    ty: crate::ir::Type,
});

product_struct!(FrozenIrModule, crate::ir::Module, {
    label: String,
    lines: Vec<usize>,
});

product_struct!(FrozenIrTest, crate::ir::Test, {
    parameters: Vec<usize>,
    namespace: usize,
    span: crate::token::Span,
    body: usize,
    self_slot: usize,
});

product_struct!(FrozenIrEntry, crate::ir::Entry, {
    path: Vec<crate::ir::Projection>,
    span: crate::token::Span,
    namespace: usize,
    label: String,
    predicate: crate::ir::Predicate,
    phase: crate::ir::Phase,
    frequency: crate::ir::Frequency,
    reason: crate::ir::Reason,
});

product_enum!(FrozenIrProjection, crate::ir::Projection,
    {
        CaseField { constructor: usize, field: usize },
    },
    {
        Field(v0: usize),
        Part(v0: usize),
        Payload(v0: usize),
    },
    { Element });

scalars!(crate::ir::Frequency);
scalars!(crate::ir::Reason);
product_struct!(FrozenIrNode, crate::ir::Node, {
    namespace: usize,
    span: crate::token::Span,
    ty: crate::ir::Type,
    kind: crate::ir::Kind,
});

product_enum!(FrozenIrKind, crate::ir::Kind,
    {
        Timing { phase: crate::ir::Phase, value: usize },
        Convert { callee: Option<usize>, mode: crate::ir::ConversionMode, from: crate::ir::Type, to: crate::ir::Type, parameter: crate::ir::Predicate, target: crate::ir::Predicate },
        Literal { form: crate::ir::Form, reader: Option<usize> },
        Local { slot: usize, meanings: Vec<crate::ir::Type> },
        Capture { slot: usize, meanings: Vec<crate::ir::Type> },
        Definition { index: usize, meanings: Vec<crate::ir::Type> },
        Derived { kind: crate::ir::Derived, ty: crate::ir::Type },
        Construct { meaning: usize, constructor: usize, fields: Vec<usize> },
        Constructor { meaning: usize, constructor: usize, fields: Vec<usize> },
        Ordering { value: usize, accepted: Vec<usize> },
        Field { value: usize, index: usize },
        Repeat { value: usize, length: crate::ir::Type },
        Dispatch { receiver: crate::ir::Receiver, member: usize },
        Call { callee: usize, slots: Vec<usize>, supplies: Vec<crate::ir::Supply>, defaults: Vec<(usize, usize)>, open: Vec<usize> },
        Function { parameters: Vec<usize>, hidden: Vec<usize>, captures: Vec<usize>, arms: Vec<crate::ir::Arm> },
        If { condition: usize, then_body: usize, else_body: usize },
        Bind { pattern: crate::ir::Pattern, value: usize },
        With { key: usize, value: usize, body: usize },
        Lift { pattern: crate::ir::Pattern, value: usize, body: usize, rebuild: crate::ir::Rebuild },
        Pipe { left: usize, stage: usize },
        Marked { good: bool, left: usize, stage: usize, rebuild: crate::ir::Rebuild },
        Or { mode: crate::ir::Mode, left: usize, right: usize },
        And { mode: crate::ir::Mode, rebuild: Option<crate::ir::Rebuild>, left: usize, right: usize },
        Cast { operation: Option<usize>, row: crate::ir::CastRow, from: crate::ir::Type, to: crate::ir::Type, value: usize },
        Pack { tag: crate::ir::Type, value: usize },
        Enter { entry: usize, value: usize },
    },
    {
        Declared(v0: usize),
        Tuple(v0: Vec<usize>),
        Array(v0: Vec<usize>),
        Block(v0: Vec<usize>),
    },
    {  });

product_struct!(FrozenIrSupply, crate::ir::Supply, {
    spot: usize,
    value: usize,
    element: bool,
});

product_struct!(FrozenIrArm, crate::ir::Arm, {
    span: crate::token::Span,
    patterns: Vec<crate::ir::Pattern>,
    guard: Option<usize>,
    body: usize,
});

product_enum!(FrozenIrForm, crate::ir::Form,
    {
        Whole { negative: bool, magnitude: crate::token::Magnitude, radix: u8, digits: usize },
        Fraction { negative: bool, digits: crate::token::Magnitude, exponent_negative: bool, exponent: crate::token::Magnitude },
    },
    {
        Text(v0: String),
        Bytes(v0: Vec<u8>),
    },
    { Unit });

product_struct!(FrozenIrDispatch, crate::ir::Dispatch, {
    label: String,
    rows: Vec<crate::ir::DispatchRow>,
});

product_struct!(FrozenIrDispatchRow, crate::ir::DispatchRow, {
    input_contract: Option<usize>,
    ty: crate::ir::Type,
    declared_arity: Option<usize>,
    receiver: crate::ir::Type,
    receiver_spot: Option<usize>,
    argument: Option<crate::ir::Type>,
    target: crate::ir::Implementation,
});

product_enum!(FrozenIrImplementation, crate::ir::Implementation,
    {
        Definition { index: usize, meanings: Vec<crate::ir::Type> },
        Derived { kind: crate::ir::Derived, ty: crate::ir::Type },
    },
    {
        Field(v0: usize),
        Declared(v0: usize),
    },
    {  });

product_enum!(FrozenIrReceiver, crate::ir::Receiver,
    {
    },
    {
        Value(v0: usize),
        Meaning(v0: crate::ir::Type),
    },
    {  });

product_struct!(FrozenMirProgram, crate::mir::Program, {
    host_contracts: Option<Rc<crate::admission::Requirements>>,
    tables: Rc<core::cell::RefCell<crate::ir::Tables>>,
    bodies: Vec<crate::mir::Body>,
    receiver_adapters: Vec<crate::mir::ReceiverAdapter>,
    receiver_contexts: Vec<Option<crate::mir::ReceiverContext>>,
    constants: Vec<crate::value::Value>,
    definitions: Vec<Option<usize>>,
    tests: Vec<Option<usize>>,
    inits: Vec<(usize, usize)>,
    globals: Vec<Option<usize>>,
    main: usize,
}, program);

product_enum!(FrozenMirReceiverTarget, crate::mir::ReceiverTarget,
    {
    },
    {
        Definition(v0: usize),
        Declared(v0: usize),
        Derived(v0: crate::ir::Derived),
    },
    {  });

product_struct!(FrozenMirReceiverAdapter, crate::mir::ReceiverAdapter, {
    member: usize,
    row: usize,
    target: crate::mir::ReceiverTarget,
    receiver_spot: usize,
    body: usize,
});

scalars!(crate::mir::ReceiverComparison);
product_struct!(FrozenMirReceiverContext, crate::mir::ReceiverContext, {
    input_contract: Option<usize>,
    input_parameters: Vec<usize>,
    receiver_meaning: usize,
    comparison: crate::mir::ReceiverComparison,
    protocol_result: Option<crate::mir::ReceiverResult>,
});

product_struct!(FrozenMirReceiverResult, crate::mir::ReceiverResult, {
    meaning: usize,
    arity: usize,
});

product_struct!(FrozenMirBody, crate::mir::Body, {
    node: usize,
    arity: usize,
    captures: usize,
    binding: Option<crate::mir::OpenBinding>,
    hidden: Vec<usize>,
    locals: Vec<crate::mir::Local>,
    blocks: Vec<crate::mir::Block>,
});

product_struct!(FrozenMirOpenBinding, crate::mir::OpenBinding, {
    callee_capture: usize,
    open: Vec<usize>,
});

product_struct!(FrozenMirLocal, crate::mir::Local, {
    ty: crate::ir::Type,
    slot: Option<usize>,
});

product_struct!(FrozenMirBlock, crate::mir::Block, {
    statements: Vec<crate::mir::Statement>,
    terminator: crate::mir::Terminator,
    nodes: Vec<usize>,
});

product_enum!(FrozenMirStatement, crate::mir::Statement,
    {
        Store { definition: usize, value: crate::mir::Operand },
        Enter { entry: usize, value: crate::mir::Operand },
        Push { key: usize, value: crate::mir::Operand },
    },
    {
        Assign(v0: usize, v1: crate::mir::Rvalue),
        Charge(v0: Vec<usize>),
        Line(v0: crate::mir::Operand),
    },
    { Pop });

scalars!(crate::mir::Operand);
product_enum!(FrozenMirRvalue, crate::mir::Rvalue,
    {
        Admit { values: [crate::mir::Operand; 2], spot: usize },
        Construct { meaning: usize, constructor: usize, fields: Vec<crate::mir::Operand> },
        Repeat { value: crate::mir::Operand, length: crate::mir::Length },
        Closure { body: usize, captures: Vec<crate::mir::Operand>, meanings: Vec<crate::ir::Type> },
        Wrap { meaning: usize, constructor: usize, value: crate::mir::Operand },
        Cast { row: crate::ir::CastRow, from: crate::ir::Type, to: crate::ir::Type, value: crate::mir::Operand },
        Convert { mode: crate::ir::ConversionMode, predicate: crate::ir::Predicate, value: crate::mir::Operand },
        Pack { tag: crate::ir::Type, value: crate::mir::Operand },
        Native { op: usize, args: Vec<crate::mir::Operand> },
    },
    {
        Use(v0: crate::mir::Operand),
        Tuple(v0: Vec<crate::mir::Operand>),
        Array(v0: Vec<crate::mir::Operand>),
        Field(v0: crate::mir::Operand, v1: usize),
        Length(v0: crate::mir::Operand),
    },
    {  });

scalars!(crate::mir::Length);
product_enum!(FrozenMirTerminator, crate::mir::Terminator,
    {
        Switch { value: crate::mir::Operand, cases: Vec<(usize, usize)>, otherwise: Option<usize> },
        Test { predicate: crate::ir::Predicate, value: crate::mir::Operand, pass: usize, fail: usize },
        Call { callee: crate::mir::Callee, args: Vec<crate::mir::Operand>, meanings: Vec<crate::ir::Type>, dest: usize, target: usize },
    },
    {
        Goto(v0: usize),
    },
    { Return, Unreachable });

product_enum!(FrozenMirCallee, crate::mir::Callee,
    {
        Derived { kind: crate::ir::Derived, ty: crate::ir::Type },
        Dispatch { member: usize, witness: crate::mir::Witness },
    },
    {
        Body(v0: usize),
        Native(v0: usize),
        Host(v0: usize),
        Value(v0: crate::mir::Operand),
    },
    {  });

product_enum!(FrozenMirWitness, crate::mir::Witness,
    {
    },
    {
        Value(v0: crate::mir::Operand),
        Meaning(v0: crate::ir::Type),
    },
    {  });

product_struct!(FrozenDeclDeclarations, crate::decl::Declarations, {
    prelude: crate::decl::Namespace,
    commands: Option<crate::decl::Namespace>,
    modules: Vec<crate::decl::Namespace>,
});

product_struct!(FrozenDeclNamespace, crate::decl::Namespace, {
    name: String,
    module: crate::ast::Module,
    types: Vec<crate::decl::Declared>,
    values: Vec<crate::decl::Declared>,
});

product_struct!(FrozenDeclDeclared, crate::decl::Declared, {
    name: String,
    public: bool,
    kind: crate::decl::Kind,
    span: crate::token::Span,
});

product_enum!(FrozenDeclKind, crate::decl::Kind,
    {
        Type { resource: bool, parameters: usize, opaque: bool, constructors: Vec<String> },
        Function { constraints: usize, spots: Vec<crate::decl::Spot>, result: crate::ast::TypeId },
        Value { ty: crate::ast::TypeId },
        Binding { annotation: Option<crate::ast::TypeId> },
    },
    {
    },
    {  });

product_struct!(FrozenDeclSpot, crate::decl::Spot, {
    name: Option<String>,
    ty: crate::ast::TypeId,
    default: Option<crate::ast::ExprId>,
    span: crate::token::Span,
});

product_struct!(FrozenDocumentationSourceText, crate::documentation::Text, {
    text: String,
    lines: Vec<crate::documentation::Line>,
});

product_enum!(FrozenDocumentationHeaderParameterTarget, crate::documentation::ParameterTarget,
    {
    },
    {
        Named(v0: String),
        Slot(v0: usize),
    },
    {  });

scalars!(crate::documentation::ParameterStyle);
product_struct!(FrozenDocumentationHeaderParameterDocumentation, crate::documentation::ParameterDocumentation, {
    target: crate::documentation::ParameterTarget,
    style: crate::documentation::ParameterStyle,
    text: crate::documentation::Text,
    span: crate::token::Span,
});

product_enum!(FrozenLimitsPlanPlace, crate::limits::Place,
    {
        Field { owner: String, name: String },
    },
    {
        Binding(v0: String),
        Parameter(v0: Option<String>),
        Part(v0: usize),
    },
    { Result, Element, Payload });

product_struct!(FrozenLimitsPlanCheck, crate::limits::Check, {
    role: crate::limits::CheckRole,
    receiving_call: Option<crate::token::Span>,
    value: Option<crate::ast::ExprId>,
    path: alloc::vec::Vec<crate::ir::Projection>,
    target: Option<crate::types::Type>,
    place: crate::token::Span,
    place_kind: crate::limits::Place,
    limit: crate::token::Span,
    phase: crate::limits::Phase,
    reason: crate::limits::Reason,
    frequency: crate::limits::Frequency,
    place_origin: crate::resolve::Origin,
    limit_origin: crate::resolve::Origin,
    name: String,
    test_count: usize,
    known: crate::limits::known::Known,
    gate: bool,
    when_integer: bool,
    owner: Option<String>,
});

product_struct!(FrozenLimitsHoldingHolding, crate::limits::Holding, {
    bits: crate::token::Magnitude,
    needed: crate::token::Magnitude,
});

product_struct!(FrozenAdmissionMember, crate::admission::Member, {
    origin: crate::resolve::Origin,
    owner: Option<crate::types::Type>,
    name: String,
    declaration: crate::token::Span,
    claim: Option<crate::types::Type>,
    provider: bool,
});

product_struct!(FrozenAdmissionSourceExpression, crate::admission::SourceExpression, {
    origin: crate::resolve::Origin,
    module: Rc<crate::ast::Module>,
    value: crate::ast::ExprId,
});

product_struct!(FrozenAdmissionPlace, crate::admission::Place, {
    place: crate::typed::Place,
    ty: crate::types::Type,
    default: Option<crate::admission::SourceExpression>,
});

product_struct!(FrozenAdmissionNamed, crate::admission::Named, {
    module: Rc<crate::ast::Module>,
    shape: crate::typed::Shape,
    parameters: Vec<(bool, Vec<crate::types::Type>, Option<crate::types::Type>)>,
    members: Vec<crate::types::Obligation>,
    predicates: Vec<crate::admission::SourceExpression>,
});

product_struct!(FrozenAdmissionSourceContract, crate::admission::SourceContract, {
    member: crate::admission::Member,
    scheme: crate::types::Scheme,
    places: Vec<crate::admission::Place>,
    self_spot: Option<usize>,
    body: Option<crate::admission::SourceExpression>,
    named: Vec<crate::admission::Named>,
});

product_struct!(FrozenAdmissionContractUse, crate::admission::ContractUse, {
    source: crate::admission::ContractLink,
    callable: crate::types::Type,
    meanings: Vec<crate::types::Type>,
    receiver: Option<crate::types::Type>,
});

product_struct!(FrozenAdmissionIndexedUse, crate::admission::IndexedUse, {
    node: usize,
    origin: crate::resolve::Origin,
    site: crate::admission::UseSite,
    usage: crate::admission::ContractUse,
    callable: crate::ir::Type,
    meanings: Vec<crate::ir::Type>,
});

product_struct!(FrozenAdmissionIndexedTarget, crate::admission::IndexedTarget, {
    origin: crate::resolve::Origin,
    site: crate::token::Span,
    target: crate::ir::Implementation,
});

product_enum!(FrozenAdmissionOperation, crate::admission::Operation,
    {
        Source { node: usize },
        Call { block: usize },
        SelectedRow { block: usize, dispatch: usize, row: usize, receiver: crate::ir::Type, bindings: Vec<(usize, crate::ir::Type)> },
        DynamicRow { dispatch: usize, row: usize, block: usize },
        WalkedRow { dispatch: usize, row: usize, block: usize },
        ReceiverAdapter { dispatch: usize, row: usize },
    },
    {
    },
    {  });

product_struct!(FrozenAdmissionBodyOperation, crate::admission::BodyOperation, {
    usage: usize,
    operation: crate::admission::Operation,
});

product_struct!(FrozenAdmissionBodyRecord, crate::admission::BodyRecord, {
    reference: crate::admission::BodyUse,
    operation: crate::admission::Operation,
});

product_struct!(FrozenAdmissionIndexedRow, crate::admission::IndexedRow, {
    dispatch: usize,
    row: usize,
    usage: crate::admission::ContractUse,
    callable: crate::ir::Type,
    meanings: Vec<crate::ir::Type>,
});

product_struct!(FrozenAdmissionUse, crate::admission::Use, {
    source: usize,
    origin: crate::resolve::Origin,
    site: crate::admission::UseSite,
    callable: crate::types::Type,
    meanings: Vec<crate::types::Type>,
    receiver: Option<crate::types::Type>,
    lowered_callable: crate::ir::Type,
    lowered_meanings: Vec<crate::ir::Type>,
});

product_struct!(FrozenAdmissionRow, crate::admission::Row, {
    dispatch: usize,
    row: usize,
    usage: usize,
});

product_struct!(FrozenAdmissionRequirements, crate::admission::Requirements, {
    sources: crate::admission::Contracts,
    uses: Vec<crate::admission::Use>,
    bodies: Vec<Vec<usize>>,
    operations: Vec<Vec<crate::admission::BodyOperation>>,
    rows: Vec<crate::admission::Row>,
    row_identities: BTreeMap<(usize, usize), crate::ir::DispatchRow>,
    checked: Vec<crate::typed::DeclaredExpression>,
}, drop);

product_struct!(FrozenTypesTypeName, crate::types::TypeName, {
    origin: crate::resolve::Origin,
    name: String,
});

product_enum!(FrozenTypesObligation, crate::types::Obligation,
    {
        Claim { head: crate::types::Type, class: crate::types::Type, dot: crate::token::Span },
        Member { head: crate::types::Type, name: String, ty: crate::types::Type, dot: crate::token::Span },
    },
    {
    },
    {  });

product_struct!(FrozenTypesScheme, crate::types::Scheme, {
    variables: Vec<crate::types::Var>,
    obligations: Vec<crate::types::Obligation>,
    literals: Vec<(crate::types::Type, crate::types::Lit, crate::token::Span)>,
    ty: crate::types::Type,
});

product_struct!(FrozenInferError, crate::infer::Error, {
    span: crate::token::Span,
    reason: crate::infer::Reason,
});

product_struct!(FrozenInferLocal, crate::infer::Local, {
    owner: Option<crate::types::Type>,
    scheme: crate::types::Scheme,
    heads: Option<Vec<crate::infer::Head>>,
});

product_struct!(FrozenCompileAdmissionCallShape, crate::compile::admission::CallShape, {
    block: usize,
    parameters: crate::value::resource::Forest,
    instantiation: Option<crate::ir::Instantiation>,
});

product_struct!(FrozenCompileAdmissionBodyShape, crate::compile::admission::BodyShape, {
    source_node: usize,
    owner: Option<crate::ir::InstantiationTarget>,
    parameters: Vec<usize>,
    creator: usize,
    captures: crate::value::resource::Forest,
    callable: crate::value::resource::Forest,
    roles: Vec<crate::compile::admission::HiddenRole>,
    calls: Vec<crate::compile::admission::CallShape>,
    creations: Vec<((usize, usize), crate::ir::Instantiation)>,
});

product_struct!(FrozenLimitsKnownInteger, crate::limits::known::Integer, {
    negative: bool,
    magnitude: crate::token::Magnitude,
});

product_enum!(FrozenLimitsKnownEnd, crate::limits::known::End,
    {
    },
    {
        Finite(v0: crate::limits::known::Integer),
    },
    { Negative, Positive });

product_struct!(FrozenLimitsKnownRange, crate::limits::known::Range, {
    lo: crate::limits::known::End,
    hi: crate::limits::known::End,
});

scalars!(crate::limits::known::Failure);
product_struct!(FrozenLimitsKnownTake, crate::limits::known::Take, {
    spot: usize,
    parameter: usize,
    feeds: Vec<crate::limits::known::Feed>,
});

scalars!(crate::limits::known::Feed);
