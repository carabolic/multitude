use std::fmt;

/// Reasons a primitive cannot be constructed.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// More rows than [`MAX_ROWS`](crate::MAX_ROWS).
    TooManyRows,
    /// The weighted total does not fit into 64 bits.
    TotalOverflow,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::TooManyRows => write!(f, "more than 2^48 rows in one sequence"),
            Error::TotalOverflow => write!(f, "weighted total exceeds 64 bits"),
        }
    }
}

impl std::error::Error for Error {}
