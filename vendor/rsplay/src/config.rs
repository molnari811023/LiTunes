// SPDX-FileCopyrightText: 2026 Uncore <https://github.com/uncor3>
// SPDX-License-Identifier: GPL-3.0-or-later

use crate::types::AirPlayMode;

/// Media capabilities exposed by the receiver.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ReceiverMode {
    AudioOnly,
    #[default]
    Mirroring,
}

/// Display capabilities advertised to AirPlay senders.
#[derive(Clone, Debug)]
pub struct DisplayConfig {
    pub width: u16,
    pub height: u16,
    pub refresh_rate: u8,
    pub max_fps: u8,
    pub overscanned: bool,
}

impl Default for DisplayConfig {
    fn default() -> Self {
        Self {
            width: 1920,
            height: 1080,
            refresh_rate: 60,
            max_fps: 60,
            overscanned: false,
        }
    }
}

/// Video codecs offered to AirPlay senders.
#[derive(Clone, Debug, Default)]
pub struct VideoConfig {
    pub h265: bool,
}

#[derive(Clone, Debug)]
pub struct ServerConfig {
    /// Human-readable server name advertised over mDNS.
    pub name: String,
    /// 6-byte hardware MAC address.
    pub hwaddr: [u8; 6],
    /// RTSP listening port. 0 requests an OS-assigned dynamic port.
    pub port: u16,
    /// Whether to bind to legacy fixed ports (TCP 7000, TCP 7100, UDP 7011, UDP 6000-6001).
    pub use_legacy_ports: bool,
    /// Maximum simultaneous client connections.
    pub max_clients: usize,
    /// AirPlay operational mode.
    pub mode: AirPlayMode,
    /// Display capabilities returned by `GET /info`.
    pub display: DisplayConfig,
    /// Video codec capabilities advertised during discovery and negotiation.
    pub video: VideoConfig,
    /// Whether this receiver accepts mirroring or audio streams only.
    pub receiver_mode: ReceiverMode,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            name: "rsplay".into(),
            hwaddr: [0x00, 0x11, 0x22, 0x33, 0x44, 0x55],
            port: 0,
            use_legacy_ports: false,
            max_clients: 1,
            mode: AirPlayMode::Mirroring,
            display: DisplayConfig::default(),
            video: VideoConfig::default(),
            receiver_mode: ReceiverMode::default(),
        }
    }
}

impl ServerConfig {
    /// AirPlay feature bits used consistently by DNS-SD and `GET /info`.
    pub fn feature_bits(&self) -> u64 {
        let mut bits = match self.mode {
            AirPlayMode::Mirroring => 0x527F_FEE6_u64,
            AirPlayMode::AirPlay2 => 0x1E_5A7F_FFF7_u64,
        };
        if self.video.h265 {
            bits |= 1_u64 << 42;
        }
        if self.receiver_mode == ReceiverMode::AudioOnly {
            // Do not invite photo, video, slideshow, rotation, mirroring, HLS,
            // or multi-codec screen streams from an audio-only receiver.
            for bit in [0_u8, 1, 2, 4, 5, 6, 7, 8, 42] {
                bits &= !(1_u64 << bit);
            }
        }
        bits
    }

    pub fn feature_txt(&self) -> String {
        let bits = self.feature_bits();
        let high = bits >> 32;
        if high == 0 {
            format!("0x{:X}", bits as u32)
        } else {
            format!("0x{:X},0x{:X}", bits as u32, high)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn h265_updates_both_feature_representations() {
        let mut config = ServerConfig::default();
        assert_eq!(config.feature_bits(), 0x527F_FEE6);
        assert_eq!(config.feature_txt(), "0x527FFEE6");

        config.video.h265 = true;
        assert_eq!(config.feature_bits(), 0x400_527F_FEE6);
        assert_eq!(config.feature_txt(), "0x527FFEE6,0x400");
    }

    #[test]
    fn audio_only_does_not_advertise_visual_streams() {
        let mut config = ServerConfig::default();
        config.video.h265 = true;
        config.receiver_mode = ReceiverMode::AudioOnly;
        let bits = config.feature_bits();
        for bit in [0_u8, 1, 2, 4, 5, 6, 7, 8, 42] {
            assert_eq!(bits & (1_u64 << bit), 0, "feature bit {bit} must be off");
        }
        assert_ne!(bits & (1_u64 << 9), 0, "audio feature bit must remain on");
    }
}
