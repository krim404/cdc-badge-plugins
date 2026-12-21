//! \file
//! \brief Key-value storage the plugin's records live in (NVS on the badge).

use alloc::vec::Vec;

/// \brief A write the store refused (full or failed).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoreError;

/// \brief Byte values under short string keys.
pub trait Kv {
    /// \brief Value of `key`, `None` when absent or unreadable.
    fn get(&self, key: &str) -> Option<Vec<u8>>;
    /// \brief Stores `val` under `key`.
    fn set(&mut self, key: &str, val: &[u8]) -> Result<(), StoreError>;
    /// \brief Removes `key`; absent keys are fine.
    fn erase(&mut self, key: &str);
}

#[cfg(test)]
pub mod test_support {
    use super::{Kv, StoreError};
    use alloc::collections::BTreeMap;
    use alloc::string::{String, ToString};
    use alloc::vec::Vec;

    /// \brief In-memory store for host tests.
    #[derive(Default)]
    pub struct MemKv(pub BTreeMap<String, Vec<u8>>);

    impl Kv for MemKv {
        fn get(&self, key: &str) -> Option<Vec<u8>> {
            self.0.get(key).cloned()
        }
        fn set(&mut self, key: &str, val: &[u8]) -> Result<(), StoreError> {
            self.0.insert(key.to_string(), val.to_vec());
            Ok(())
        }
        fn erase(&mut self, key: &str) {
            self.0.remove(key);
        }
    }
}
