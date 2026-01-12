//! Password protected `.xlsx` (MS-OFFCRYPTO), open and save.
//!
//! Copied from Alterion Open Docs (`alterion-open-docs/crates/aod-core/src/crypt.rs`),
//! where it protects `.docx` files; the container and the cipher are the
//! same for every Office package, so only the comments and the tests here
//! speak of workbooks. Changes there should be carried over by hand.
//!
//! A protected workbook is not a zip at all. It is an OLE compound file
//! holding two streams that matter: `EncryptionInfo`, which says how the key
//! is derived from the password and carries the key itself encrypted under
//! that password, and `EncryptedPackage`, which is the ordinary `.xlsx` zip
//! encrypted under the key. Beside them sits a `\u{6}DataSpaces` storage that
//! names the transform; Excel refuses a file without it.
//!
//! Saving writes ECMA-376 Agile encryption with exactly the parameters
//! Microsoft 365 uses (AES-256, CBC, SHA-512, 100000 spins), including the
//! `dataIntegrity` HMAC Excel checks before it believes a file is intact.
//! Opening reads Agile encryption with any hash and AES key size the
//! descriptor names, and the older ECMA-376 Standard encryption Excel 2007
//! wrote (AES in ECB mode, SHA-1, 50000 spins).

use std::fmt;
use std::io::{Cursor, Read, Write};

use aes::cipher::block_padding::NoPadding;
use aes::cipher::{
    BlockCipherDecrypt, BlockCipherEncrypt, BlockModeDecrypt, BlockModeEncrypt, KeyInit, KeyIvInit,
};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use sha2::Digest;

/// Why a protected file could not be opened or written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CryptError {
    /// The password does not open this file.
    WrongPassword,
    /// The file is protected in a way this reader does not handle.
    Unsupported(String),
    /// The file is not what it says it is.
    Damaged(String),
}

impl fmt::Display for CryptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CryptError::WrongPassword => write!(f, "The password is incorrect."),
            CryptError::Unsupported(why) => {
                write!(f, "This kind of protection is not supported: {why}")
            }
            CryptError::Damaged(why) => write!(f, "The protected file is damaged: {why}"),
        }
    }
}

fn damaged(why: &str) -> CryptError {
    CryptError::Damaged(why.to_string())
}

fn unsupported(why: &str) -> CryptError {
    CryptError::Unsupported(why.to_string())
}

/// The first eight bytes of every OLE compound file.
const CFB_MAGIC: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];

/// How many times Microsoft 365 hashes the password, and so how many times
/// this writer does: fewer would make a saved file cheaper to attack than
/// the same file saved by Excel.
const SPIN_COUNT: u32 = 100_000;

/// The most spins MS-OFFCRYPTO allows. A descriptor asking for more is not a
/// file Excel wrote, and honouring it would let a crafted file hold the
/// application hashing for hours.
const MAX_SPIN_COUNT: u32 = 10_000_000;

/// The package is encrypted in segments of this many bytes, each with its
/// own IV, so a reader can decrypt any part without the parts before it.
const SEGMENT: usize = 4096;

// The block keys of MS-OFFCRYPTO 2.3.4.11 to 2.3.4.14. Each derives a
// different key or IV from the same hash, so no two things are ever
// encrypted under the same key and IV.
const BLOCK_VERIFIER_INPUT: [u8; 8] = [0xfe, 0xa7, 0xd2, 0x76, 0x3b, 0x4b, 0x9e, 0x79];
const BLOCK_VERIFIER_VALUE: [u8; 8] = [0xd7, 0xaa, 0x0f, 0x6d, 0x30, 0x61, 0x34, 0x4e];
const BLOCK_KEY_VALUE: [u8; 8] = [0x14, 0x6e, 0x0b, 0xe7, 0xab, 0xac, 0xd0, 0xd6];
const BLOCK_HMAC_KEY: [u8; 8] = [0x5f, 0xb2, 0xad, 0x01, 0x0c, 0xb9, 0xe1, 0xf6];
const BLOCK_HMAC_VALUE: [u8; 8] = [0xa0, 0x67, 0x7f, 0x02, 0xb2, 0x2c, 0x84, 0x33];

const PASSWORD_KEY_ENCRYPTOR: &str =
    "http://schemas.microsoft.com/office/2006/keyEncryptor/password";

/// Whether these bytes are an encrypted Office package rather than a zip.
pub fn is_encrypted(bytes: &[u8]) -> bool {
    bytes.starts_with(&CFB_MAGIC)
        && cfb::CompoundFile::open(Cursor::new(bytes))
            .map(|file| file.is_stream("/EncryptionInfo") && file.is_stream("/EncryptedPackage"))
            .unwrap_or(false)
}

/// The plain package inside an encrypted file.
pub fn decrypt(bytes: &[u8], password: &str) -> Result<Vec<u8>, CryptError> {
    if !bytes.starts_with(&CFB_MAGIC) {
        return Err(damaged("it is not an OLE compound file"));
    }
    let mut file = cfb::CompoundFile::open(Cursor::new(bytes))
        .map_err(|e| CryptError::Damaged(e.to_string()))?;
    let info = read_stream(&mut file, "/EncryptionInfo")?;
    let package = read_stream(&mut file, "/EncryptedPackage")?;
    if info.len() < 8 {
        return Err(damaged("the encryption information is cut short"));
    }
    let major = u16::from_le_bytes([info[0], info[1]]);
    let minor = u16::from_le_bytes([info[2], info[3]]);
    match (major, minor) {
        (4, 4) => decrypt_agile(&info[8..], &package, password),
        (2..=4, 2) => decrypt_standard(&info, &package, password),
        (3 | 4, 3) => Err(unsupported("extensible encryption")),
        _ => Err(CryptError::Unsupported(format!(
            "encryption version {major}.{minor}"
        ))),
    }
}

/// An encrypted file holding `package`.
pub fn encrypt(package: &[u8], password: &str) -> Result<Vec<u8>, CryptError> {
    let (info, sealed) = seal(package, password, SPIN_COUNT)?;
    container(&info, &sealed)
}

fn read_stream(
    file: &mut cfb::CompoundFile<Cursor<&[u8]>>,
    path: &str,
) -> Result<Vec<u8>, CryptError> {
    let mut stream = file.open_stream(path).map_err(|_| {
        CryptError::Damaged(format!(
            "there is no {} stream",
            path.trim_start_matches('/')
        ))
    })?;
    let mut out = Vec::new();
    stream
        .read_to_end(&mut out)
        .map_err(|e| CryptError::Damaged(e.to_string()))?;
    Ok(out)
}

// ---------------------------------------------------------------- hashing

/// The hash functions an Agile descriptor may name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Hash {
    Sha1,
    Sha256,
    Sha384,
    Sha512,
}

impl Hash {
    pub(super) fn named(name: &str) -> Option<Hash> {
        match name {
            "SHA1" | "SHA-1" => Some(Hash::Sha1),
            "SHA256" | "SHA-256" => Some(Hash::Sha256),
            "SHA384" | "SHA-384" => Some(Hash::Sha384),
            "SHA512" | "SHA-512" => Some(Hash::Sha512),
            _ => None,
        }
    }

    fn size(self) -> usize {
        match self {
            Hash::Sha1 => 20,
            Hash::Sha256 => 32,
            Hash::Sha384 => 48,
            Hash::Sha512 => 64,
        }
    }

    /// The input block size, which HMAC pads its key to.
    fn block(self) -> usize {
        match self {
            Hash::Sha1 | Hash::Sha256 => 64,
            Hash::Sha384 | Hash::Sha512 => 128,
        }
    }

    /// The hash of `parts` laid end to end, without copying them together.
    pub(super) fn digest(self, parts: &[&[u8]]) -> Vec<u8> {
        fn run<D: Digest>(parts: &[&[u8]]) -> Vec<u8> {
            let mut hasher = D::new();
            for part in parts {
                hasher.update(part);
            }
            hasher.finalize().to_vec()
        }
        match self {
            Hash::Sha1 => sha1(parts).to_vec(),
            Hash::Sha256 => run::<sha2::Sha256>(parts),
            Hash::Sha384 => run::<sha2::Sha384>(parts),
            Hash::Sha512 => run::<sha2::Sha512>(parts),
        }
    }

    /// HMAC over this hash (RFC 2104), written once here because the SHA-1
    /// it must also cover is not a `Digest` this crate depends on.
    fn hmac(self, key: &[u8], data: &[u8]) -> Vec<u8> {
        let mut padded = if key.len() > self.block() {
            self.digest(&[key])
        } else {
            key.to_vec()
        };
        padded.resize(self.block(), 0);
        let inner_pad: Vec<u8> = padded.iter().map(|byte| byte ^ 0x36).collect();
        let outer_pad: Vec<u8> = padded.iter().map(|byte| byte ^ 0x5c).collect();
        let inner = self.digest(&[&inner_pad, data]);
        self.digest(&[&outer_pad, &inner])
    }
}

/// SHA-1, which Excel 2007's encryption and some Agile files use and which
/// the `sha2` crate does not carry. It is never used to protect anything
/// this application writes.
fn sha1(parts: &[&[u8]]) -> [u8; 20] {
    let mut state: [u32; 5] = [
        0x6745_2301,
        0xEFCD_AB89,
        0x98BA_DCFE,
        0x1032_5476,
        0xC3D2_E1F0,
    ];
    let length: usize = parts.iter().map(|part| part.len()).sum();
    let mut message: Vec<u8> = Vec::with_capacity(length + 72);
    for part in parts {
        message.extend_from_slice(part);
    }
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&(length as u64).wrapping_mul(8).to_be_bytes());
    for chunk in message.as_chunks::<64>().0 {
        let mut w = [0u32; 80];
        for (slot, word) in w.iter_mut().zip(chunk.as_chunks::<4>().0) {
            *slot = u32::from_be_bytes(*word);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = state;
        for (i, word) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | (!b & d), 0x5A82_7999),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let next = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(*word);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = next;
        }
        for (slot, value) in state.iter_mut().zip([a, b, c, d, e]) {
            *slot = slot.wrapping_add(value);
        }
    }
    let mut out = [0u8; 20];
    for (bytes, word) in out.as_chunks_mut::<4>().0.iter_mut().zip(state) {
        *bytes = word.to_be_bytes();
    }
    out
}

pub(super) fn utf16le(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

/// The password hashed with its salt and then rehashed `spins` times, each
/// round prefixed with its own number (MS-OFFCRYPTO 2.3.4.7 and 2.3.4.11).
/// The slowness is the point: it is what a guess costs an attacker.
fn spun_hash(hash: Hash, salt: &[u8], password: &str, spins: u32) -> Vec<u8> {
    let mut current = hash.digest(&[salt, &utf16le(password)]);
    for round in 0..spins {
        current = hash.digest(&[&round.to_le_bytes(), &current]);
    }
    current
}

/// `bytes` cut or padded with 0x36 to `length`, the rule MS-OFFCRYPTO uses
/// for both keys and IVs that come out of a hash.
fn fit(mut bytes: Vec<u8>, length: usize) -> Vec<u8> {
    bytes.resize(length, 0x36);
    bytes
}

/// The Agile key for one purpose: the spun hash finished with that purpose's
/// block key.
fn agile_key(hash: Hash, spun: &[u8], block: &[u8], key_bytes: usize) -> Vec<u8> {
    fit(hash.digest(&[spun, block]), key_bytes)
}

// ---------------------------------------------------------------- AES

fn cbc_run<C: BlockCipherEncrypt + BlockCipherDecrypt + KeyInit>(
    key: &[u8],
    iv: &[u8],
    data: &[u8],
    encrypting: bool,
) -> Result<Vec<u8>, CryptError> {
    let wrong = |_| damaged("a key or IV has the wrong length");
    if encrypting {
        let mode = cbc::Encryptor::<C>::new_from_slices(key, iv).map_err(wrong)?;
        Ok(mode.encrypt_padded_vec::<NoPadding>(data))
    } else {
        let mode = cbc::Decryptor::<C>::new_from_slices(key, iv).map_err(wrong)?;
        mode.decrypt_padded_vec::<NoPadding>(data)
            .map_err(|_| damaged("encrypted data has the wrong length"))
    }
}

/// AES in CBC mode over whole blocks, with the AES size the key's length
/// picks. Padding is the caller's business because every MS-OFFCRYPTO field
/// pads differently.
fn cbc(key: &[u8], iv: &[u8], data: &[u8], encrypting: bool) -> Result<Vec<u8>, CryptError> {
    if !data.len().is_multiple_of(16) {
        return Err(damaged("encrypted data is not a whole number of blocks"));
    }
    match key.len() {
        16 => cbc_run::<aes::Aes128>(key, iv, data, encrypting),
        24 => cbc_run::<aes::Aes192>(key, iv, data, encrypting),
        32 => cbc_run::<aes::Aes256>(key, iv, data, encrypting),
        other => Err(CryptError::Unsupported(format!("a {}-bit key", other * 8))),
    }
}

fn ecb_run<C: BlockCipherDecrypt + KeyInit>(
    key: &[u8],
    data: &[u8],
) -> Result<Vec<u8>, CryptError> {
    let cipher = C::new_from_slice(key).map_err(|_| damaged("the key has the wrong length"))?;
    let mut out = Vec::with_capacity(data.len());
    for chunk in data.as_chunks::<16>().0 {
        let mut block = aes::cipher::Block::<C>::try_from(&chunk[..])
            .map_err(|_| damaged("the cipher block size is not 16"))?;
        cipher.decrypt_block(&mut block);
        out.extend_from_slice(&block);
    }
    Ok(out)
}

/// AES in ECB mode, decrypting only: Standard encryption used it, and
/// nothing this application writes does.
fn ecb_decrypt(key: &[u8], data: &[u8]) -> Result<Vec<u8>, CryptError> {
    match key.len() {
        16 => ecb_run::<aes::Aes128>(key, data),
        24 => ecb_run::<aes::Aes192>(key, data),
        32 => ecb_run::<aes::Aes256>(key, data),
        other => Err(CryptError::Unsupported(format!("a {}-bit key", other * 8))),
    }
}

/// `data` with zeros added to a whole number of `block` bytes.
fn pad(data: &[u8], block: usize) -> Vec<u8> {
    let mut out = data.to_vec();
    out.resize(data.len().div_ceil(block) * block, 0);
    out
}

pub(super) fn random(length: usize) -> Result<Vec<u8>, CryptError> {
    let mut out = vec![0u8; length];
    getrandom::fill(&mut out)
        .map_err(|e| CryptError::Unsupported(format!("no random numbers are available: {e}")))?;
    Ok(out)
}

// ---------------------------------------------------------------- Agile

/// The cipher and hash settings shared by `keyData` and `encryptedKey`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Cipher {
    salt: Vec<u8>,
    block_size: usize,
    key_bits: usize,
    hash: Hash,
    hash_size: usize,
}

impl Cipher {
    fn key_bytes(&self) -> usize {
        self.key_bits / 8
    }
}

/// The password key encryptor's own fields.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PasswordKey {
    cipher: Cipher,
    spins: u32,
    verifier_input: Vec<u8>,
    verifier_value: Vec<u8>,
    key_value: Vec<u8>,
}

/// What an Agile `EncryptionInfo` descriptor says.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Descriptor {
    key_data: Cipher,
    integrity: Option<(Vec<u8>, Vec<u8>)>,
    password: PasswordKey,
}

fn attributes(tag: &quick_xml::events::BytesStart) -> Vec<(String, String)> {
    tag.attributes()
        .flatten()
        .map(|attribute| {
            let key = attribute.key.local_name().as_ref().to_string();
            (key, attribute.value.to_string())
        })
        .collect()
}

fn attribute<'a>(attributes: &'a [(String, String)], name: &str) -> Result<&'a str, CryptError> {
    attributes
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
        .ok_or_else(|| CryptError::Damaged(format!("the descriptor has no {name}")))
}

fn number(attributes: &[(String, String)], name: &str) -> Result<usize, CryptError> {
    attribute(attributes, name)?
        .trim()
        .parse()
        .map_err(|_| CryptError::Damaged(format!("the descriptor's {name} is not a number")))
}

fn base64(attributes: &[(String, String)], name: &str) -> Result<Vec<u8>, CryptError> {
    BASE64
        .decode(attribute(attributes, name)?.trim())
        .map_err(|_| CryptError::Damaged(format!("the descriptor's {name} is not base64")))
}

fn cipher_settings(attributes: &[(String, String)]) -> Result<Cipher, CryptError> {
    let algorithm = attribute(attributes, "cipherAlgorithm")?;
    if algorithm != "AES" {
        return Err(CryptError::Unsupported(format!("the {algorithm} cipher")));
    }
    let chaining = attribute(attributes, "cipherChaining")?;
    if chaining != "ChainingModeCBC" {
        return Err(CryptError::Unsupported(format!("{chaining} chaining")));
    }
    let hash_name = attribute(attributes, "hashAlgorithm")?;
    let hash = Hash::named(hash_name)
        .ok_or_else(|| CryptError::Unsupported(format!("the {hash_name} hash")))?;
    let key_bits = number(attributes, "keyBits")?;
    if ![128, 192, 256].contains(&key_bits) {
        return Err(CryptError::Unsupported(format!("{key_bits}-bit AES")));
    }
    let block_size = number(attributes, "blockSize")?;
    if block_size != 16 {
        return Err(damaged(
            "AES blocks are 16 bytes and the descriptor says otherwise",
        ));
    }
    let hash_size = number(attributes, "hashSize")?;
    if hash_size != hash.size() {
        return Err(damaged("the hash size does not match the hash"));
    }
    let salt = base64(attributes, "saltValue")?;
    if salt.is_empty() || salt.len() > 64 {
        return Err(damaged("the salt has an impossible length"));
    }
    Ok(Cipher {
        salt,
        block_size,
        key_bits,
        hash,
        hash_size,
    })
}

fn parse_descriptor(xml: &[u8]) -> Result<Descriptor, CryptError> {
    let xml = xml.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(xml);
    let text = std::str::from_utf8(xml).map_err(|_| damaged("the descriptor is not UTF-8"))?;
    let mut reader = quick_xml::Reader::from_str(text);
    let (mut key_data, mut integrity, mut password) = (None, None, None);
    loop {
        match reader.read_event() {
            Ok(quick_xml::events::Event::Start(tag) | quick_xml::events::Event::Empty(tag)) => {
                let found = attributes(&tag);
                match tag.local_name().as_ref() {
                    "keyData" => key_data = Some(cipher_settings(&found)?),
                    "dataIntegrity" => {
                        integrity = Some((
                            base64(&found, "encryptedHmacKey")?,
                            base64(&found, "encryptedHmacValue")?,
                        ));
                    }
                    // A certificate key encryptor is also an `encryptedKey`,
                    // without a spin count; only the password one opens
                    // with a password.
                    "encryptedKey"
                        if password.is_none()
                            && found.iter().any(|(key, _)| key == "spinCount") =>
                    {
                        let spins = u32::try_from(number(&found, "spinCount")?).unwrap_or(u32::MAX);
                        if spins > MAX_SPIN_COUNT {
                            return Err(damaged("the spin count is larger than Office allows"));
                        }
                        password = Some(PasswordKey {
                            cipher: cipher_settings(&found)?,
                            spins,
                            verifier_input: base64(&found, "encryptedVerifierHashInput")?,
                            verifier_value: base64(&found, "encryptedVerifierHashValue")?,
                            key_value: base64(&found, "encryptedKeyValue")?,
                        });
                    }
                    _ => {}
                }
            }
            Ok(quick_xml::events::Event::Eof) => break,
            Ok(_) => {}
            Err(_) => return Err(damaged("the descriptor is not well-formed XML")),
        }
    }
    let key_data = key_data.ok_or_else(|| damaged("the descriptor has no keyData"))?;
    let password =
        password.ok_or_else(|| unsupported("the file is not protected with a password"))?;
    Ok(Descriptor {
        key_data,
        integrity,
        password,
    })
}

/// The IV for one segment of the package, or for one of the integrity
/// fields: the key data salt hashed with a block key or segment number.
fn data_iv(key_data: &Cipher, block: &[u8]) -> Vec<u8> {
    fit(
        key_data.hash.digest(&[&key_data.salt, block]),
        key_data.block_size,
    )
}

/// The data key, if `password` is the one this descriptor was made with.
fn unlock(descriptor: &Descriptor, password: &str) -> Result<Vec<u8>, CryptError> {
    let encryptor = &descriptor.password;
    let cipher = &encryptor.cipher;
    let spun = spun_hash(cipher.hash, &cipher.salt, password, encryptor.spins);
    let iv = fit(cipher.salt.clone(), cipher.block_size);
    let key = |block: &[u8]| agile_key(cipher.hash, &spun, block, cipher.key_bytes());

    let input = cbc(
        &key(&BLOCK_VERIFIER_INPUT),
        &iv,
        &encryptor.verifier_input,
        false,
    )?;
    let value = cbc(
        &key(&BLOCK_VERIFIER_VALUE),
        &iv,
        &encryptor.verifier_value,
        false,
    )?;
    let salt_size = cipher.salt.len();
    if input.len() < salt_size || value.len() < cipher.hash_size {
        return Err(damaged("the password verifier is cut short"));
    }
    if cipher.hash.digest(&[&input[..salt_size]]) != value[..cipher.hash_size] {
        return Err(CryptError::WrongPassword);
    }
    let secret = cbc(&key(&BLOCK_KEY_VALUE), &iv, &encryptor.key_value, false)?;
    let wanted = descriptor.key_data.key_bytes();
    if secret.len() < wanted {
        return Err(damaged("the encrypted key is cut short"));
    }
    Ok(secret[..wanted].to_vec())
}

fn decrypt_agile(xml: &[u8], package: &[u8], password: &str) -> Result<Vec<u8>, CryptError> {
    let descriptor = parse_descriptor(xml)?;
    let secret = unlock(&descriptor, password)?;
    let key_data = &descriptor.key_data;

    if let Some((hmac_key, hmac_value)) = &descriptor.integrity {
        let size = key_data.hash_size;
        let salt = cbc(
            &secret,
            &data_iv(key_data, &BLOCK_HMAC_KEY),
            hmac_key,
            false,
        )?;
        let expected = cbc(
            &secret,
            &data_iv(key_data, &BLOCK_HMAC_VALUE),
            hmac_value,
            false,
        )?;
        if salt.len() < size || expected.len() < size {
            return Err(damaged("the integrity check is cut short"));
        }
        if key_data.hash.hmac(&salt[..size], package) != expected[..size] {
            return Err(damaged("its contents do not match its integrity check"));
        }
    }

    let (size, body) = package_size(package)?;
    let mut plain = Vec::with_capacity(body.len());
    for (index, segment) in body.chunks(SEGMENT).enumerate() {
        let index = u32::try_from(index).map_err(|_| damaged("the package is too large"))?;
        // A writer that did not pad its last segment leaves a few bytes
        // that cannot be decrypted; they can only be padding past `size`.
        let whole = &segment[..segment.len() - segment.len() % 16];
        plain.extend(cbc(
            &secret,
            &data_iv(key_data, &index.to_le_bytes()),
            whole,
            false,
        )?);
    }
    finish(plain, size)
}

/// The declared plain size at the front of `EncryptedPackage`, and the
/// encrypted bytes after it.
fn package_size(package: &[u8]) -> Result<(usize, &[u8]), CryptError> {
    let (head, body) = package
        .split_at_checked(8)
        .ok_or_else(|| damaged("the encrypted package is cut short"))?;
    let mut size = [0u8; 8];
    size.copy_from_slice(head);
    let size = usize::try_from(u64::from_le_bytes(size))
        .map_err(|_| damaged("the package is too large"))?;
    Ok((size, body))
}

fn finish(mut plain: Vec<u8>, size: usize) -> Result<Vec<u8>, CryptError> {
    if size > plain.len() {
        return Err(damaged("the encrypted package is shorter than it says"));
    }
    plain.truncate(size);
    Ok(plain)
}

/// The two streams of an Agile encrypted file: `EncryptionInfo` and
/// `EncryptedPackage`. Separate from `container` so the tests can damage
/// the package before it is wrapped, and taking the spin count so they need
/// not pay for Excel's full strength every time.
fn seal(package: &[u8], password: &str, spins: u32) -> Result<(Vec<u8>, Vec<u8>), CryptError> {
    let hash = Hash::Sha512;
    let key_data = Cipher {
        salt: random(16)?,
        block_size: 16,
        key_bits: 256,
        hash,
        hash_size: hash.size(),
    };
    let secret = random(key_data.key_bytes())?;

    let mut sealed = (package.len() as u64).to_le_bytes().to_vec();
    for (index, segment) in package.chunks(SEGMENT).enumerate() {
        let index = u32::try_from(index).map_err(|_| unsupported("a package this large"))?;
        sealed.extend(cbc(
            &secret,
            &data_iv(&key_data, &index.to_le_bytes()),
            &pad(segment, 16),
            true,
        )?);
    }

    // The HMAC key is a random salt as long as the hash, and the HMAC covers
    // the whole stream including its size prefix (MS-OFFCRYPTO 2.3.4.14).
    let hmac_salt = random(hash.size())?;
    let hmac_value = hash.hmac(&hmac_salt, &sealed);
    let encrypted_hmac_key = cbc(
        &secret,
        &data_iv(&key_data, &BLOCK_HMAC_KEY),
        &pad(&hmac_salt, 16),
        true,
    )?;
    let encrypted_hmac_value = cbc(
        &secret,
        &data_iv(&key_data, &BLOCK_HMAC_VALUE),
        &pad(&hmac_value, 16),
        true,
    )?;

    let password_salt = random(16)?;
    let spun = spun_hash(hash, &password_salt, password, spins);
    let key = |block: &[u8]| agile_key(hash, &spun, block, 32);
    let verifier = random(16)?;
    let verifier_input = cbc(&key(&BLOCK_VERIFIER_INPUT), &password_salt, &verifier, true)?;
    let verifier_value = cbc(
        &key(&BLOCK_VERIFIER_VALUE),
        &password_salt,
        &pad(&hash.digest(&[&verifier]), 16),
        true,
    )?;
    let key_value = cbc(&key(&BLOCK_KEY_VALUE), &password_salt, &secret, true)?;

    let common = "blockSize=\"16\" keyBits=\"256\" hashSize=\"64\" cipherAlgorithm=\"AES\" \
                  cipherChaining=\"ChainingModeCBC\" hashAlgorithm=\"SHA512\"";
    let xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\r\n\
         <encryption xmlns=\"http://schemas.microsoft.com/office/2006/encryption\" \
         xmlns:p=\"http://schemas.microsoft.com/office/2006/keyEncryptor/password\" \
         xmlns:c=\"http://schemas.microsoft.com/office/2006/keyEncryptor/certificate\">\
         <keyData saltSize=\"16\" {common} saltValue=\"{}\"/>\
         <dataIntegrity encryptedHmacKey=\"{}\" encryptedHmacValue=\"{}\"/>\
         <keyEncryptors><keyEncryptor uri=\"{PASSWORD_KEY_ENCRYPTOR}\">\
         <p:encryptedKey spinCount=\"{spins}\" saltSize=\"16\" {common} saltValue=\"{}\" \
         encryptedVerifierHashInput=\"{}\" encryptedVerifierHashValue=\"{}\" encryptedKeyValue=\"{}\"/>\
         </keyEncryptor></keyEncryptors></encryption>",
        BASE64.encode(&key_data.salt),
        BASE64.encode(&encrypted_hmac_key),
        BASE64.encode(&encrypted_hmac_value),
        BASE64.encode(&password_salt),
        BASE64.encode(&verifier_input),
        BASE64.encode(&verifier_value),
        BASE64.encode(&key_value),
    );
    // Version 4.4 and flags 0x40 (fAgile) are what mark the descriptor as
    // Agile; Excel reads nothing else from these eight bytes.
    let mut info = vec![4, 0, 4, 0, 0x40, 0, 0, 0];
    info.extend_from_slice(xml.as_bytes());
    Ok((info, sealed))
}

// ---------------------------------------------------------------- container

/// A length-prefixed UTF-16 string padded to four bytes (`UNICODE-LP-P4`,
/// MS-OFFCRYPTO 2.1.2), the only string shape the data space streams use.
fn lp_p4(out: &mut Vec<u8>, text: &str) {
    let bytes = utf16le(text);
    out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&bytes);
    out.resize(out.len().div_ceil(4) * 4, 0);
}

fn words(out: &mut Vec<u8>, values: &[u32]) {
    for value in values {
        out.extend_from_slice(&value.to_le_bytes());
    }
}

/// Reader, updater and writer versions, all 1.0.
fn versions(out: &mut Vec<u8>) {
    for _ in 0..3 {
        out.extend_from_slice(&[1, 0, 0, 0]);
    }
}

/// The `\u{6}DataSpaces` streams of MS-OFFCRYPTO 2.1 that declare the
/// `EncryptedPackage` stream to be encrypted by the strong encryption
/// transform. They never change with the password or the content.
fn data_spaces() -> Vec<(&'static str, Vec<u8>)> {
    let mut version = Vec::new();
    lp_p4(&mut version, "Microsoft.Container.DataSpaces");
    versions(&mut version);

    // One map entry: the stream EncryptedPackage is in the data space
    // StrongEncryptionDataSpace. The entry's length counts itself.
    let mut entry = Vec::new();
    words(&mut entry, &[1, 0]);
    lp_p4(&mut entry, "EncryptedPackage");
    lp_p4(&mut entry, "StrongEncryptionDataSpace");
    let mut map = Vec::new();
    words(&mut map, &[8, 1, entry.len() as u32 + 4]);
    map.extend(entry);

    let mut space = Vec::new();
    words(&mut space, &[8, 1]);
    lp_p4(&mut space, "StrongEncryptionTransform");

    // TransformLength counts the bytes before the transform's name: itself,
    // the type, and the length-prefixed ID.
    let mut id = Vec::new();
    lp_p4(&mut id, "{FF9A3F03-56EF-4613-BDD5-5A41C1D07246}");
    let mut primary = Vec::new();
    words(&mut primary, &[8 + id.len() as u32, 1]);
    primary.extend(id);
    lp_p4(&mut primary, "Microsoft.Container.EncryptionTransform");
    versions(&mut primary);
    // An EncryptionTransformInfo with an empty name, block size and cipher
    // mode zero, and the reserved field 4, as Excel writes it.
    words(&mut primary, &[0, 0, 0, 4]);

    vec![
        ("/\u{6}DataSpaces/Version", version),
        ("/\u{6}DataSpaces/DataSpaceMap", map),
        (
            "/\u{6}DataSpaces/DataSpaceInfo/StrongEncryptionDataSpace",
            space,
        ),
        (
            "/\u{6}DataSpaces/TransformInfo/StrongEncryptionTransform/\u{6}Primary",
            primary,
        ),
    ]
}

/// The compound file Excel expects, holding the two encryption streams and
/// the data space declarations.
fn container(info: &[u8], package: &[u8]) -> Result<Vec<u8>, CryptError> {
    let failed =
        |e: std::io::Error| CryptError::Unsupported(format!("the file could not be built: {e}"));
    let mut file =
        cfb::CompoundFile::create_with_version(cfb::Version::V3, Cursor::new(Vec::new()))
            .map_err(failed)?;
    for storage in [
        "/\u{6}DataSpaces",
        "/\u{6}DataSpaces/DataSpaceInfo",
        "/\u{6}DataSpaces/TransformInfo",
        "/\u{6}DataSpaces/TransformInfo/StrongEncryptionTransform",
    ] {
        file.create_storage(storage).map_err(failed)?;
    }
    let mut streams = data_spaces();
    streams.push(("/EncryptionInfo", info.to_vec()));
    streams.push(("/EncryptedPackage", package.to_vec()));
    for (path, bytes) in streams {
        let mut stream = file.create_stream(path).map_err(failed)?;
        stream.write_all(&bytes).map_err(failed)?;
    }
    file.flush().map_err(failed)?;
    Ok(file.into_inner().into_inner())
}

// ---------------------------------------------------------------- Standard

fn le32(bytes: &[u8], at: usize) -> Result<u32, CryptError> {
    bytes
        .get(at..at.saturating_add(4))
        .filter(|b| b.len() == 4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .ok_or_else(|| damaged("the encryption information is cut short"))
}

/// The Standard encryption key (MS-OFFCRYPTO 2.3.4.7): the spun SHA-1 hash
/// finished with block number zero, then stretched through the two HMAC
/// style pads to the key length.
fn standard_key(salt: &[u8], password: &str, key_bytes: usize) -> Vec<u8> {
    let spun = spun_hash(Hash::Sha1, salt, password, 50_000);
    let finished = sha1(&[&spun, &0u32.to_le_bytes()]);
    let stretch = |byte: u8| {
        let mut buffer = [byte; 64];
        for (slot, value) in buffer.iter_mut().zip(finished) {
            *slot ^= value;
        }
        sha1(&[&buffer])
    };
    let mut key = stretch(0x36).to_vec();
    key.extend_from_slice(&stretch(0x5c));
    key.truncate(key_bytes);
    key
}

fn decrypt_standard(info: &[u8], package: &[u8], password: &str) -> Result<Vec<u8>, CryptError> {
    const FLAG_CRYPTO_API: u32 = 0x04;
    const FLAG_EXTERNAL: u32 = 0x10;
    const FLAG_AES: u32 = 0x20;
    let flags = le32(info, 4)?;
    if flags & FLAG_EXTERNAL != 0 {
        return Err(unsupported("encryption by an external provider"));
    }
    if flags & FLAG_AES == 0 || flags & FLAG_CRYPTO_API == 0 {
        return Err(unsupported("RC4 encryption"));
    }
    let header_size = le32(info, 8)? as usize;
    let header = 12;
    let algorithm = le32(info, header + 8)?;
    let hash_algorithm = le32(info, header + 12)?;
    let key_bits = le32(info, header + 16)? as usize;
    if !matches!(algorithm, 0 | 0x660E | 0x660F | 0x6610) {
        return Err(CryptError::Unsupported(format!("cipher 0x{algorithm:04X}")));
    }
    if !matches!(hash_algorithm, 0 | 0x8004) {
        return Err(CryptError::Unsupported(format!(
            "hash 0x{hash_algorithm:04X}"
        )));
    }
    if ![128, 192, 256].contains(&key_bits) {
        return Err(CryptError::Unsupported(format!("{key_bits}-bit AES")));
    }

    let verifier = header
        .checked_add(header_size)
        .ok_or_else(|| damaged("the header size is impossible"))?;
    if le32(info, verifier)? != 16 {
        return Err(damaged("the salt is not 16 bytes"));
    }
    let field = |at: usize, length: usize| {
        let start = verifier.saturating_add(at);
        info.get(start..start.saturating_add(length))
            .filter(|bytes| bytes.len() == length)
            .ok_or_else(|| damaged("the password verifier is cut short"))
    };
    let salt = field(4, 16)?;
    let encrypted_verifier = field(20, 16)?;
    if le32(info, verifier.saturating_add(36))? != 20 {
        return Err(damaged("the verifier hash is not SHA-1"));
    }
    let encrypted_hash = field(40, 32)?;

    let key = standard_key(salt, password, key_bits / 8);
    let plain_verifier = ecb_decrypt(&key, encrypted_verifier)?;
    let plain_hash = ecb_decrypt(&key, encrypted_hash)?;
    if sha1(&[&plain_verifier]) != plain_hash[..20] {
        return Err(CryptError::WrongPassword);
    }
    let (size, body) = package_size(package)?;
    let whole = &body[..body.len() - body.len() % 16];
    finish(ecb_decrypt(&key, whole)?, size)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    /// A file name of its own for each test that needs one, since the tests
    /// run side by side.
    fn scratch(what: &str) -> std::path::PathBuf {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        std::env::temp_dir().join(format!("aos-crypt-{what}-{}-{n}.xlsx", std::process::id()))
    }

    /// A workbook as the zip an .xlsx is.
    fn xlsx() -> Vec<u8> {
        let mut book = crate::Book::new();
        book.set_input(0, crate::CellRef::new(0, 0), "Locked away").expect("types");
        let path = scratch("save");
        crate::io::save(&book, &path, crate::io::FileFormat::Xlsx, 0).expect("a workbook writes");
        let bytes = std::fs::read(&path).expect("reads back");
        let _ = std::fs::remove_file(&path);
        bytes
    }

    /// A zip read back as a workbook.
    fn workbook(bytes: &[u8]) -> crate::Book {
        let path = scratch("open");
        std::fs::write(&path, bytes).expect("writes");
        let book = crate::io::open(&path).expect("reads as a workbook");
        let _ = std::fs::remove_file(&path);
        book
    }

    fn sealed(package: &[u8], password: &str) -> Vec<u8> {
        let (info, sealed) = seal(package, password, 10).expect("seals");
        container(&info, &sealed).expect("wraps")
    }

    /// SHA-1 is written here by hand, so it is pinned to Python's
    /// `hashlib.sha1`, including a message longer than one block and split
    /// across parts.
    #[test]
    fn sha1_matches_hashlib() {
        assert_eq!(
            hex(&sha1(&[b"abc"])),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        let long: Vec<u8> = (0..200u32).map(|i| (i * 7 % 256) as u8).collect();
        // hashlib.sha1(bytes(i * 7 % 256 for i in range(200))).hexdigest()
        assert_eq!(
            hex(&sha1(&[&long[..90], &long[90..]])),
            "6071e0338c68d8fbc6ce92fe6ba208fea2b68cf1"
        );
    }

    /// The hand-written HMAC against the `hmac` crate for SHA-512, and
    /// against RFC 2202 test case 2 (confirmed with Python's `hmac`) for
    /// SHA-1.
    #[test]
    fn hmac_matches_references() {
        use hmac::{KeyInit as _, Mac};
        let key = [0x0bu8; 64];
        let data = b"the whole EncryptedPackage stream";
        let mut reference =
            hmac::Hmac::<sha2::Sha512>::new_from_slice(&key).expect("any key length");
        reference.update(data);
        assert_eq!(
            Hash::Sha512.hmac(&key, data),
            reference.finalize().into_bytes().to_vec()
        );
        let long_key = [0x42u8; 200];
        let mut reference =
            hmac::Hmac::<sha2::Sha256>::new_from_slice(&long_key).expect("any key length");
        reference.update(data);
        assert_eq!(
            Hash::Sha256.hmac(&long_key, data),
            reference.finalize().into_bytes().to_vec()
        );
        assert_eq!(
            hex(&Hash::Sha1.hmac(b"Jefe", b"what do ya want for nothing?")),
            "effcdf6ae5eb2fa2d27416d5f184df9c259a7c79"
        );
    }

    /// Known answers for both key derivations. The expected bytes were
    /// computed with Python's `hashlib` by a separate script written from
    /// MS-OFFCRYPTO 2.3.4.7 and 2.3.4.11, not from this code: salt 00..0f,
    /// password "Password1234_", 1000 spins for Agile and 50000 for
    /// Standard.
    #[test]
    fn keys_match_an_independent_derivation() {
        let salt: Vec<u8> = (0u8..16).collect();
        let spun = spun_hash(Hash::Sha512, &salt, "Password1234_", 1000);
        assert_eq!(
            hex(&agile_key(Hash::Sha512, &spun, &BLOCK_KEY_VALUE, 32)),
            "0eca72220b02780cdf466d0c4faad79eee5953901d8979cbaff645d4b711dc2f"
        );
        let spun = spun_hash(Hash::Sha1, &salt, "Password1234_", 1000);
        assert_eq!(
            hex(&agile_key(Hash::Sha1, &spun, &BLOCK_VERIFIER_INPUT, 16)),
            "b89b55e9c16e251ae089deba9a60a146"
        );
        assert_eq!(
            hex(&standard_key(&salt, "Password1234_", 16)),
            "340fc93a8e2154db8304d055df81cebc"
        );
    }

    /// One file at Excel's full strength, opened again and read as a
    /// workbook.
    #[test]
    fn full_strength_round_trip() {
        let package = xlsx();
        let encrypted = encrypt(&package, "correct horse").expect("encrypts");
        assert!(is_encrypted(&encrypted));
        assert!(!is_encrypted(&package));
        let opened = decrypt(&encrypted, "correct horse").expect("decrypts");
        assert_eq!(opened, package);
        let book = workbook(&opened);
        assert_eq!(book.view(0, crate::CellRef::new(0, 0)).text, "Locked away");
    }

    #[test]
    fn package_longer_than_a_segment_round_trips() {
        let package: Vec<u8> = (0..10_000u32).map(|i| (i % 251) as u8).collect();
        assert_eq!(
            decrypt(&sealed(&package, "pässwörd"), "pässwörd").expect("decrypts"),
            package
        );
        assert_eq!(
            decrypt(&sealed(&[], "x"), "x").expect("decrypts"),
            Vec::<u8>::new()
        );
    }

    #[test]
    fn wrong_password_is_refused() {
        let encrypted = sealed(&xlsx(), "right");
        assert_eq!(decrypt(&encrypted, "wrong"), Err(CryptError::WrongPassword));
        assert_eq!(decrypt(&encrypted, ""), Err(CryptError::WrongPassword));
    }

    #[test]
    fn tampered_package_is_damaged() {
        let (info, mut package) = seal(&xlsx(), "pw", 10).expect("seals");
        let middle = package.len() / 2;
        package[middle] ^= 1;
        let encrypted = container(&info, &package).expect("wraps");
        assert!(matches!(
            decrypt(&encrypted, "pw"),
            Err(CryptError::Damaged(_))
        ));
    }

    #[test]
    fn descriptor_carries_words_parameters() {
        let (info, _) = seal(b"zip", "pw", 100_000).expect("seals");
        assert_eq!(&info[..8], &[4, 0, 4, 0, 0x40, 0, 0, 0]);
        let descriptor = parse_descriptor(&info[8..]).expect("parses");
        assert_eq!(descriptor.password.spins, 100_000);
        assert_eq!(descriptor.key_data.hash, Hash::Sha512);
        assert_eq!(descriptor.key_data.key_bits, 256);
        assert_eq!(descriptor.password.cipher.salt.len(), 16);
        assert!(descriptor.integrity.is_some());
    }

    /// The data space streams against the byte layout MS-OFFCRYPTO 2.1
    /// gives: a 0x68 byte map entry, a 0x58 byte transform header and a 60
    /// byte feature name.
    #[test]
    fn data_spaces_match_the_specification_layout() {
        let streams = data_spaces();
        let map = &streams[1].1;
        assert_eq!(&map[..12], &[8, 0, 0, 0, 1, 0, 0, 0, 0x68, 0, 0, 0]);
        assert_eq!(map.len(), 8 + 0x68);
        let primary = &streams[3].1;
        assert_eq!(&primary[..8], &[0x58, 0, 0, 0, 1, 0, 0, 0]);
        assert_eq!(&streams[0].1[..4], &[0x3C, 0, 0, 0]);
    }

    #[test]
    fn rubbish_is_not_encrypted_and_does_not_decrypt() {
        assert!(!is_encrypted(b""));
        assert!(!is_encrypted(&CFB_MAGIC));
        assert!(matches!(
            decrypt(b"PK\x03\x04", "pw"),
            Err(CryptError::Damaged(_))
        ));
        let mut fake = CFB_MAGIC.to_vec();
        fake.extend(std::iter::repeat_n(0xAB, 2000));
        assert!(decrypt(&fake, "pw").is_err());
        let encrypted = sealed(b"zip", "pw");
        for cut in [0, 7, 512, 1024] {
            assert!(decrypt(&encrypted[..cut], "pw").is_err());
        }
        // Cutting into the zero padding at the end of a sector can leave a
        // file that still opens, so every other cut only has to not panic,
        // and whatever it returns must be the package or an error.
        for cut in (0..encrypted.len()).step_by(31) {
            if let Ok(plain) = decrypt(&encrypted[..cut], "pw") {
                assert_eq!(plain, b"zip");
            }
        }
    }

    /// A Standard encrypted file as Excel 2007 laid it out: version 3.2,
    /// flags fCryptoAPI and fAES, an EncryptionHeader and a verifier, and the
    /// package in AES-128 ECB.
    fn standard_file(package: &[u8], password: &str) -> Vec<u8> {
        fn ecb_encrypt(key: &[u8], data: &[u8]) -> Vec<u8> {
            let cipher = aes::Aes128::new_from_slice(key).expect("16 bytes");
            let mut out = Vec::new();
            for chunk in data.as_chunks::<16>().0 {
                let mut block = aes::Block::from(*chunk);
                cipher.encrypt_block(&mut block);
                out.extend_from_slice(&block);
            }
            out
        }
        let salt = [7u8; 16];
        let key = standard_key(&salt, password, 16);
        let verifier = [9u8; 16];
        let mut info = vec![3, 0, 2, 0];
        words(&mut info, &[0x24]);
        let csp = utf16le("Microsoft Enhanced RSA and AES Cryptographic Provider\0");
        words(&mut info, &[32 + csp.len() as u32]);
        words(&mut info, &[0x24, 0, 0x660E, 0x8004, 128, 0x18, 0, 0]);
        info.extend(csp);
        words(&mut info, &[16]);
        info.extend_from_slice(&salt);
        info.extend(ecb_encrypt(&key, &verifier));
        words(&mut info, &[20]);
        info.extend(ecb_encrypt(&key, &pad(&sha1(&[&verifier]), 16)));
        let mut sealed = (package.len() as u64).to_le_bytes().to_vec();
        sealed.extend(ecb_encrypt(&key, &pad(package, 16)));
        container(&info, &sealed).expect("wraps")
    }

    #[test]
    fn standard_encryption_opens() {
        let package = xlsx();
        let file = standard_file(&package, "Excel 2007");
        assert!(is_encrypted(&file));
        assert_eq!(decrypt(&file, "Excel 2007").expect("decrypts"), package);
        assert_eq!(decrypt(&file, "word 2007"), Err(CryptError::WrongPassword));
    }
}
