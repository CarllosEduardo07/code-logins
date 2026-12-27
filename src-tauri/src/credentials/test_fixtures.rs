//! Setup shared by the tests of this module's files.

use std::path::{Path, PathBuf};

use super::store::CredentialStore;
use super::types::{StoreHost, GUI_SECURITY_SERVICE};
use crate::paths::Platform;

pub(super) struct TestHost {
    pub(super) platform: Platform,
    pub(super) credentials_dir: PathBuf,
}

impl StoreHost for TestHost {
    fn platform(&self) -> Platform {
        self.platform
    }
    fn credentials_dir(&self) -> PathBuf {
        self.credentials_dir.clone()
    }
    fn keychain_service(&self) -> &str {
        GUI_SECURITY_SERVICE
    }
}

pub(super) fn file_backed_store(dir: &Path) -> CredentialStore<TestHost> {
    CredentialStore::new(TestHost {
        // Any non-macOS platform forces the file-only backend, which is
        // exactly what's testable without a real Keychain.
        platform: Platform::Linux,
        credentials_dir: dir.to_path_buf(),
    })
}

// The scheme this process's file backend actually applies:
// `wrap_platform_bytes` only special-cases `cfg(windows)`, so on macOS a
// *file*-backed write is always `Plain` (there is no macOS file-crypto
// primitive among this crate's dependencies) even though
// `protection_scheme()` reports `Keychain` for the platform overall.
pub(super) fn expected_file_backend_scheme() -> &'static str {
    if cfg!(windows) {
        "dpapi"
    } else {
        "plain"
    }
}
