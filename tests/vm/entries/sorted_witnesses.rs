//! Sorted predicates with generic and concrete integer witnesses.
use super::*;

const PREDICATE_WITNESS_GENERIC: &str = "use host\nstep = { (b, Nothing) x => (b, Just x), (b, Just p) x => (if p <= x { b } else { False }, Just x) }\nis_sorted: Ord a => Vec<a> -> Bool = xs => { (b, _) = xs | fold (True, Nothing) step\n b }\ntype Sorted<T: Ord>: Vec<T> where is_sorted self\nkeep: Ord a => Sorted<a> -> Integer = xs => host.after ()\napply = f x => f x\ngo = xs => apply keep xs\ngo (host.items ())\n";
const PREDICATE_WITNESS_CONCRETE: &str = "use host\nstep = { (b, Nothing) x => (b, Just x), (b, Just p) x => (if p <= x { b } else { False }, Just x) }\nis_sorted: Ord a => Vec<a> -> Bool = xs => { (b, _) = xs | fold (True, Nothing) step\n b }\ntype Sorted<T: Ord>: Vec<T> where is_sorted self\nx: Sorted<Integer> = host.items ()\nhost.after ()\n";

#[test]
fn generic_sorted_guard_captures_creator_witnesses() {
    original_sorted_witness_case(PREDICATE_WITNESS_GENERIC, true);
}
#[test]
fn generic_unsorted_guard_refuses_before_after() {
    original_sorted_witness_case(PREDICATE_WITNESS_GENERIC, false);
}
#[test]
fn concrete_sorted_entry_preserves_integer_witnesses() {
    original_sorted_witness_case(PREDICATE_WITNESS_CONCRETE, true);
}
#[test]
fn concrete_unsorted_entry_refuses_before_after() {
    original_sorted_witness_case(PREDICATE_WITNESS_CONCRETE, false);
}
