//! Android Keymaster 3.0 HIDL, for vendor images predating AIDL KeyMint.
//! Authenticated AES-GCM and legacy cryptfs RSA derivation. No key generation,
//! deletion, disk upgrade, credential enrolment or property override occurs.

#![cfg_attr(not(target_os = "android"), allow(dead_code))]

#[cfg(target_os = "android")]
use anyhow::Context;
use anyhow::{Result, ensure};
use skyward_binder::hidl::{Answer, Message};
use skyward_binder::status::Fault;

pub const INTERFACE: &str = "android.hardware.keymaster@3.0::IKeymasterDevice";
const BEGIN: u32 = 12;
const UPDATE: u32 = 13;
const FINISH: u32 = 14;
const ABORT: u32 = 15;
const PARAM_BYTES: usize = 32;

/// Android 12's keystore2 compatibility layer prefixes HAL blobs with
/// "pKMblob" and an origin byte. Direct HIDL calls bypass that layer.
/// Strip its hardware marker in memory only; software blobs require the
/// software KeyMint implementation and must not reach this vendor HAL.
fn hardware_blob(blob: &[u8]) -> Result<&[u8]> {
    if blob.len() >= 8 && &blob[..7] == b"pKMblob" {
        match blob[7] {
            0 => return Ok(&blob[8..]),
            1 => anyhow::bail!("software KeyMint blob cannot be opened by Keymaster 3"),
            _ => {}
        }
    }
    Ok(blob)
}

fn parameters(call: &mut Message, app_id: Option<&[u8]>, nonce: Option<&[u8]>) -> Result<()> {
    authenticated_parameters(call, app_id, nonce, None)
}

fn authenticated_parameters(
    call: &mut Message,
    app_id: Option<&[u8]>,
    nonce: Option<&[u8]>,
    token: Option<&[u8]>,
) -> Result<()> {
    let mut values: Vec<(u32, u64, &[u8])> = Vec::new();
    if let Some(app_id) = app_id {
        values.extend([
            (0x20000004, 32, &[][..]),
            (0x20000006, 1, &[][..]),
            (0x300003eb, 128, &[][..]),
        ]);
        // Keystore's synthetic-password keys have no application binding.
        // Old Qualcomm HALs fail allocating an explicitly empty blob.
        if !app_id.is_empty() {
            values.push((0x90000259, 0, app_id));
        }
    }
    if let Some(nonce) = nonce {
        values.push((0x900003e9, 0, nonce));
    }
    if let Some(token) = token {
        values.push((0x900003ea, 0, token));
    }
    let mut raw = vec![0; values.len() * PARAM_BYTES];
    for (i, (tag, value, _)) in values.iter().enumerate() {
        raw[i * PARAM_BYTES..i * PARAM_BYTES + 4].copy_from_slice(&tag.to_le_bytes());
        raw[i * PARAM_BYTES + 8..i * PARAM_BYTES + 16].copy_from_slice(&value.to_le_bytes());
    }
    let children: Vec<_> = values
        .iter()
        .enumerate()
        .map(|(i, (_, _, bytes))| (i * PARAM_BYTES + 16, *bytes))
        .collect();
    call.structures(&raw, PARAM_BYTES, &children)
}

fn cryptfs_parameters(call: &mut Message) -> Result<()> {
    let mut raw = [0u8; 2 * PARAM_BYTES];
    raw[..4].copy_from_slice(&0x20000005u32.to_le_bytes()); // DIGEST
    // Digest::NONE = 0
    raw[PARAM_BYTES..PARAM_BYTES + 4].copy_from_slice(&0x20000006u32.to_le_bytes());
    raw[PARAM_BYTES + 8..PARAM_BYTES + 16].copy_from_slice(&1u64.to_le_bytes()); // PaddingMode::NONE
    call.structures(&raw, PARAM_BYTES, &[(16, &[]), (PARAM_BYTES + 16, &[])])
}

fn upgrade_parameters(call: &mut Message, app_id: &[u8]) -> Result<()> {
    // Legacy cryptfs RSA keys have no upgrade parameters. FBE's wrapped
    // AES-GCM key must be upgraded with the same key parameters vold uses.
    if app_id.is_empty() {
        return call.structures(&[], PARAM_BYTES, &[]);
    }
    let values: Vec<(u32, u64, &[u8])> = vec![
        (0x20000004, 32, &[]),   // BLOCK_MODE = GCM
        (0x20000006, 1, &[]),    // PADDING = NONE
        (0x300003eb, 128, &[]),  // MAC_LENGTH = 128 bits
        (0x90000259, 0, app_id), // APPLICATION_ID
    ];
    let mut raw = vec![0; values.len() * PARAM_BYTES];
    for (i, (tag, value, _)) in values.iter().enumerate() {
        raw[i * PARAM_BYTES..i * PARAM_BYTES + 4].copy_from_slice(&tag.to_le_bytes());
        raw[i * PARAM_BYTES + 8..i * PARAM_BYTES + 16].copy_from_slice(&value.to_le_bytes());
    }
    let children: Vec<_> = values
        .iter()
        .enumerate()
        .map(|(i, (_, _, bytes))| (i * PARAM_BYTES + 16, *bytes))
        .collect();
    call.structures(&raw, PARAM_BYTES, &children)
}

fn status(read: &mut Answer) -> Result<()> {
    read.status()?;
    let code = read.i32()?;
    ensure!(
        code == 0,
        Fault::Service {
            code,
            said: "Keymaster 3".into()
        }
    );
    Ok(())
}

#[cfg(target_os = "android")]
fn trace_fbe_keymaster(event: &str) {
    // Stage-only diagnostics: never include key blobs, parameters, credentials,
    // nonces, or ciphertext in the recovery log.
    let _ = skyward_sys::kmsg(&format!("Keymaster 3 FBE trace: {event}"));
}

/// Consume a returned parameter vector and each embedded blob. This caller
/// does not need output authorizations, but must step over their buffers.
fn output_parameters(read: &mut Answer) -> Result<()> {
    let frame = read.pointed()?;
    ensure!(
        frame.len() == 16,
        "invalid Keymaster parameter vector frame"
    );
    let count = u32::from_le_bytes(frame[8..12].try_into()?) as usize;
    let raw = read.pointed()?;
    ensure!(
        count.checked_mul(PARAM_BYTES) == Some(raw.len()),
        "invalid Keymaster parameter vector size"
    );
    for entry in raw.as_chunks::<PARAM_BYTES>().0 {
        let count = u32::from_le_bytes(entry[24..28].try_into()?) as usize;
        ensure!(
            read.pointed()?.len() == count,
            "invalid Keymaster parameter blob"
        );
    }
    Ok(())
}

#[cfg(target_os = "android")]
pub struct Keymaster3<'a> {
    device: skyward_binder::driver::Handle<'a>,
}

#[cfg(target_os = "android")]
impl<'a> Keymaster3<'a> {
    pub fn open(binder: &'a skyward_binder::driver::Binder) -> Result<Self> {
        let device = skyward_binder::hidl::find(binder, INTERFACE, "default")?
            .context("Keymaster 3 is not registered")?;
        Ok(Self { device })
    }

    /// Deterministic RSA-2048 operation used by Android cryptfs KDF 5.
    /// The footer and any upgraded blob stay in memory; no enrolment occurs.
    pub fn cryptfs_sign(&self, blob: &[u8], input: &[u8; 256]) -> Result<Vec<u8>> {
        let begin = |blob: &[u8]| -> Result<u64> {
            let mut call = Message::call(INTERFACE);
            call.u32(2); // KeyPurpose::SIGN
            call.bytes(blob);
            cryptfs_parameters(&mut call)?;
            let reply = self
                .device
                .transact(BEGIN, &call)
                .context("Keymaster 3 begin cryptfs RSA")?;
            let mut read = Answer::new(reply.bytes());
            status(&mut read).context("cryptfs RSA begin")?;
            output_parameters(&mut read)?;
            read.u64()
        };
        let handle = match begin(blob) {
            Ok(handle) => handle,
            Err(error) if skyward_binder::status::refused_with(&error) == Some(-62) => {
                let mut call = Message::call(INTERFACE);
                call.bytes(blob);
                upgrade_parameters(&mut call, &[])?;
                let reply = self
                    .device
                    .transact(8, &call)
                    .context("Keymaster 3 in-memory cryptfs key upgrade")?;
                let mut read = Answer::new(reply.bytes());
                status(&mut read).context("cryptfs RSA later operation")?;
                begin(read.bytes()?)?
            }
            Err(error) => return Err(error),
        };
        let result = (|| {
            // Match cryptfs' update + finish sequence, including KM1-backed
            // vendor HALs whose finish cannot consume additional input.
            let mut consumed = 0usize;
            let mut signature = Vec::new();
            while consumed < input.len() {
                let mut call = Message::call(INTERFACE);
                call.u64(handle);
                parameters(&mut call, None, None)?;
                call.bytes(&input[consumed..]);
                let reply = self
                    .device
                    .transact(UPDATE, &call)
                    .context("Keymaster 3 update cryptfs RSA")?;
                let mut read = Answer::new(reply.bytes());
                status(&mut read).context("cryptfs RSA update")?;
                let count = u32::try_from(read.i32()?)
                    .context("negative RSA consumed byte count")?
                    as usize;
                ensure!(
                    count > 0 && count <= input.len() - consumed,
                    "invalid RSA consumed byte count"
                );
                output_parameters(&mut read)?;
                signature.extend_from_slice(read.bytes()?);
                consumed += count;
            }
            let mut call = Message::call(INTERFACE);
            call.u64(handle);
            parameters(&mut call, None, None)?;
            call.bytes(&[]);
            call.bytes(&[]);
            let reply = self
                .device
                .transact(FINISH, &call)
                .context("Keymaster 3 finish cryptfs RSA")?;
            let mut read = Answer::new(reply.bytes());
            status(&mut read).context("cryptfs RSA finish")?;
            output_parameters(&mut read)?;
            signature.extend_from_slice(read.bytes()?);
            ensure!(
                signature.len() == 256,
                "cryptfs RSA signature is not 2048 bits"
            );
            Ok(signature)
        })();
        if result.is_err() {
            let mut call = Message::call(INTERFACE);
            call.u64(handle);
            let _ = self.device.transact(ABORT, &call);
        }
        result
    }

    fn begin(&self, blob: &[u8], app_id: &[u8], nonce: &[u8], token: Option<&[u8]>) -> Result<u64> {
        ensure!(nonce.len() == 12, "AES-GCM nonce is not 12 bytes");
        let mut call = Message::call(INTERFACE);
        call.u32(1); // KeyPurpose::DECRYPT
        call.bytes(blob);
        authenticated_parameters(&mut call, Some(app_id), Some(nonce), token)?;
        let reply = self
            .device
            .transact(BEGIN, &call)
            .context("Keymaster 3 begin AES-GCM")?;
        let mut read = Answer::new(reply.bytes());
        status(&mut read)?;
        output_parameters(&mut read)?;
        read.u64().context("read Keymaster operation handle")
    }

    fn decrypt(&self, handle: u64, body: &[u8]) -> Result<Vec<u8>> {
        ensure!(
            body.len() >= 16,
            "AES-GCM ciphertext has no authentication tag"
        );
        let mut consumed = 0;
        let mut output = Vec::new();
        while consumed < body.len() {
            let mut call = Message::call(INTERFACE);
            call.u64(handle);
            parameters(&mut call, None, None)?;
            call.bytes(&body[consumed..]);
            let reply = self
                .device
                .transact(UPDATE, &call)
                .context("Keymaster 3 update AES-GCM")?;
            let mut read = Answer::new(reply.bytes());
            status(&mut read)?;
            let count =
                u32::try_from(read.i32()?).context("negative consumed byte count")? as usize;
            ensure!(
                count > 0 && count <= body.len() - consumed,
                "invalid Keymaster consumed byte count"
            );
            output_parameters(&mut read)?;
            output.extend_from_slice(read.bytes()?);
            consumed += count;
        }
        let mut call = Message::call(INTERFACE);
        call.u64(handle);
        parameters(&mut call, None, None)?;
        call.bytes(&[]); // input
        call.bytes(&[]); // signature
        let reply = self
            .device
            .transact(FINISH, &call)
            .context("Keymaster 3 authenticate AES-GCM")?;
        let mut read = Answer::new(reply.bytes());
        status(&mut read)?;
        output_parameters(&mut read)?;
        output.extend_from_slice(read.bytes()?);
        // Plaintext stays local until finish has checked the GCM tag.
        Ok(output)
    }
}

#[cfg(target_os = "android")]
impl Keymaster3<'_> {
    pub fn gcm_decrypt_authenticated(
        &self,
        blob: &[u8],
        app_id: &[u8],
        nonce: &[u8],
        body: &[u8],
        token: Option<&crate::token::Token>,
    ) -> Result<Vec<u8>> {
        let token = token.map(crate::token::Token::packed).transpose()?;
        let blob = hardware_blob(blob)?;
        let handle = match self.begin(blob, app_id, nonce, token.as_deref()) {
            Ok(handle) => {
                trace_fbe_keymaster("initial GCM begin accepted");
                handle
            }
            Err(error) if skyward_binder::status::refused_with(&error) == Some(-62) => {
                trace_fbe_keymaster("initial GCM begin requested key upgrade (-62)");
                // Upgrade only the in-memory copy. The key Android keeps on
                // disk must remain usable by the installed system.
                let mut call = Message::call(INTERFACE);
                call.bytes(blob);
                upgrade_parameters(&mut call, app_id)?;
                let reply = match self
                    .device
                    .transact(8, &call)
                    .context("Keymaster 3 in-memory key upgrade")
                {
                    Ok(reply) => reply,
                    Err(error) => {
                        trace_fbe_keymaster("upgradeKey transport failed");
                        return Err(error);
                    }
                };
                let mut read = Answer::new(reply.bytes());
                if let Err(error) = status(&mut read).context("Keymaster 3 in-memory key upgrade") {
                    trace_fbe_keymaster("upgradeKey returned an error status");
                    return Err(error);
                }
                trace_fbe_keymaster("upgradeKey accepted; retrying GCM begin");
                match self.begin(read.bytes()?, app_id, nonce, token.as_deref()) {
                    Ok(handle) => {
                        trace_fbe_keymaster("GCM begin after upgrade accepted");
                        handle
                    }
                    Err(error) => {
                        trace_fbe_keymaster("GCM begin after upgrade returned an error");
                        return Err(error);
                    }
                }
            }
            Err(error) => {
                trace_fbe_keymaster("initial GCM begin returned an error other than -62");
                return Err(error);
            }
        };
        let result = self.decrypt(handle, body);
        trace_fbe_keymaster(if result.is_ok() {
            "GCM update/finish accepted"
        } else {
            "GCM update/finish returned an error"
        });
        if result.is_err() {
            let mut call = Message::call(INTERFACE);
            call.u64(handle);
            let _ = self.device.transact(ABORT, &call);
        }
        result
    }
}

#[cfg(target_os = "android")]
impl crate::keystore::Decryptor for Keymaster3<'_> {
    fn gcm_decrypt(
        &self,
        blob: &[u8],
        app_id: &[u8],
        nonce: &[u8],
        body: &[u8],
    ) -> Result<Vec<u8>> {
        self.gcm_decrypt_authenticated(blob, app_id, nonce, body, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use skyward_binder::parcel::Payload;

    #[test]
    fn keystore2_hardware_prefix_is_removed_without_changing_old_blobs() {
        assert_eq!(
            hardware_blob(b"pKMblob\0vendor key").unwrap(),
            b"vendor key"
        );
        assert_eq!(hardware_blob(b"old vendor key").unwrap(), b"old vendor key");
        assert_eq!(
            hardware_blob(b"pKMblob\x02vendor key").unwrap(),
            b"pKMblob\x02vendor key"
        );
        assert_eq!(hardware_blob(b"pKMblob").unwrap(), b"pKMblob");
        assert!(hardware_blob(b"pKMblob\x01software key").is_err());
    }

    #[test]
    fn gcm_parameters_include_real_blob_fixups_and_128_bit_authentication() {
        let mut call = Message::default();
        parameters(&mut call, Some(b"binding"), Some(&[1; 12])).unwrap();
        let offsets = call.addresses();
        assert_eq!(offsets.len(), 7);
        let data = call.values();
        let raw = &data[offsets[1] as usize..];
        let at = u64::from_le_bytes(raw[8..16].try_into().unwrap());
        let len = u64::from_le_bytes(raw[16..24].try_into().unwrap()) as usize;
        let bytes = unsafe { std::slice::from_raw_parts(at as *const u8, len) };
        assert_eq!(len, 5 * 32);
        assert_eq!(
            u32::from_le_bytes(bytes[64..68].try_into().unwrap()),
            0x300003eb
        );
        assert_eq!(u64::from_le_bytes(bytes[72..80].try_into().unwrap()), 128);
        assert_eq!(u32::from_le_bytes(bytes[120..124].try_into().unwrap()), 7);
        assert_eq!(u32::from_le_bytes(bytes[152..156].try_into().unwrap()), 12);
    }

    #[test]
    fn cryptfs_rsa_parameters_are_separate_from_aes_gcm() {
        let mut call = Message::default();
        cryptfs_parameters(&mut call).unwrap();
        let raw = &call.values()[call.addresses()[1] as usize..];
        let at = u64::from_le_bytes(raw[8..16].try_into().unwrap());
        let len = u64::from_le_bytes(raw[16..24].try_into().unwrap()) as usize;
        let bytes = unsafe { std::slice::from_raw_parts(at as *const u8, len) };
        assert_eq!(len, 2 * PARAM_BYTES);
        assert_eq!(
            u32::from_le_bytes(bytes[..4].try_into().unwrap()),
            0x20000005
        );
        assert_eq!(u64::from_le_bytes(bytes[8..16].try_into().unwrap()), 0);
        assert_eq!(
            u32::from_le_bytes(bytes[32..36].try_into().unwrap()),
            0x20000006
        );
        assert_eq!(u64::from_le_bytes(bytes[40..48].try_into().unwrap()), 1);
    }

    #[test]
    fn unbound_keys_omit_the_empty_application_id_parameter() {
        let mut call = Message::default();
        parameters(&mut call, Some(&[]), Some(&[1; 12])).unwrap();
        let offsets = call.addresses();
        let raw = &call.values()[offsets[1] as usize..];
        let at = u64::from_le_bytes(raw[8..16].try_into().unwrap());
        let len = u64::from_le_bytes(raw[16..24].try_into().unwrap()) as usize;
        let bytes = unsafe { std::slice::from_raw_parts(at as *const u8, len) };
        assert_eq!(len, 4 * PARAM_BYTES);
        assert!(
            bytes
                .as_chunks::<PARAM_BYTES>()
                .0
                .iter()
                .all(|p| u32::from_le_bytes(p[..4].try_into().unwrap()) != 0x90000259)
        );
        let mut upgrade = Message::default();
        upgrade_parameters(&mut upgrade, &[]).unwrap();
        let raw = &upgrade.values()[upgrade.addresses()[1] as usize..];
        let at = u64::from_le_bytes(raw[8..16].try_into().unwrap());
        let len = u64::from_le_bytes(raw[16..24].try_into().unwrap()) as usize;
        assert_eq!(len, 0);
        assert!(unsafe { std::slice::from_raw_parts(at as *const u8, len) }.is_empty());
    }

    #[test]
    fn fbe_key_upgrade_uses_the_same_gcm_parameters_as_vold() {
        let app_id = b"secdiscardable binding";
        let mut call = Message::default();
        upgrade_parameters(&mut call, app_id).unwrap();
        let raw = &call.values()[call.addresses()[1] as usize..];
        let at = u64::from_le_bytes(raw[8..16].try_into().unwrap());
        let len = u64::from_le_bytes(raw[16..24].try_into().unwrap()) as usize;
        let entries = unsafe { std::slice::from_raw_parts(at as *const u8, len) };
        assert_eq!(len, 4 * PARAM_BYTES);
        assert_eq!(
            u32::from_le_bytes(entries[..4].try_into().unwrap()),
            0x20000004
        );
        assert_eq!(u64::from_le_bytes(entries[8..16].try_into().unwrap()), 32);
        assert_eq!(
            u32::from_le_bytes(entries[PARAM_BYTES..PARAM_BYTES + 4].try_into().unwrap()),
            0x20000006
        );
        assert_eq!(
            u64::from_le_bytes(
                entries[PARAM_BYTES + 8..PARAM_BYTES + 16]
                    .try_into()
                    .unwrap()
            ),
            1
        );
        assert_eq!(
            u32::from_le_bytes(
                entries[2 * PARAM_BYTES..2 * PARAM_BYTES + 4]
                    .try_into()
                    .unwrap()
            ),
            0x300003eb
        );
        assert_eq!(
            u64::from_le_bytes(
                entries[2 * PARAM_BYTES + 8..2 * PARAM_BYTES + 16]
                    .try_into()
                    .unwrap()
            ),
            128
        );
        let binding = &entries[3 * PARAM_BYTES..];
        assert_eq!(
            u32::from_le_bytes(binding[..4].try_into().unwrap()),
            0x90000259
        );
        let ptr = u64::from_le_bytes(binding[16..24].try_into().unwrap());
        let size = u32::from_le_bytes(binding[24..28].try_into().unwrap()) as usize;
        assert_eq!(
            unsafe { std::slice::from_raw_parts(ptr as *const u8, size) },
            app_id
        );
    }

    #[test]
    fn credential_token_is_a_real_embedded_auth_token_parameter() {
        let token = [7u8; 69];
        let mut call = Message::default();
        authenticated_parameters(&mut call, Some(&[]), Some(&[1; 12]), Some(&token)).unwrap();
        let raw = &call.values()[call.addresses()[1] as usize..];
        let at = u64::from_le_bytes(raw[8..16].try_into().unwrap());
        let len = u64::from_le_bytes(raw[16..24].try_into().unwrap()) as usize;
        let bytes = unsafe { std::slice::from_raw_parts(at as *const u8, len) };
        let entry = &bytes[4 * PARAM_BYTES..5 * PARAM_BYTES];
        assert_eq!(
            u32::from_le_bytes(entry[..4].try_into().unwrap()),
            0x900003ea
        );
        let at = u64::from_le_bytes(entry[16..24].try_into().unwrap());
        let size = u32::from_le_bytes(entry[24..28].try_into().unwrap()) as usize;
        assert_eq!(
            unsafe { std::slice::from_raw_parts(at as *const u8, size) },
            token
        );
    }

    #[test]
    fn hal_errors_remain_distinct_from_binder_errors() {
        let mut raw = vec![0u8; 4];
        raw.extend_from_slice(&(-62i32).to_le_bytes());
        let error = status(&mut Answer::new(&raw)).unwrap_err();
        assert_eq!(skyward_binder::status::refused_with(&error), Some(-62));
        assert!(status(&mut Answer::new(&[])).is_err());
    }
}
