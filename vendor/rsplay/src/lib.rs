// SPDX-FileCopyrightText: 2026 Uncore <https://github.com/uncor3>
// SPDX-License-Identifier: GPL-3.0-or-later

//! `rsplay` is a pure Rust, library-oriented AirPlay mirroring and audio receiver
//! protocol engine.
//!
//! It implements the FairPlay SAP handshake, video AES-CTR decryption, AVCC to Annex-B
//! NALU conversion, AAC-ELD/PCM audio streaming, and NTP clock synchronization without
//! requiring external C libraries or Apple proprietary keys.

pub mod audio;
pub mod config;
pub mod crypto;
pub mod error;
pub mod mirror;
pub mod ntp;
pub mod protocol;
pub mod server;
pub mod types;

pub use config::{DisplayConfig, ReceiverMode, ServerConfig, VideoConfig};
pub use error::{CryptoError, Error, Result};
pub use server::{Server, ServerBuilder, ServiceInfo};
pub use types::{
    AirPlayMode, AudioCodec, AudioFormat, AudioHandler, AudioSession, PacketKind, PairingStore,
    VideoHandler, VideoPacket, VideoResolution, VideoSession,
};

/// Type alias for drop-in compatibility.
pub type RaopServer = Server;
pub type ShairplayError = Error;
