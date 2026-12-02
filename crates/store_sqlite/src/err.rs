//! The one mapping from backend errors to `StoreError`.

use store::StoreError;

/// Any displayable backend error (rusqlite, serde, io) becomes `StoreError::Other`.
pub(crate) fn other(e: impl std::fmt::Display) -> StoreError {
    StoreError::Other(e.to_string())
}

/// A SQLite error met while opening a database. A wrong key or a damaged file
/// (`SQLITE_NOTADB`, `SQLITE_CORRUPT`, wherever in the open it shows up) is
/// `Unreadable`, the one state that may be rebuilt; the rest is `Other`.
pub(crate) fn open_error(e: rusqlite::Error) -> StoreError {
    match &e {
        rusqlite::Error::SqliteFailure(f, _)
            if matches!(
                f.code,
                rusqlite::ErrorCode::NotADatabase | rusqlite::ErrorCode::DatabaseCorrupt
            ) =>
        {
            StoreError::Unreadable
        }
        _ => other(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fail(code: i32) -> rusqlite::Error {
        rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(code), None)
    }

    #[test]
    fn corrupt_and_not_a_database_are_unreadable_anything_else_is_not() {
        assert_eq!(open_error(fail(11)), StoreError::Unreadable); // CORRUPT
        assert_eq!(open_error(fail(26)), StoreError::Unreadable); // NOTADB
        assert!(matches!(open_error(fail(10)), StoreError::Other(_))); // IOERR
        assert!(matches!(open_error(fail(5)), StoreError::Other(_))); // BUSY
        assert!(matches!(open_error(fail(13)), StoreError::Other(_))); // FULL
    }
}
