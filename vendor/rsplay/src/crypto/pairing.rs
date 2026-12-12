// SPDX-FileCopyrightText: 2026 Uncore <https://github.com/uncor3>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Legacy AirPlay Ed25519/X25519 pair-setup and pair-verify.

use aes::Aes128;
use ctr::cipher::{KeyIvInit, StreamCipher};
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use rand::rngs::OsRng;
use sha2::{Digest, Sha512};
use x25519_dalek::{PublicKey, StaticSecret};

type Aes128Ctr = ctr::Ctr128BE<Aes128>;

#[derive(Clone)]
pub struct PairingIdentity {
    signing_key: SigningKey,
}

impl PairingIdentity {
    pub fn from_seed(seed: [u8; 32]) -> Self {
        Self {
            signing_key: SigningKey::from_bytes(&seed),
        }
    }

    pub fn generate() -> Self {
        Self {
            signing_key: SigningKey::generate(&mut OsRng),
        }
    }

    pub fn seed(&self) -> [u8; 32] {
        self.signing_key.to_bytes()
    }

    pub fn public_key(&self) -> [u8; 32] {
        self.signing_key.verifying_key().to_bytes()
    }
}

pub struct PairVerifySession {
    client_curve_key: [u8; 32],
    server_curve_key: [u8; 32],
    client_signing_key: VerifyingKey,
    shared_secret: [u8; 32],
}

impl PairVerifySession {
    pub fn begin(
        identity: &PairingIdentity,
        client_curve_key: [u8; 32],
        client_signing_key: [u8; 32],
    ) -> Result<(Self, [u8; 96]), &'static str> {
        let client_signing_key = VerifyingKey::from_bytes(&client_signing_key)
            .map_err(|_| "invalid client Ed25519 public key")?;
        let server_secret = StaticSecret::random_from_rng(OsRng);
        let server_public = PublicKey::from(&server_secret);
        let shared_secret = server_secret
            .diffie_hellman(&PublicKey::from(client_curve_key))
            .to_bytes();

        let server_curve_key = server_public.to_bytes();
        let mut signed_data = [0u8; 64];
        signed_data[..32].copy_from_slice(&server_curve_key);
        signed_data[32..].copy_from_slice(&client_curve_key);

        let mut encrypted_signature = identity.signing_key.sign(&signed_data).to_bytes();
        let (key, iv) = verification_key_iv(&shared_secret);
        Aes128Ctr::new(&key.into(), &iv.into()).apply_keystream(&mut encrypted_signature);

        let mut response = [0u8; 96];
        response[..32].copy_from_slice(&server_curve_key);
        response[32..].copy_from_slice(&encrypted_signature);

        Ok((
            Self {
                client_curve_key,
                server_curve_key,
                client_signing_key,
                shared_secret,
            },
            response,
        ))
    }

    pub fn finish(self, encrypted_signature: [u8; 64]) -> Result<[u8; 32], &'static str> {
        let (key, iv) = verification_key_iv(&self.shared_secret);
        let mut cipher = Aes128Ctr::new(&key.into(), &iv.into());

        // Both signatures occupy consecutive regions of the same AirPlay CTR
        // keystream. Skip the 64 bytes consumed by the receiver signature.
        let mut skipped = [0u8; 64];
        cipher.apply_keystream(&mut skipped);

        let mut signature_bytes = encrypted_signature;
        cipher.apply_keystream(&mut signature_bytes);
        let signature = Signature::from_bytes(&signature_bytes);

        let mut signed_data = [0u8; 64];
        signed_data[..32].copy_from_slice(&self.client_curve_key);
        signed_data[32..].copy_from_slice(&self.server_curve_key);
        self.client_signing_key
            .verify(&signed_data, &signature)
            .map_err(|_| "client pair-verify signature did not verify")?;

        Ok(self.shared_secret)
    }
}

fn verification_key_iv(shared_secret: &[u8; 32]) -> ([u8; 16], [u8; 16]) {
    fn derive(label: &[u8], shared_secret: &[u8; 32]) -> [u8; 16] {
        let mut hash = Sha512::new();
        hash.update(label);
        hash.update(shared_secret);
        let digest = hash.finalize();
        let mut output = [0u8; 16];
        output.copy_from_slice(&digest[..16]);
        output
    }

    (
        derive(b"Pair-Verify-AES-Key", shared_secret),
        derive(b"Pair-Verify-AES-IV", shared_secret),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completes_legacy_pair_verify_handshake() {
        let receiver = PairingIdentity::from_seed([0x11; 32]);
        let client_signing = SigningKey::from_bytes(&[0x22; 32]);
        let client_secret = StaticSecret::from([0x33; 32]);
        let client_curve_key = PublicKey::from(&client_secret).to_bytes();

        let (session, response) = PairVerifySession::begin(
            &receiver,
            client_curve_key,
            client_signing.verifying_key().to_bytes(),
        )
        .unwrap();

        let server_curve_key: [u8; 32] = response[..32].try_into().unwrap();
        let shared_secret = client_secret
            .diffie_hellman(&PublicKey::from(server_curve_key))
            .to_bytes();
        let (key, iv) = verification_key_iv(&shared_secret);
        let mut cipher = Aes128Ctr::new(&key.into(), &iv.into());

        let mut receiver_signature: [u8; 64] = response[32..].try_into().unwrap();
        cipher.apply_keystream(&mut receiver_signature);
        let receiver_signature = Signature::from_bytes(&receiver_signature);
        let mut receiver_message = [0u8; 64];
        receiver_message[..32].copy_from_slice(&server_curve_key);
        receiver_message[32..].copy_from_slice(&client_curve_key);
        receiver
            .signing_key
            .verifying_key()
            .verify(&receiver_message, &receiver_signature)
            .unwrap();

        let mut client_message = [0u8; 64];
        client_message[..32].copy_from_slice(&client_curve_key);
        client_message[32..].copy_from_slice(&server_curve_key);
        let mut client_signature = client_signing.sign(&client_message).to_bytes();
        cipher.apply_keystream(&mut client_signature);

        assert_eq!(session.finish(client_signature).unwrap(), shared_secret);
    }

    #[test]
    fn rejects_invalid_client_signature() {
        let receiver = PairingIdentity::from_seed([0x44; 32]);
        let client_signing = SigningKey::from_bytes(&[0x55; 32]);
        let client_secret = StaticSecret::from([0x66; 32]);
        let (session, _) = PairVerifySession::begin(
            &receiver,
            PublicKey::from(&client_secret).to_bytes(),
            client_signing.verifying_key().to_bytes(),
        )
        .unwrap();

        assert!(session.finish([0; 64]).is_err());
    }
}
