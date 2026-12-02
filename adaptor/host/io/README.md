# fipe-io

Portable native I/O accounting and retained byte ownership. With no features
enabled (the default), the crate provides a checked write cursor, limits and
accounting values. The optional `std` feature adds single-attempt writes,
synchronized accounting books, reservations and shared owner-thread snapshots.
