// SPDX-FileCopyrightText: 2026 Uncore <https://github.com/uncor3>
// SPDX-License-Identifier: GPL-3.0-or-later

use aes::Aes128;
use aes::cipher::{Block, BlockCipherDecrypt, KeyInit};

/// Audio packet cipher using AES-128-CBC.
///
/// In AirPlay audio streaming (RAOP), audio packets are encrypted with AES-CBC.
/// The IV is reset to the stream IV for each packet. Trailing bytes smaller than
/// a 16-byte block are left unencrypted.
#[derive(Clone)]
pub struct AudioCipher {
    cipher: Aes128,
    iv: [u8; 16],
}

impl AudioCipher {
    /// Create a new audio cipher with a 16-byte key and 16-byte initialization vector.
    pub fn new(key: &[u8; 16], iv: &[u8; 16]) -> Self {
        Self {
            cipher: Aes128::new(key.into()),
            iv: *iv,
        }
    }

    /// Decrypt an audio payload in-place.
    ///
    /// The function decrypts all full 16-byte blocks with AES-128-CBC using the
    /// initial IV, leaving any remaining trailing bytes (< 16) as-is.
    pub fn decrypt(&self, payload: &mut [u8]) {
        let full_blocks_len = (payload.len() / 16) * 16;
        let mut prev_ciphertext = self.iv;

        for chunk in payload[..full_blocks_len].chunks_exact_mut(16) {
            let cur_ciphertext = <[u8; 16]>::try_from(&*chunk).expect("16-byte chunk");
            let block = <&mut Block<Aes128>>::try_from(&mut *chunk).expect("16-byte chunk");
            self.cipher.decrypt_block(block);
            for (p, iv_byte) in chunk.iter_mut().zip(&prev_ciphertext) {
                *p ^= *iv_byte;
            }
            prev_ciphertext = cur_ciphertext;
        }
    }
}
