//! Android Keymaster 4.0 HIDL, for vendor images that use FBE with
//! hardware-wrapped keys but publish no AIDL KeyMint.
//! Authenticated AES-GCM decryption and RAW export of storage keys only.

#![cfg_attr(not(target_os = "android"), allow(dead_code))]

use anyhow::{ensure, Result};
#[cfg(target_os = "android")]
use anyhow::Context;
use skyward_binder::hidl::{Answer, Message};
use skyward_binder::status::Fault;

pub const INTERFACE: &str = "android.hardware.keymaster@4.0::IKeymasterDevice";
const BEGIN: u32 = 16;
const UPDATE: u32 = 17;
const FINISH: u32 = 18;
const ABORT: u32 = 19;
const EXPORT_KEY: u32 = 10;
const UPGRADE_KEY: u32 = 12;
const KEY_FORMAT_RAW: u32 = 3;
const PARAM_BYTES: usize = 32;

/// Android 12's keystore2 compatibility layer prefixes HAL blobs with
/// "pKMblob" and an origin byte. Direct HIDL calls bypass that layer.
/// Strip its hardware marker in memory only; software blobs require the
/// software KeyMint implementation and must not reach this vendor HAL.
fn hardware_blob(blob: &[u8]) -> Result<&[u8]> {
    if blob.len() >= 8 && &blob[..7] == b"pKMblob" {
        match blob[7] {
            0 => return Ok(&blob[8..]),
            1 => anyhow::bail!("software KeyMint blob cannot be opened by Keymaster 4"),
            _ => {}
        }
    }
    Ok(blob)
}

fn parameters(call: &mut Message, app_id: Option<&[u8]>, nonce: Option<&[u8]>) -> Result<()> {
    let mut values: Vec<(u32, u64, &[u8])> = Vec::new();
    if let Some(app_id) = app_id {
        values.extend([(0x20000004, 32, &[][..]), (0x20000006, 1, &[][..]), (0x300003eb, 128, &[][..])]);
        if !app_id.is_empty() { values.push((0x90000259, 0, app_id)); }
    }
    if let Some(nonce) = nonce { values.push((0x900003e9, 0, nonce)); }
    let mut raw = vec![0; values.len() * PARAM_BYTES];
    for (i, (tag, value, _)) in values.iter().enumerate() {
        raw[i * PARAM_BYTES..i * PARAM_BYTES + 4].copy_from_slice(&tag.to_le_bytes());
        raw[i * PARAM_BYTES + 8..i * PARAM_BYTES + 16].copy_from_slice(&value.to_le_bytes());
    }
    let children: Vec<_> = values.iter().enumerate().map(|(i, (_, _, bytes))| (i * PARAM_BYTES + 16, *bytes)).collect();
    call.structures(&raw, PARAM_BYTES, &children)
}

fn upgrade_parameters(call: &mut Message, app_id: &[u8]) -> Result<()> {
    if app_id.is_empty() { return call.structures(&[], PARAM_BYTES, &[]); }
    let mut raw = [0u8; PARAM_BYTES];
    raw[..4].copy_from_slice(&0x90000259u32.to_le_bytes());
    call.structures(&raw, PARAM_BYTES, &[(16, app_id)])
}

fn status(read: &mut Answer) -> Result<()> {
    read.status()?;
    let code = read.i32()?;
    ensure!(code == 0, Fault::Service { code, said: "Keymaster 4".into() });
    Ok(())
}

/// Consume a returned parameter vector and each embedded blob. This caller
/// does not need output authorizations, but must step over their buffers.
fn output_parameters(read: &mut Answer) -> Result<()> {
    let frame = read.pointed()?;
    ensure!(frame.len() == 16, "invalid Keymaster parameter vector frame");
    let count = u32::from_le_bytes(frame[8..12].try_into()?) as usize;
    let raw = read.pointed()?;
    ensure!(count.checked_mul(PARAM_BYTES) == Some(raw.len()), "invalid Keymaster parameter vector size");
    for entry in raw.as_chunks::<PARAM_BYTES>().0 {
        let count = u32::from_le_bytes(entry[24..28].try_into()?) as usize;
        ensure!(read.pointed()?.len() == count, "invalid Keymaster parameter blob");
    }
    Ok(())
}

#[cfg(target_os = "android")]
fn hardware_auth_token(call: &mut Message, token: Option<&crate::token::Token>) -> Result<()> {
    let (challenge, user, authenticator, kind, when, mac): (u64, u64, u64, u32, u64, Vec<u8>) = match token {
        Some(t) => (t.challenge as u64, t.user as u64, t.authenticator as u64, t.kind as u32, t.when as u64, t.mac.clone()),
        None => (0, 0, 0, 0, 0, Vec::new()),
    };
    // The struct as the HAL's C++ has it: three words, the enumerator,
    // padding to the next word, the timestamp, then the mac vector's
    // frame. The frame sits at offset 40.
    let mut raw = [0u8; 56];
    raw[0..8].copy_from_slice(&challenge.to_le_bytes());
    raw[8..16].copy_from_slice(&user.to_le_bytes());
    raw[16..24].copy_from_slice(&authenticator.to_le_bytes());
    raw[24..28].copy_from_slice(&kind.to_le_bytes());
    raw[32..40].copy_from_slice(&when.to_le_bytes());
    call.structure(&raw, &[(40, &mac)])
}

#[cfg(target_os = "android")]
fn verification_token(call: &mut Message) -> Result<()> {
    // challenge, timestamp, the verified-parameter vector's frame,
    // the security level with its padding, and the mac vector's frame.
    call.structure(&[0u8; 56], &[(16, &[]), (40, &[])])
}

#[cfg(target_os = "android")]
pub struct Keymaster4<'a> { device: skyward_binder::driver::Handle<'a> }

#[cfg(target_os = "android")]
impl<'a> Keymaster4<'a> {
    pub fn open(binder: &'a skyward_binder::driver::Binder) -> Result<Self> {
        let device = skyward_binder::hidl::find(binder, INTERFACE, "default")?.context("Keymaster 4 is not registered")?;
        Ok(Self { device })
    }

    fn begin(&self, blob: &[u8], app_id: &[u8], nonce: &[u8], token: Option<&crate::token::Token>) -> Result<u64> {
        ensure!(nonce.len() == 12, "AES-GCM nonce is not 12 bytes");
        let mut call = Message::call(INTERFACE);
        call.u32(1); // KeyPurpose::DECRYPT
        call.bytes(blob);
        parameters(&mut call, Some(app_id), Some(nonce))?;
        hardware_auth_token(&mut call, token)?;
        let reply = self.device.transact(BEGIN, &call).context("Keymaster 4 begin AES-GCM")?;
        let mut read = Answer::new(reply.bytes());
        status(&mut read)?;
        output_parameters(&mut read)?;
        read.u64().context("read Keymaster operation handle")
    }

    fn decrypt(&self, handle: u64, body: &[u8]) -> Result<Vec<u8>> {
        ensure!(body.len() >= 16, "AES-GCM ciphertext has no authentication tag");
        let mut consumed = 0;
        let mut output = Vec::new();
        while consumed < body.len() {
            let mut call = Message::call(INTERFACE);
            call.u64(handle);
            parameters(&mut call, None, None)?;
            call.bytes(&body[consumed..]);
            hardware_auth_token(&mut call, None)?;
            verification_token(&mut call)?;
            let reply = self.device.transact(UPDATE, &call).context("Keymaster 4 update AES-GCM")?;
            let mut read = Answer::new(reply.bytes());
            status(&mut read)?;
            let count = u32::try_from(read.i32()?).context("negative consumed byte count")? as usize;
            ensure!(count > 0 && count <= body.len() - consumed, "invalid Keymaster consumed byte count");
            output_parameters(&mut read)?;
            output.extend_from_slice(read.bytes()?);
            consumed += count;
        }
        let mut call = Message::call(INTERFACE);
        call.u64(handle);
        parameters(&mut call, None, None)?;
        call.bytes(&[]); // input
        call.bytes(&[]); // signature
        hardware_auth_token(&mut call, None)?;
        verification_token(&mut call)?;
        let reply = self.device.transact(FINISH, &call).context("Keymaster 4 authenticate AES-GCM")?;
        let mut read = Answer::new(reply.bytes());
        status(&mut read)?;
        output_parameters(&mut read)?;
        output.extend_from_slice(read.bytes()?);
        Ok(output)
    }

    pub fn gcm_decrypt_authenticated(&self, blob: &[u8], app_id: &[u8], nonce: &[u8], body: &[u8], token: Option<&crate::token::Token>) -> Result<Vec<u8>> {
        let blob = hardware_blob(blob)?;
        let handle = match self.begin(blob, app_id, nonce, token) {
            Ok(handle) => handle,
            Err(error) if skyward_binder::status::refused_with(&error) == Some(-62) => {
                let mut call = Message::call(INTERFACE);
                call.bytes(blob);
                upgrade_parameters(&mut call, app_id)?;
                let reply = self.device.transact(UPGRADE_KEY, &call).context("Keymaster 4 in-memory key upgrade")?;
                let mut read = Answer::new(reply.bytes());
                status(&mut read).context("Keymaster 4 in-memory key upgrade")?;
                self.begin(read.bytes()?, app_id, nonce, token)?
            }
            Err(error) => return Err(error),
        };
        let result = self.decrypt(handle, body);
        if result.is_err() {
            let mut call = Message::call(INTERFACE);
            call.u64(handle);
            let _ = self.device.transact(ABORT, &call);
        }
        result
    }

    /// Export the wrapped form of a storage key, which the storage
    /// hardware can use for this start of the phone.
    pub fn ephemeral_storage_key(&self, key: &[u8]) -> Result<Vec<u8>> {
        let mut call = Message::call(INTERFACE);
        call.u32(KEY_FORMAT_RAW);
        call.bytes(hardware_blob(key)?);
        call.bytes(&[]); // clientId
        call.bytes(&[]); // appData
        let reply = self.device.transact(EXPORT_KEY, &call).context("Keymaster 4 export storage key")?;
        let mut read = Answer::new(reply.bytes());
        status(&mut read)?;
        Ok(read.bytes()?.to_vec())
    }
}

#[cfg(target_os = "android")]
impl crate::keystore::Decryptor for Keymaster4<'_> {
    fn gcm_decrypt(&self, blob: &[u8], app_id: &[u8], nonce: &[u8], body: &[u8]) -> Result<Vec<u8>> {
        self.gcm_decrypt_authenticated(blob, app_id, nonce, body, None)
    }
}
