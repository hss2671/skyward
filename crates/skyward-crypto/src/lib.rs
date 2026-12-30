pub mod encryption;
pub mod fde;
pub mod fscrypt;
pub mod gatekeeper;
pub mod keymaster3;
pub mod keymaster4;
pub mod keystore;
pub mod locksettings;
pub mod refused;
pub mod sharedsecret;
pub mod token;
pub mod user;
pub mod weaver;

#[cfg(any(target_os = "android", test))]
mod plain;

#[cfg(target_os = "android")]
pub mod data;
#[cfg(target_os = "android")]
pub mod keymint;
#[cfg(target_os = "android")]
pub mod keyservice;
#[cfg(any(target_os = "android", test))]
pub mod keystore1;
#[cfg(any(target_os = "android", test))]
pub mod keystore2;

#[cfg(target_os = "android")]
impl keystore::Decryptor for keymint::KeyMint<'_> {
    fn gcm_decrypt(
        &self,
        key_blob: &[u8],
        app_id: &[u8],
        nonce: &[u8],
        body: &[u8],
    ) -> anyhow::Result<Vec<u8>> {
        // The keys unwrapped this way belong to the phone rather than to
        // any user, so none of them is guarded by a screen lock.
        keymint::KeyMint::gcm_decrypt(self, key_blob, app_id, nonce, body, None)
    }
}

#[cfg(any(target_os = "android", test))]
mod legacy_mount;
