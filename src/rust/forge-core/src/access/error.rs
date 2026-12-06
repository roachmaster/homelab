//! Authentication and route-grant construction errors.

#[derive(Debug, Eq, PartialEq)]
pub enum AuthenticationError<E> {
    Verification(E),
    InvalidIdentity,
    Expired,
}

#[derive(Debug, Eq, PartialEq)]
pub enum GrantError {
    InvalidIdentity,
    DuplicateRoute,
}
