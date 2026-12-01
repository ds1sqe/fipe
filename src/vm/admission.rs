//! Pure bounded access to the existing VM type operations.
mod aggregates;
mod body_contexts;
mod call_contracts;
mod closures;
mod default_plans;
mod invocation_shape;
mod local_values;
mod machine_hooks;
mod native_members;
mod native_tables;
mod outputs_receivers;
mod pending_sites;
mod prepared_programs;
mod prototype;
mod references;
mod retained_call;
mod transfer_state;
mod type_utilities;
mod walked_rows;
mod witnesses;

use super::{
    borrowed_input_spot, calls, defaults, dispatch, fits, globals, merge,
    natives, pending, release_program, resource, step, BodyFrame, Fault, Frame,
    Input, Machine, Natives, Return, Stop,
};
use aggregates::context_witnesses;
use aggregates::record_field_types;
pub use aggregates::{
    aggregate_operands, aggregate_schema, packed_source_link,
};
pub use aggregates::{
    constructed_fields, outcome_copy_schema, outcome_passthrough,
};
pub use aggregates::{hidden_witness, repeat_length, HiddenUse};
use aggregates::{sequence_element, unchanged_record_fields};
pub use body_contexts::emitted_body_context;
use body_contexts::{
    apply_instantiation, extend_parameters, initial_body_context,
    normalize_projected, project_context,
};
use body_contexts::{instantiation_parameters, project_record};
pub use call_contracts::{
    call_context, call_contract, native_callback, native_default,
};
use call_contracts::{checked_native, invocation_context};
#[cfg(test)]
pub use closures::closure_callable;
use closures::closure_meanings;
pub use closures::root_application;
pub use closures::visit_closure_parts;
pub use closures::{closure_context, invocation_callable};
use closures::{specialize_meanings, SpecializationError};
#[cfg(test)]
use default_plans::classify_default_leaf;
#[cfg(test)]
pub use default_plans::default_leaf_output;
pub use default_plans::{
    default_output_type, default_part_plan, default_target,
    native_default_output, DefaultLeafEvidence, DefaultPartKind, DefaultTarget,
};
use default_plans::{row_target, selected_row_references};
pub use invocation_shape::InvocationShape;
use local_values::record_parts;
pub use local_values::{
    callable_expectation, input_application, local_context, parameter_type,
    preflight_value, primitive_local,
};
pub use local_values::{switch_aggregate_key, switch_value_key};
pub(super) use machine_hooks::project_frame;
#[cfg(test)]
pub use machine_hooks::visit_environment;
pub use machine_hooks::{
    evaluate_prepared, install_meter, install_shapes, visit_values,
};
pub use native_members::{
    native_callback_shape, native_members, statement_code, terminator_code,
    NativeMembers, SiteCode,
};
pub use native_tables::{
    checked_native_table, checked_natives, checked_prelude, has_checked_native,
    install_native_table, install_natives, install_prelude, prelude_indices,
    routed_members, walked_labels, withdraw_installed,
};
pub use outputs_receivers::{
    constructed_pair, constructed_receiver, constructor_globals,
    filtered_output_element, known_global, mapped_output_fields,
    may_initialize, native_record_output_fields, native_record_output_leaf,
    native_record_output_value, reads_global, receiver_openings,
    remaining_invocation, supplied_context,
};
#[cfg(test)]
pub use pending_sites::replace_pending_result;
pub use pending_sites::{
    external_projection, external_site_result, pending_projection,
    pending_result_fits, pending_scalar, pending_shape, pending_site,
    scalar_transport, stop_ready, waiting,
};
#[cfg(test)]
pub use prepared_programs::{begin_installed, run_installed};
pub use prepared_programs::{
    begin_installed_with_input, begin_retained_call, input_spot,
    prepare_program, prepare_root, queue_retained_data, take_retained_data,
    PreparedProgram,
};
use references::GenerationReferences;
pub use references::ReferenceOrigins;
use references::References;
pub use references::{program_generation_references, program_references};
pub(super) use retained_call::RetainedCall;
pub use transfer_state::{
    idle, transfer_check_coverage, transfer_dependencies, transfer_global,
    transfer_idle, transfer_install, transfer_pending_initializers,
    transfer_shapes, transfer_state, transfer_value_generations,
};
pub use type_utilities::{
    bound_type, copy_predicate, copy_type, predicates_equal, project_type,
    types_equal,
};
pub use walked_rows::{
    dispatched_adapter_context, nested_comparisons, opaque_meaning,
    protocol_body_context, sum_zero_target, walked_comparison, walked_row,
    DispatchedRow, WalkedComparison, WalkedMember,
};
pub use witnesses::{
    concrete_type, entry_witnesses, guard_test_contexts, inspect_typed,
    predicate_test_contexts, site_witnesses, test_contexts, value_references,
    visit_typed, TestReach,
};
use witnesses::{
    predicate_references, type_references, type_references_using,
    value_reference, visit_predicate_tests_using,
};

use crate::{
    admission::producer::Space,
    ir::{self, Type},
    meter::{transfer::TransferMeter, RunBound, RunMeter},
    value::resource::Forest,
};
use alloc::rc::Rc;
pub use prototype::Prototype;
use prototype::{ProofStep, PrototypeNamespace};

#[expect(
    clippy::redundant_pub_crate,
    reason = "the re-exported item is pub(crate), so `pub use` is E0365"
)]
pub(crate) use super::natives::CheckedNativeError;

#[cfg(test)]
#[path = "admission_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "admission_environment_tests.rs"]
mod environment_tests;

#[cfg(test)]
#[path = "admission_dag_tests.rs"]
mod dag_tests;

#[expect(
    clippy::redundant_pub_crate,
    reason = "the re-exported item is pub(crate), so `pub use` is E0365"
)]
pub(crate) use super::natives::Callback as NativeCallback;

#[expect(
    clippy::redundant_pub_crate,
    reason = "the re-exported item is pub(crate), so `pub use` is E0365"
)]
pub(crate) use crate::value::structural::DefaultLeaf;

#[cfg(test)]
#[path = "admission_transfer_initializer_tests.rs"]
mod transfer_initializer_tests;

#[cfg(test)]
#[path = "admission_closure_context_tests.rs"]
mod closure_context_tests;

#[cfg(test)]
#[path = "admission_code_reference_tests.rs"]
mod code_reference_tests;

#[cfg(test)]
#[path = "admission_call_context_tests.rs"]
mod call_context_tests;

#[cfg(test)]
#[path = "admission_instantiation_scope_tests.rs"]
mod instantiation_scope_tests;

#[cfg(test)]
#[path = "admission_generic_guard_context_tests.rs"]
mod generic_guard_context_tests;

#[cfg(test)]
#[path = "admission_prototype_conversion_tests.rs"]
mod prototype_conversion_tests;

#[cfg(test)]
#[path = "admission_numeric_projection_tests.rs"]
mod numeric_projection_tests;

#[cfg(test)]
#[path = "admission_packed_inspection_tests.rs"]
mod packed_inspection_tests;

#[cfg(test)]
#[path = "admission_proof_replay_tests.rs"]
mod proof_replay_tests;

#[cfg(test)]
#[path = "admission_receiver_opening_tests.rs"]
mod receiver_opening_tests;

#[cfg(test)]
#[path = "admission_pending_proof_tests.rs"]
mod pending_proof_tests;

#[cfg(test)]
#[path = "admission_prepared_program_tests.rs"]
mod prepared_program_tests;

#[cfg(test)]
#[path = "admission_generation_reference_tests.rs"]
mod generation_reference_tests;

#[cfg(test)]
#[path = "admission_default_leaf_authority_tests.rs"]
mod default_leaf_authority_tests;

/// A hidden length must be a `Number` meaning that fits `u64` and `usize`.
/// No checked source reaches a wrong one: an `Executable` cannot be forged,
/// and a length-generic default fails to compile before admission (see the
/// freeze report), so the boundary is exercised here directly.
#[cfg(test)]
#[path = "admission_hidden_length_tests.rs"]
mod hidden_length_tests;

/// The receiver and protocol-result callable roles (C4) beside the length
/// role: the one check refuses a wrong role record, a wrong position, an
/// out-of-range index and a wrong witness kind. As with lengths, an
/// `Executable` cannot be forged, so the private boundary is tested here.
#[cfg(test)]
#[path = "admission_hidden_role_tests.rs"]
mod hidden_role_tests;

#[cfg(test)]
#[path = "admission_outcome_field_tests.rs"]
mod outcome_field_tests;
