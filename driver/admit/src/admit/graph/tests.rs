#![expect(
    clippy::too_many_lines,
    reason = "scenario tests and fixture tables read as one script"
)]
mod admit_projection;
mod binding_captures;
mod call_contexts;
mod callback_forwarding;
mod filter_sources;
mod function_guards;
mod guard_carriers;
mod joined_entries;
mod map_sources;
mod native_callbacks;
mod native_results;
mod numeric_witnesses;
mod outcome_proofs;
mod packed_creators;
mod partial_application;
mod prepared_globals;
mod prepared_results;
mod receiver_dispatch;
mod record_defaults;
mod retained_types;
mod returned_callables;
mod root_preflight;
mod support;
