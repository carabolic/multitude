//! Deterministic, coordination-free primitives for data generation.
//!
//! Everything here is a pure function of a [`Key`] and a position. Any worker can
//! evaluate any part of a dataset and always gets the same answer, on every platform.
//!
//! | Need | Use |
//! |---|---|
//! | independent random value for a row | [`Key::stream`] |
//! | unique keys in random order | [`Permutation`] |
//! | exact number of rows per category, "j-th row in category c" | [`Quota`] |
//! | exact running totals, parent/child fan-out | [`QuotaTree`] |
//!
//! ```
//! use multitude_core::{Key, Quota, QuotaTree};
//!
//! let seed = Key::root(42);
//! // Exactly 60 EU and 40 US customers.
//! let region = Quota::new(seed.child("customer").child("region"), &[60, 40])?;
//! let third_us_customer = region.select(1, 2);
//! assert_eq!(region.category(third_us_customer), 1);
//!
//! // 50 orders with one item, 50 with three: 200 items, known up front.
//! let items = QuotaTree::new(seed.child("order.items"), &[(1, 50), (3, 50)])?;
//! assert_eq!(items.total(), 200);
//! let (order, position) = items.locate(123);
//! assert_eq!(items.offset(order) + position, 123);
//! # Ok::<(), multitude_core::Error>(())
//! ```
//!
//! # Stability
//!
//! The values produced are part of the public contract, identified by
//! [`SEMANTICS_VERSION`]. The golden tests fail if any of them changes.

mod error;
mod hypergeometric;
mod key;
pub mod math;
mod permutation;
mod quota;
mod tree;

pub use error::Error;
pub use key::{Key, Stream};
pub use permutation::Permutation;
pub use quota::Quota;
pub use tree::{Entry, QuotaTree, Scan};

/// Identifies the mapping from keys and positions to values.
///
/// Must be increased by any change that alters generated data.
pub const SEMANTICS_VERSION: u32 = 1;

/// Largest supported number of rows in one sequence (2^48, about 281 trillion).
pub const MAX_ROWS: u64 = 1 << 48;
