catalogue! {
    SPOTS: "TYP001", "type.spots", Type,
        "The parameter list breaks a naming, flag or receiver-order rule.",
        "Parameter names must be unique. Bool parameters need distinct \
         initial letters for short flags, and a supplied member's self \
         parameter must come last.",
        "Rename conflicting parameters, for example long and recursive \
         instead of long and links. Put self after the other parameters of a \
         supplied member.";

    TYPE_DEPTH: "TYP002", "type.type-depth", Limit,
        "The inferred type exceeds the nesting limit.",
        "Nested containers and function arrows add levels to a type. Even \
         separate bindings can keep wrapping the previous type until the \
         checker reaches its bound.",
        "Flatten deeply nested data, stop adding a container at each step, \
         or group related parameters of a long function into a record.";

    CALL_READING: "TYP003", "type.call-reading", Type,
        "The other reading of this call passes a preliminary argument check.",
        "With a space, f (a, b) passes one tuple. Without a space, f(a, b) \
         passes two arguments. The checker tried the alternative against the \
         parameters without checking all constraints or the result context.",
        "Try f(a, b) for two arguments or f ((a, b)) for one tuple. Check \
         the argument types, required claims and result type. If f needs two \
         values of an empty record type T, write f(T {}, T {}).";

    MISMATCH: "TYP004", "type.mismatch", Type,
        "The types required here do not agree.",
        "A value or pattern must fit its context. Arms must take the same \
         number of inputs and produce compatible results. An array's length \
         is part of its type.",
        "Compare the expected and actual types. Correct the value, pattern \
         or annotation, or align the arm heads. For varying lengths use a \
         Vec. Convert a bound Integer array a with to<Vec<Integer>> a.";

    OCCURS: "TYP005", "type.occurs", Type,
        "Inference would require a type to contain itself.",
        "Unifying the types would make a type variable equal to a type \
         containing that same variable. For example, x x asks x to be both a \
         function and its own argument.",
        "Separate the function and its input, as in apply = f x => f x. \
         Check recursive calls for an extra layer of wrapping around an \
         argument.";

    UNKNOWN_FAMILY: "TYP006", "type.unknown-family", Type,
        "The checker needs the type of this bracket or left operand.",
        "Outcome brackets in expressions and patterns need Maybe or Result. \
         Marked pipes also accept Either. The operators || and && accept Bool \
         for logic and Maybe or Result for outcome handling.",
        "Annotate the input, as in f: Bool -> Bool = x => x || True. Give a \
         bracket a type, as in m: Maybe<Integer> = [:1], or use a constructor \
         such as Just 1.";

    NOTHING_PAYLOAD: "TYP007", "type.nothing-payload", Type,
        "The missing side of Maybe cannot carry a value.",
        "The [!] side of Maybe represents Nothing, which has no payload. A \
         failure with a value needs a type that can store it.",
        "Write [!] or Nothing for absence. To carry an explanation, use a \
         Result with an error type and write Err \"missing\".";

    OUTCOME_TEXT: "TYP008", "type.outcome-text", Type,
        "An outcome cannot enter a string or byte vector directly.",
        "A Maybe, Result or Either still represents a choice of sides. A \
         String or Vec<U8> place cannot select a payload to convert to text \
         or bytes for you.",
        "Handle the possible sides first. For m of type Maybe<String>, write \
         m || \"none\". For Either, match Left and Right to produce text.";

    NO_FIELD: "TYP009", "type.no-field", Name,
        "The receiver type does not provide this field or member here.",
        "A selection such as x.y must be valid for the receiver's type. An \
         explicit generic signature must justify the selection for every \
         allowed input, even if a particular caller supplies the field.",
        "Check the receiver type and spelling. Accept a concrete record with \
         the field, or declare the requirement, as in f: a.y: Integer => a -> \
         Integer = x => x.y.";

    CLAIM_BLOCK: "TYP010", "type.claim-block", Type,
        "A type declaration, type use or claim is invalid.",
        "The detail identifies the rule for type arguments, bases, \
         constraints or claim implementations. A claim block must match the \
         requirements listed for its owner. Written out to its last name, one \
         base may have 16384 names and all bases of one check 262144.",
        "Match the declared type argument count, break cyclic bases and give \
         a single base a limit, as in type PortId: Integer where self >= 0. \
         Use member limits in constraints. For a claim, provide each required \
         member once by derivation or a compatible implementation. Put \
         unrelated members in a plain impl.";

    MISSING_CLAIM: "TYP011", "type.missing-claim", Type,
        "No ready claim matches this operation.",
        "The required claim must be available with compatible arguments. \
         Listing a claim does not by itself supply an implementation or \
         satisfy the bounds for deriving one.",
        "Implement a pending claim, satisfy its derivation bounds or use an \
         operand accepted by the existing claim. For type P { x: Integer }, \
         write P 1 to construct the record without a Literal claim.";

    MISSING_MEMBER: "TYP012", "type.missing-member", Name,
        "The required member is unavailable in this form.",
        "An operation may require a member the type lacks. A generic bound \
         can also provide a member on Self that cannot be selected through a \
         value.",
        "Check the operator, member name and receiver type. For integer \
         addition use 1 + 2 because ++ requires concat. Access a type member \
         through a suitable type, as in Integer.zero, or pass the value \
         separately to generic code.";

    NO_COMMON_MEANING: "TYP013", "type.no-common-meaning", Type,
        "No default type reads all these literal forms.",
        "The literals share one inferred type. Different forms, such as a \
         whole number and text in two branches, can rule out every default \
         choice.",
        "Use compatible literals or convert the values to one type. If a \
         type such as Tag implements Literal for all the forms, annotate the \
         binding with that type, as in u: Tag = if True { 1 } else { \"ok\" \
         }.";

    NOT_A_FUNCTION: "TYP014", "type.not-a-function", Type,
        "This name or expression cannot be used here as a value or function.",
        "A module names a namespace. A call or pipeline stage that receives \
         an argument needs a function that can accept it.",
        "Select an exported value from the module, as in cli.args after use \
         cli. For a call or pipe, check the callee and whether an earlier \
         call already returned the value. Remove the extra call or supply a \
         function.";

    NOT_RECORD: "TYP015", "type.not-record", Type,
        "The brace expression or pattern needs a record or sum constructor.",
        "Braces use the layout of a record or a sum constructor. A scalar \
         type such as Integer has no such layout.",
        "Choose the appropriate constructor and use its declared fields. For \
         a scalar, write n: Integer = 1 for a binding or bind the input \
         directly, as in f: Integer -> Integer = n => n.";

    RESOURCE_IN_FILE: "TYP016", "type.resource-in-file", Type,
        "A file module supplies a host resource declaration.",
        "Resource identities must come from registered host declarations. A \
         script file cannot introduce one, even through another module's \
         field or signature.",
        "Move the resource declaration to a registered host module and \
         import that module. Use an ordinary record for data that needs no \
         host identity.";

    CONVERSION: "TYP017", "type.conversion", Type,
        "The checker cannot select a unique conversion or overloaded member.",
        "The receiver or target type and the input type must identify one \
         matching candidate. Conversions do not chain.",
        "Check the listed argument types. For an overloaded operator, supply \
         a matching operand. For example, if P supports Mul<Integer>, try i: \
         Integer = 1 before p * i. For a conversion, specify the target and \
         annotate the input. If P implements From<Integer>, write x: Integer \
         = 1 followed by to<P> x.";

    CONFLICTING_CONVERSION: "TYP018", "type.conflicting-conversion", Name,
        "Two conversion declarations accept the same source meaning.",
        "For a given target and source meaning there can be only one \
         conversion. From and TryFrom for that pair conflict even if their \
         result types differ.",
        "Keep From for a total conversion or TryFrom for one that can fail. \
         Give any additional operation a separate name.";

    EXTRA_ARGUMENT: "TYP019", "type.extra-argument", Type,
        "The call supplies too many positional arguments.",
        "The checker can flag several trailing operands together, even if \
         the first would fit alone.",
        "Count unfilled parameters of the current call, skipping known Bool \
         slots. Then count arguments applied directly to a returned function, \
         including Bool. Remove only the surplus at the end. If one tuple is \
         expected, write f ((a, b)).";

    IF_WITHOUT_ELSE: "TYP020", "type.if-without-else", Type,
        "An if without else has a value-producing body.",
        "Without an else branch the expression must yield () whether the \
         condition is true or false. Appending () still leaves the preceding \
         value unused.",
        "Add a compatible else branch, as in if ready { 1 } else { 0 }. For \
         a unit result, use a unit-valued operation or discard the value \
         explicitly, as in if ready { _ = 1 }.";

    LITERAL_APPLIED: "TYP021", "type.literal-applied", Type,
        "A literal appears in function position.",
        "A spaced operand, an adjacent argument list or a flag can form a \
         call. A literal cannot take arguments.",
        "Insert the intended operator, as in 2 * 3, or put the function \
         before the literal, as in f 2.";

    POSITIONAL_BOOL: "TYP022", "type.positional-bool", Type,
        "A Bool parameter remains open in this call.",
        "Positional operands skip known Bool slots in the current parameter \
         list. A slot of unknown type can accept a Bool. Extra operands \
         applied directly to a returned function in the same call also go by \
         position.",
        "For a parameter named flag, use -flag for True or -flag=False for \
         False. To supply the last open slot, pipe the value in, as in True | \
         f.";

    NON_BOOL_CHAINING: "TYP023", "type.non-bool-chaining", Type,
        "A chained flag contains a non-Bool option or an attached value.",
        "A chain expands into individual Bool flags using their initial \
         letters. Each flag in the chain supplies True and takes no operand.",
        "Split the chain into separate flags. Give any valued option its own \
         operand, as in f -long -path input.";

    DEFAULT: "TYP024", "type.default", Type,
        "A parameter or field default could not be checked.",
        "A default must use names in scope at its declaration and produce a \
         value of the required type. It can refer to earlier parameters or \
         fields and module-level names.",
        "Check the names and result type in the default. For an Integer \
         default, write (x = 1) in an arm head, x: Integer = 1 in a record or \
         (x: Integer = 1) in a host signature.";

    DECLARATION_VALUE: "TYP025", "type.declaration-value", Type,
        "The checker could not validate a declaration or load its implementation.",
        "A referenced value may need a checked body before it can be used. \
         An imported constructor can be unavailable because another \
         declaration in its file failed, even if the constructor itself is \
         valid.",
        "Check the defining module for other errors first. For a host or \
         prelude declaration, check names, dependencies, parameter count and \
         the body's type against the signature.";

    UNKNOWN_SPOT: "TYP026", "type.unknown-spot", Name,
        "The flag does not name a parameter of this call.",
        "Named arguments must identify a declared parameter or use supported \
         shorthand. A function type alone need not retain the parameter names \
         of a particular function.",
        "Check the callee and its parameter names. For an Integer parameter \
         named x, write f -x 1. Use a positional operand if the non-Bool \
         parameter has no name.";

    FLAG_OPERAND: "TYP027", "type.flag-operand", Type,
        "A non-Bool flag is missing its operand.",
        "A valued flag needs an attached operand or the next positional \
         operand. Another flag does not supply that value.",
        "Put the operand immediately after the flag, as in f -x 1, or attach \
         it without spaces, as in f -x=1.";

    DUPLICATE_SUPPLY: "TYP028", "type.duplicate-supply", Name,
        "The same parameter is supplied more than once.",
        "Each parameter can be supplied only once. Repeated flags, a \
         shorthand and its full name, or overlapping chains can select the \
         same parameter. A receiver can also supply self.",
        "Keep one supply per parameter. In p.f the receiver already supplies \
         self, so remove an explicit -self p. Replace repeated flags such as \
         f -x 1 -x 2 with f -x 2 if the second value is intended.";

    FILLED_SPOT: "TYP029", "type.filled-spot", Type,
        "The stage has no open parameter for the piped input.",
        "A pipe supplies a value or selected payload to the current call \
         before any returned function is applied. A receiver can already fill \
         self.",
        "If the call returns the function you want, group the call, as in \
         True | (g 9). Otherwise omit the argument the pipe should supply, or \
         use the completed expression directly if no input is needed.";

    OPEN_SPOT: "TYP030", "type.open-spot", Type,
        "The missing side of Maybe needs a complete value.",
        "Nothing carries no payload, so |! on a Maybe cannot supply a \
         function argument. On a miss a plain result is discarded and the \
         outcome stays Nothing.",
        "Use a complete expression on the right. For m of type \
         Maybe<Integer>, write m |! (Just 0) to replace a miss with another \
         Maybe or m || 0 to obtain an Integer.";

    NEEDS_MAYBE_OR_RESULT: "TYP031", "type.needs-maybe-or-result", Type,
        "The left operand does not support fallback or sequencing.",
        "The operators || and && accept Bool for logic and Maybe or Result \
         for outcome handling. Either and ordinary values do not support \
         these operators.",
        "Use a Bool condition for logic or supply a Maybe or Result, as in m \
         || 0 for Maybe<Integer>. Match Left and Right explicitly for \
         Either.";

    NEEDS_OUTCOME: "TYP032", "type.needs-outcome", Type,
        "A marked pipe needs an outcome on its left.",
        "The operators |: and |! select sides of Maybe, Result or Either. An \
         ordinary value has no outcome side to select.",
        "Use a plain pipe for an ordinary value, as in 1 | f. For an \
         outcome, apply the stage to the intended side, as in (Just 1) |: f.";

    NOT_YET_CHECKED: "TYP033", "type.not-yet-checked", Type,
        "This parsed form has no supported typing rule.",
        "The parser can preserve syntax for which the checker cannot assign \
         a type, such as an unsupported literal suffix.",
        "Replace the form with a supported expression. For a numeric width, \
         use an annotation such as n: I64 = 42.";

    DISCARDED: "TYP034", "type.discarded", Type,
        "A value is discarded inside a body.",
        "Only the last line supplies the body's result. Earlier expression \
         lines must have type () so a computed value cannot be lost \
         accidentally.",
        "Use the value in a later line, move the expression to the end, or \
         explicitly discard it with _ = expression.";

    MISSING_FIELD: "TYP035", "type.missing-field", Name,
        "A brace construction is missing a required field.",
        "A record field can use a declared default or an available default \
         for its type. A sum constructor's payload field needs its own \
         declared default to be omitted.",
        "Supply the field by name, as in Move { yes: False }, or declare a \
         field default, as in Move(yes: Bool = False) inside a sum type.";

    OUT_OF_RANGE: "TYP036", "type.out-of-range", Type,
        "An integer literal exceeds the range of its target type.",
        "The target cannot represent a number of this magnitude. For a \
         floating-point target, the integer is beyond the available exponent \
         range.",
        "Use Integer to keep a large whole number, choose a type with \
         sufficient range, or reduce the magnitude before writing the \
         literal.";

    NOT_EXACT: "TYP037", "type.not-exact", Type,
        "The checker could not establish an exact literal at this type.",
        "An integer place requires a whole number. A very large decimal \
         shift can prevent the checker from verifying this even for zero. A \
         float may lack the precision to represent a large integer exactly.",
        "Write a whole number directly, for example 0 for 0e-4097. Use a \
         fractional type for a fraction, as in x: F64 = 1.5. Keep large whole \
         numbers as Integer when every bit matters.";

    NO_BRACKET_FORM: "TYP038", "type.no-bracket-form", Type,
        "The expected type has no outcome bracket form.",
        "In expressions and patterns, [:...] and [!...] select sides only \
         for Maybe or Result. Either uses its own constructors.",
        "For an ordinary type use a plain expression or pattern, as in x: \
         Integer = 1 for a binding or x => x for an identity arm. For Either \
         use Left or Right with a payload.";

    FAMILY_CLASH: "TYP039", "type.family-clash", Type,
        "The fallback combines incompatible outcome types.",
        "An outcome fallback with || needs another outcome of the same \
         family or a value matching the success payload type. That payload \
         may itself be an outcome.",
        "For Maybe<Integer> use m || (Just 0) to keep a Maybe or m || 0 for \
         an Integer. For Maybe<Result<Integer, String>> a fallback such as m \
         || (Ok 0) matches the whole payload.";

    NO_PAYLOAD: "TYP040", "type.no-payload", Type,
        "The pattern gives a payload to a constructor with no fields.",
        "A constructor pattern can bind only fields that the constructor \
         carries. A fieldless constructor has nothing to bind.",
        "Remove the payload pattern. For example, match Nothing on its own \
         and use Just x for the side that carries a value.";

    MISSING_PAYLOAD: "TYP041", "type.missing-payload", Type,
        "An outcome bracket is missing its payload.",
        "An empty side can stand for a unit payload or for absence in Maybe. \
         The selected side here carries a value of the type shown.",
        "Put the value inside the bracket, as in m: Maybe<Integer> = [:1]. \
         For a Result with a String error, write [!\"missing\"] on the error \
         side.";

    LIMIT: "TYP042", "type.limit", Limit,
        "A requirement of the type or check could not be met.",
        "The detail identifies the condition the checker rejected or could \
         not prove. This can be a value restriction, a rule on type \
         arguments, a timing requirement or incomplete pattern coverage.",
        "Address the reported condition. For example, use x: U8 = 255 for an \
         in-range value, supply missing type arguments, or add an arm for an \
         uncovered case.";

    AMBIGUOUS: "TYP043", "type.ambiguous", Type,
        "The checker cannot resolve a type requirement or array length.",
        "A requirement can lack an input type, a constraint can mention a \
         variable absent from the signature, or a known length sum can leave \
         its terms undetermined.",
        "Annotate empty collections, as in xs: Vec<Integer> = []. Remove \
         unused constraints or use their variables in the signature. Fix \
         enough length terms to determine the rest or use one parameter, as \
         in [Integer; n].";

    GENERIC_VALUE: "TYP044", "type.generic-value", Type,
        "A value runs a test on a type that is still generic.",
        "The binding evaluates its value once. A test during that evaluation \
         needs a specific type, which later uses of the binding cannot supply \
         in time.",
        "Fix the type parameter on the binding itself, for example b: \
         P<Bool> = P u when the test needs a concrete argument for P.";

    IMPORT_CYCLE: "TYP045", "type.import-cycle", Name,
        "An import cycle prevents checking a file or its dependencies.",
        "While checking an imported file the checker followed a chain of \
         imports that reached the same module twice. The highlighted value \
         can be outside that cycle.",
        "Follow use declarations in the imported modules until a module \
         repeats. Remove an import in that cycle or move shared definitions \
         into an independent module.";

    PRIVATE_MEMBER: "TYP046", "type.private-member", Name,
        "The receiver's member is private to its defining module.",
        "An instance of a public type can have implementation members that \
         are visible only where the type is defined.",
        "Call a public member of the receiver or a public function of its \
         module. If you own the type, mark the intended public member pub in \
         its impl.";

    PRIVATE_FIELD: "TYP047", "type.private-field", Name,
        "The receiver's record field is private.",
        "A field declared without pub can be read only inside the module \
         defining the record, even when the record itself is public.",
        "Read the data through a public member. If the field is intended to \
         be public, declare it with pub in the record definition.";

    NO_CONSTRUCTOR: "TYP048", "type.no-constructor", Name,
        "A private field prevents this form of external construction.",
        "Raw braces cannot supply private fields outside the defining \
         module. The derived constructor is available there only if every \
         private field has a default.",
        "Use the type's public written constructor if available, for example \
         pkg.R 3 instead of pkg.R {} when it takes one integer. Otherwise use \
         a public factory or provide a default in the defining module.";
}
