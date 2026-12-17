//! Local Changes: a branch in a clone, read with git.

use std::path::Path;

use redpen_core::local::Checkout;

use crate::{Core, FfiError};

/// A branch in a clone, read as Local Changes.
#[derive(uniffi::Record)]
pub struct LocalChanges {
    pub key: String,
    pub repo: String,
    pub name: String,
    pub base: String,
    pub head: String,
    pub patch: String,
}

#[uniffi::export]
impl Core {
    /// The branch checked out in `folder`, against its base.
    pub fn local_changes(&self, folder: String) -> Result<LocalChanges, FfiError> {
        let checkout = Checkout::open(Path::new(&folder))?;
        Ok(LocalChanges {
            key: checkout.key(),
            name: checkout.name(),
            patch: checkout.diff()?,
            repo: checkout.repo,
            base: checkout.base,
            head: checkout.head,
        })
    }
}
