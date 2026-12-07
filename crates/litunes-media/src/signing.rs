//! Grappa `.cig` operation signing for `com.apple.atc` Media / Ringtone sync.
//! Ported from MIT-licensed `rustunes` (`crates/music-protocol/src/protocol/signing.rs`).

use aes::{
    Aes128,
    cipher::{BlockDecryptMut, BlockEncrypt, KeyInit, KeyIvInit, block_padding::NoPadding},
};
use anyhow::{Result, ensure};
use hmac::{Hmac, Mac};
use sha1::Sha1;

pub const MAX_OPERATION_BYTES: usize = 4 * 1024 * 1024;

pub const HOST_REQUEST: [u8; 84] = [
    0x01, 0x01, 0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x11,
    0x11, 0x11, 0x04, 0x40, 0xbc, 0x27, 0x85, 0xe0, 0xdb, 0xf1, 0x66, 0x36, 0x1e, 0x07, 0x98, 0x0a,
    0x5e, 0xa4, 0x8d, 0xba, 0x95, 0xb3, 0xb8, 0xea, 0x26, 0x5d, 0x62, 0xae, 0xfe, 0xa5, 0x1b, 0xb7,
    0xb1, 0x90, 0xe0, 0xb7, 0x71, 0x26, 0x29, 0x0a, 0xd3, 0x9b, 0xb1, 0x3f, 0xec, 0xc0, 0x8c, 0x25,
    0xa9, 0x56, 0x1c, 0x51, 0x7a, 0xc1, 0x1e, 0x64, 0x90, 0x5d, 0xa0, 0x29, 0xe6, 0x1b, 0xdf, 0xd0,
    0xba, 0x22, 0xc3, 0x13,
];

const WRAP_KEY: [u8; 16] = [
    0x77, 0x76, 0xeb, 0x98, 0xab, 0x6c, 0xe6, 0x02, 0xe8, 0xe8, 0x92, 0xe4, 0x1b, 0xa7, 0xe9, 0x15,
];
const KEY_XOR: [u8; 16] = [
    0xc6, 0xc7, 0xc4, 0xc5, 0xca, 0xcb, 0xc8, 0xc9, 0xce, 0xcf, 0xcc, 0xcd, 0xb2, 0xb3, 0xb0, 0xb1,
];
const TAG_XOR: [u8; 20] = [
    0xf9, 0xfa, 0xfb, 0xfc, 0xfd, 0xfe, 0xff, 0xf0, 0xf1, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xe8,
    0xe9, 0xea, 0xeb, 0xec,
];

pub struct FixedHostSession {
    key: [u8; 16],
    tag_mask: [u8; 20],
}

fn decode_reply(request: &[u8], reply: &[u8]) -> Result<[u8; 64]> {
    ensure!(request == HOST_REQUEST, "unsupported Grappa host request");
    ensure!(
        reply.len() == 83,
        "Grappa reply must contain exactly 83 bytes"
    );
    ensure!(
        reply[..2] == [1, 1] && reply[18] == 64,
        "unsupported Grappa reply envelope"
    );
    let mut decoded: [u8; 64] = reply[19..83].try_into()?;
    cbc::Decryptor::<Aes128>::new_from_slices(&[0x95; 16], &reply[2..18])
        .map_err(|_| anyhow::anyhow!("invalid fixed Grappa cipher dimensions"))?
        .decrypt_padded_mut::<NoPadding>(&mut decoded)
        .map_err(|_| anyhow::anyhow!("invalid Grappa ciphertext length"))?;
    Ok(decoded)
}

impl FixedHostSession {
    pub fn from_reply(request: &[u8], reply: &[u8]) -> Result<Self> {
        let decoded = decode_reply(request, reply)?;
        let mut key = [0_u8; 16];
        for (i, byte) in key.iter_mut().enumerate() {
            *byte = decoded[1 + i] ^ decoded[39 + i] ^ KEY_XOR[i];
        }
        Aes128::new(&WRAP_KEY.into()).encrypt_block((&mut key).into());
        let mut tag_mask = [0_u8; 20];
        for (i, byte) in tag_mask.iter_mut().enumerate() {
            *byte = decoded[18 + i] ^ TAG_XOR[i];
        }
        Ok(Self { key, tag_mask })
    }

    pub fn sign(&self, operation: &[u8]) -> Result<[u8; 21]> {
        ensure!(
            !operation.is_empty() && operation.len() <= MAX_OPERATION_BYTES,
            "operation length must be between 1 byte and 4 MiB"
        );
        let mut mac = <Hmac<Sha1> as Mac>::new_from_slice(&self.key)
            .map_err(|_| anyhow::anyhow!("invalid Grappa HMAC key length"))?;
        mac.update(operation);
        let tag = mac.finalize().into_bytes();
        let mut sidecar = [0_u8; 21];
        sidecar[0] = 1;
        for (i, byte) in sidecar[1..].iter_mut().enumerate() {
            *byte = tag[i] ^ self.tag_mask[i];
        }
        Ok(sidecar)
    }
}
