//! Device-side interoperability fixture. Uses a freshly imported test key only.
//! Does not read mounted data or access the Android keystore database.
#[cfg(target_os = "android")]
fn main() -> anyhow::Result<()> {
    use aes_gcm::{
        Aes256Gcm, Nonce,
        aead::{Aead, KeyInit},
    };
    use anyhow::{Context, ensure};
    use skyward_binder::{
        driver::Binder,
        hidl::{self, Answer, Message},
    };
    use skyward_crypto::{
        keymaster3::{INTERFACE, Keymaster3},
        keystore::Decryptor,
    };
    use std::{fs::File, io::Read};

    fn params(call: &mut Message, tags: &[(u32, u64, &[u8])]) -> anyhow::Result<()> {
        let mut raw = vec![0; tags.len() * 32];
        let mut embedded = Vec::new();
        for (i, (tag, value, blob)) in tags.iter().enumerate() {
            let at = i * 32;
            raw[at..at + 4].copy_from_slice(&tag.to_le_bytes());
            raw[at + 8..at + 16].copy_from_slice(&value.to_le_bytes());
            embedded.push((at + 16, *blob));
        }
        call.structures(&raw, 32, &embedded)
    }

    let binder = Binder::hardware()?;
    let hal = hidl::find(&binder, INTERFACE, "default")?.context("Keymaster 3 not registered")?;
    let skyward = Keymaster3::open(&binder)?;
    let random = File::open("/dev/urandom")?;
    let mut random = std::io::BufReader::new(random);
    let mut material = [0; 32];
    let mut nonce = [0; 12];
    let mut binding = [0; 64];
    random.read_exact(&mut material)?;
    random.read_exact(&mut nonce)?;
    random.read_exact(&mut binding)?;
    let plaintext = b"Skyward Keymaster3 synthetic upgrade control";
    let ciphertext = Aes256Gcm::new_from_slice(&material)?
        .encrypt(Nonce::from_slice(&nonce), plaintext.as_slice())
        .map_err(|_| anyhow::anyhow!("encrypt synthetic payload"))?;
    let mut import = Message::call(INTERFACE);
    params(
        &mut import,
        &[
            (0x10000002, 32, &[]),     // ALGORITHM = AES
            (0x30000003, 256, &[]),    // KEY_SIZE
            (0x20000001, 1, &[]),      // PURPOSE = DECRYPT
            (0x20000004, 32, &[]),     // BLOCK_MODE = GCM
            (0x20000006, 1, &[]),      // PADDING = NONE
            (0x30000008, 128, &[]),    // MIN_MAC_LENGTH
            (0x700001f7, 1, &[]),      // NO_AUTH_REQUIRED (fixture only)
            (0x90000259, 0, &binding), // APPLICATION_ID
        ],
    )?;
    import.u32(3); // KeyFormat::RAW
    import.bytes(&material);
    material.fill(0);
    let reply = hal.transact(4, &import).context("import fresh fixture")?;
    drop(import);
    let mut answer = Answer::new(reply.bytes());
    answer.status()?;
    let result = answer.i32()?;
    println!("fixture import status: {result}");
    ensure!(result == 0, "fixture import rejected");
    let blob = answer.bytes()?;
    drop(answer);
    ensure!(
        skyward.gcm_decrypt(blob, &binding, &nonce, &ciphertext)? == plaintext,
        "fixture plaintext mismatch"
    );
    println!("fixture authenticated decryption: accepted");

    let mut call = Message::call(INTERFACE);
    call.bytes(blob);
    // The same tags/order as Skyward's FBE upgrade parameters.
    params(
        &mut call,
        &[
            (0x20000004, 32, &[]),
            (0x20000006, 1, &[]),
            (0x300003eb, 128, &[]),
            (0x90000259, 0, &binding),
        ],
    )?;
    let upgrade = hal.transact(8, &call).context("upgrade fresh fixture")?;
    let mut answer = Answer::new(upgrade.bytes());
    answer.status()?;
    let result = answer.i32()?;
    println!("fixture explicit upgrade status: {result}");
    if result == 0 {
        let upgraded = answer.bytes()?;
        if upgraded.is_empty() {
            println!("fixture upgrade returned no replacement blob");
        } else {
            ensure!(
                skyward.gcm_decrypt(upgraded, &binding, &nonce, &ciphertext)? == plaintext,
                "upgraded fixture plaintext mismatch"
            );
            println!("upgraded fixture authenticated decryption: accepted");
        }
    }
    // Neither opaque blob is persisted; no rollback resistance was requested.
    Ok(())
}

#[cfg(not(target_os = "android"))]
fn main() {
    eprintln!("Run this fixture in Android recovery.");
}
