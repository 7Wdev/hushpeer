//! Store errors. None carries key material or row contents.

use hp_platform::VaultError;

#[derive(Debug)]
#[non_exhaustive]
pub enum StoreError {
    /// The database key does not open the file.
    WrongKey,
    /// A pragma did not read back the required value.
    Config(&'static str),
    /// The file was written by a newer schema than this code knows.
    TooNew { found: u32, known: u32 },
    /// The data directory holds an account (or invite prekeys) from an older version of
    /// Hushpeer, whose keys this version no longer uses (M4c: suite `0x01` retired, owner Q1).
    /// Nothing is converted or deleted; the account must be created again.
    RetiredSuite,
    /// The data directory holds an account from before migration 9 (M5c, blocking): its blocks and
    /// links lack what every own device needs to agree on. Nothing is converted or deleted; the
    /// account must be created again.
    RetiredStore,
    /// A sealed value failed to open, or a stored value has the wrong shape.
    Corrupt(&'static str),
    /// Creating over an existing installation.
    AlreadyExists,
    /// No installation at the path.
    NotFound,
    /// This device left its account (M5a §3.4): `vault.bin` holds no key any more, so nothing in
    /// the directory can be opened again. The files are the user's to delete.
    Left,
    /// A relay-store quota or the total cap was violated (invariant check).
    Quota(&'static str),
    Vault(VaultError),
    Sql(rusqlite::Error),
    Io(std::io::Error),
}

impl StoreError {
    /// The disk (or this user's part of it) is full.
    pub fn is_full(&self) -> bool {
        match self {
            Self::Sql(rusqlite::Error::SqliteFailure(e, _)) => {
                // the WAL's index has an error of its own
                e.code == rusqlite::ErrorCode::DiskFull || e.extended_code == rusqlite::ffi::SQLITE_IOERR_SHMSIZE
            }
            Self::Io(e) => matches!(e.kind(), std::io::ErrorKind::StorageFull | std::io::ErrorKind::QuotaExceeded),
            _ => false,
        }
    }

    /// The storage refused it (a full disk, a file that can't be written or read, a lock): nothing
    /// of the transaction is stored, and the same one can work later. A row that breaks a
    /// constraint, or that can't be read, is none of these.
    pub fn is_storage(&self) -> bool {
        use rusqlite::ErrorCode as C;
        match self {
            Self::Sql(rusqlite::Error::SqliteFailure(e, _)) => {
                matches!(e.code, C::DiskFull | C::SystemIoFailure | C::ReadOnly | C::CannotOpen | C::PermissionDenied | C::DatabaseBusy | C::DatabaseLocked | C::OutOfMemory)
            }
            Self::Io(_) => true,
            _ => false,
        }
    }
}

impl core::fmt::Display for StoreError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Sql(e) => write!(f, "sql: {e}"),
            Self::Io(e) => write!(f, "io: {e}"),
            Self::RetiredSuite => f.write_str(
                "this data directory holds an account from an older version of Hushpeer, whose keys this version no longer uses; create the account again in a new data directory (the old one is left untouched)",
            ),
            Self::RetiredStore => f.write_str(
                "this data directory holds an account from an older version of Hushpeer, which this version can't read; create the account again in a new data directory (the old one is left untouched)",
            ),
            other => write!(f, "{other:?}"),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Sql(e)
    }
}
impl From<std::io::Error> for StoreError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}
impl From<VaultError> for StoreError {
    fn from(e: VaultError) -> Self {
        Self::Vault(e)
    }
}
