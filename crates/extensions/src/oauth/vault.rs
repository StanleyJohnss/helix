//! Where sign-ins are kept. The service uses one Keychain item per data
//! directory, fixtures use memory and never reach the Keychain.
use std::{path::Path, sync::Mutex};

use anyhow::{Result, anyhow, bail};
use security_framework::passwords;

const SERVICE: &str = "Helix MCP";
const ITEM_NOT_FOUND: i32 = -25300;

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
        passwords::set_generic_password(SERVICE, &self.key, data)
            .map_err(|_| anyhow!("Could not save the MCP sign-in in Keychain."))
    }
}

/// For fixtures and tests.
#[derive(Default)]
pub struct Memory(Mutex<Option<Vec<u8>>>);

impl Vault for Memory {
    fn load(&self) -> Result<Option<Vec<u8>>> {
        Ok(self.0.lock().unwrap().clone())
    }

    fn save(&self, data: Option<&[u8]>) -> Result<()> {
        *self.0.lock().unwrap() = data.map(<[u8]>::to_vec);
        Ok(())
    }
}
