//! Where sign-ins are kept. The service uses one Keychain item per data
//! directory, fixtures use memory and never reach the Keychain.
use std::{path::Path, sync::Mutex};

use anyhow::{Result, anyhow, bail};
use security_framework::passwords;

const SERVICE: &str = "Helix MCP";
const ITEM_NOT_FOUND: i32 = -25300;
// Cancelled, wrong password, and the same two from Authorization Services.
const DENIED: [i32; 4] = [-128, -25293, -60006, -60005];

/// The owner turned a prompt down. Asking again on its own would be a nuisance.
#[derive(Debug)]
pub struct Denied;

impl std::fmt::Display for Denied {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Access to the Keychain was denied.")
    }
}

impl std::error::Error for Denied {}

pub trait Vault: Send + Sync {
    fn load(&self) -> Result<Option<Vec<u8>>>;
    /// None removes the stored item.
    fn save(&self, data: Option<&[u8]>) -> Result<()>;
}

pub struct Keychain {
    key: String,
}

impl Keychain {
    pub fn new(root: &Path) -> Self {
        Self {
            key: crate::digest(root.as_os_str().as_encoded_bytes()),
        }
    }
}

impl Vault for Keychain {
    fn load(&self) -> Result<Option<Vec<u8>>> {
        match passwords::get_generic_password(SERVICE, &self.key) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.code() == ITEM_NOT_FOUND => Ok(None),
            Err(_) => bail!("Could not read MCP sign-ins from Keychain."),
        }
    }

    fn save(&self, data: Option<&[u8]>) -> Result<()> {
        let Some(data) = data else {
            return match passwords::delete_generic_password(SERVICE, &self.key) {
                Err(e) if e.code() != ITEM_NOT_FOUND => {
                    bail!("Could not remove the MCP sign-in from Keychain.")
                }
                _ => Ok(()),
            };
        };
        passwords::set_generic_password(SERVICE, &self.key, data).map_err(|e| {
            const FAILED: &str = "Could not save the MCP sign-in in Keychain.";
            if DENIED.contains(&e.code()) {
                anyhow!(Denied).context(FAILED)
            } else {
                anyhow!(FAILED)
            }
        })
    }
}

/// For fixtures and tests.
#[derive(Default)]
pub struct Memory(Mutex<Option<Vec<u8>>>);

impl Vault for Memory {
    fn load(&self) -> Result<Option<Vec<u8>>> {
        Ok(self
            .0
            .lock()
            .map_err(|_| anyhow!("Could not read the in-memory MCP sign-ins."))?
            .clone())
    }

    fn save(&self, data: Option<&[u8]>) -> Result<()> {
        *self
            .0
            .lock()
            .map_err(|_| anyhow!("Could not update the in-memory MCP sign-ins."))? =
            data.map(<[u8]>::to_vec);
        Ok(())
    }
}
