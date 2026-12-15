//! What opening an encrypted data partition asks of the phone's key
//! service, whichever HAL provides it.

use crate::keystore::Decryptor;
use crate::token::Token;
use anyhow::Result;

pub trait KeyService: Decryptor {
    /// The wrapped form of a storage key, usable by the storage hardware
    /// for this start of the phone.
    fn ephemeral_storage_key(&self, key: &[u8]) -> Result<Vec<u8>>;
    /// Decrypt with the note the secure world wrote when the screen lock
    /// was answered, or none for a key bound to nothing.
    fn decrypt_with_token(&self, blob: &[u8], app_id: &[u8], nonce: &[u8], body: &[u8], token: Option<&Token>) -> Result<Vec<u8>>;
}

#[cfg(target_os = "android")]
impl KeyService for crate::keymint::KeyMint<'_> {
    fn ephemeral_storage_key(&self, key: &[u8]) -> Result<Vec<u8>> {
        crate::keymint::KeyMint::ephemeral_storage_key(self, key)
    }
    fn decrypt_with_token(&self, blob: &[u8], app_id: &[u8], nonce: &[u8], body: &[u8], token: Option<&Token>) -> Result<Vec<u8>> {
        crate::keymint::KeyMint::gcm_decrypt(self, blob, app_id, nonce, body, token)
    }
}

#[cfg(target_os = "android")]
impl KeyService for crate::keymaster4::Keymaster4<'_> {
    fn ephemeral_storage_key(&self, key: &[u8]) -> Result<Vec<u8>> {
        crate::keymaster4::Keymaster4::ephemeral_storage_key(self, key)
    }
    fn decrypt_with_token(&self, blob: &[u8], app_id: &[u8], nonce: &[u8], body: &[u8], token: Option<&Token>) -> Result<Vec<u8>> {
        self.gcm_decrypt_authenticated(blob, app_id, nonce, body, token)
    }
}
