// SPDX-FileCopyrightText: 2026 Uncore <https://github.com/uncor3>
// SPDX-License-Identifier: GPL-3.0-or-later

use bytes::Bytes;

/// Supported audio compression formats for AirPlay.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AudioCodec {
    /// Linear PCM (44100 Hz, 16-bit stereo, S16LE). Compression type 1.
    Pcm,
    /// Apple Lossless Audio Codec (44100 Hz, 16-bit stereo, 352 spf). Compression type 2.
    Alac,
    /// AAC Enhanced Low Delay (44100 Hz, stereo, 480 spf). Compression type 8.
    AacEld,
}

/// Description of the active audio stream.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AudioFormat {
    pub codec: AudioCodec,
    pub sample_rate: u32,
    pub channels: u8,
    pub bit_depth: u8,
}

impl Default for AudioFormat {
    fn default() -> Self {
        Self {
            codec: AudioCodec::AacEld,
            sample_rate: 44_100,
            channels: 2,
            bit_depth: 16,
        }
    }
}

/// Classification of an incoming video packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PacketKind {
    /// AVC (H.264) decoder configuration record / parameter sets.
    AvcC,
    /// HEVC (H.265) decoder configuration record / parameter sets.
    HvcC,
    /// Encoded video payload (decrypted Annex-B NAL units).
    Payload,
    /// Auxiliary binary plist metadata.
    Plist,
    /// Unknown or unhandled packet type.
    Other(u16),
}

/// A decrypted, formatted video packet delivered to the application.
#[derive(Debug, Clone)]
pub struct VideoPacket {
    /// Classification of the packet.
    pub kind: PacketKind,
    /// Presentation timestamp (local presentation clock in stream time units / nanoseconds).
    pub timestamp: u64,
    /// Packet payload in Annex-B format (0x00 00 00 01 prefixed NAL units).
    pub payload: Bytes,
}

/// Video frame dimensions reported by the client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoResolution {
    pub width: u32,
    pub height: u32,
}

/// Per-stream video session receiving decrypted video packets.
pub trait VideoSession: Send + Sync {
    /// Called for each decrypted video packet.
    fn on_video(&mut self, packet: VideoPacket);

    /// Called when the client reports a change in display resolution (e.g. device rotation).
    fn on_resolution_changed(&mut self, width: u32, height: u32) {
        let _ = (width, height);
    }

    /// Called when the video stream ends.
    fn on_video_end(&mut self) {}

    /// Called when the sender suspends screen updates without ending the stream.
    fn on_video_pause(&mut self) {}

    /// Called when screen updates resume after a suspension.
    fn on_video_resume(&mut self) {}
}

/// Factory trait for video sessions.
pub trait VideoHandler: Send + Sync + 'static {
    /// Called when a new video stream is established.
    fn video_init(&self) -> Box<dyn VideoSession>;
}

/// Per-stream audio session receiving audio samples or access units.
pub trait AudioSession: Send + Sync {
    /// Called with decoded 32-bit floating point PCM audio samples.
    fn audio_process(&mut self, samples: &[f32]) {
        let _ = samples;
    }

    /// Called with raw decrypted audio access units (e.g. AAC-ELD).
    fn audio_process_encoded(&mut self, data: &[u8]) {
        let _ = data;
    }

    /// Flush any queued or buffered audio playback.
    fn audio_flush(&mut self) {}

    /// Notify the application whether non-silence RTP audio is currently arriving.
    fn set_active(&mut self, active: bool) {
        let _ = active;
    }

    /// Set playback volume in the linear range 0.0 to 1.0.
    fn set_volume(&mut self, volume: f32) {
        let _ = volume;
    }
}

/// Factory trait for audio sessions and client status events.
pub trait AudioHandler: Send + Sync + 'static {
    /// Called when an audio stream is negotiated.
    fn audio_init(&self, format: AudioFormat) -> Box<dyn AudioSession>;

    /// Called when a client establishes a connection.
    fn on_client_connected(&self, address: &str) {
        let _ = address;
    }

    /// Called when a client disconnects.
    fn on_client_disconnected(&self, address: &str) {
        let _ = address;
    }

    /// Called when client identification details are received.
    fn on_client_info(&self, device_id: &str, model: &str, name: &str) {
        let _ = (device_id, model, name);
    }

    /// Called when an unrecoverable protocol error occurs.
    fn on_error(&self, err: &crate::Error) {
        let _ = err;
    }
}

/// Persistent AirPlay accessory identity and controller pairing keys store.
pub trait PairingStore: Send + Sync {
    fn get(&self, device_id: &str) -> Option<[u8; 32]>;
    fn put(&self, device_id: &str, public_key: [u8; 32]);
    fn remove(&self, device_id: &str);
    fn has_any_pairing(&self) -> bool;
    fn load_identity(&self) -> Option<[u8; 32]>;
    fn save_identity(&self, seed: [u8; 32]);
}

/// Operational mode of the receiver.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AirPlayMode {
    /// Pure Screen Mirroring (features: 0x527FFEE6).
    Mirroring,
    /// Modern AirPlay 2 receiver mode.
    AirPlay2,
}
