// SPDX-FileCopyrightText: 2026 Uncore <https://github.com/uncor3>
// SPDX-License-Identifier: GPL-3.0-or-later

use bytes::{Bytes, BytesMut};
use log::{debug, warn};

use crate::types::PacketKind;

pub const ANNEX_B_START_CODE: [u8; 4] = [0x00, 0x00, 0x00, 0x01];

/// Extracted parameter sets and display geometry from an AirPlay video stream.
#[derive(Default)]
pub struct MirrorBuffer {
    /// Cached SPS and PPS parameter sets formatted in Annex-B.
    cached_parameter_sets: Option<Bytes>,
    /// Flag indicating the next IDR frame must be prepended with SPS/PPS.
    needs_parameter_sets: bool,
}

impl MirrorBuffer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Extract display dimensions from an unencrypted type 0x01 header.
    pub fn parse_dimensions(header: &[u8; 128]) -> Option<(u32, u32)> {
        if header.len() < 64 {
            return None;
        }
        let width_raw = f32::from_le_bytes(header[56..60].try_into().ok()?);
        let height_raw = f32::from_le_bytes(header[60..64].try_into().ok()?);

        if width_raw > 0.0 && height_raw > 0.0 {
            Some((width_raw as u32, height_raw as u32))
        } else {
            None
        }
    }

    /// Parse unencrypted SPS and PPS NAL units from a type 0x01 packet payload.
    pub fn parse_parameter_sets(&mut self, payload: &[u8]) -> Option<(PacketKind, Bytes)> {
        if payload.len() < 12 {
            return None;
        }

        // Check if HEVC/H.265 (starts with 'hvc1' at offset 4)
        if payload.len() >= 8 && &payload[4..8] == b"hvc1" {
            // UxPlay's HEVC configuration carries VPS/SPS/PPS arrays at offset 0x75.
            let mut offset = 0x75;
            let mut out = BytesMut::new();
            for (name, marker) in [
                ("VPS", [0xa0, 0x00, 0x01]),
                ("SPS", [0xa1, 0x00, 0x01]),
                ("PPS", [0xa2, 0x00, 0x01]),
            ] {
                if payload.get(offset..offset + 3) != Some(marker.as_slice())
                    || offset + 5 > payload.len()
                {
                    warn!("Malformed HEVC configuration: missing {name} array");
                    return None;
                }
                let size = u16::from_be_bytes([payload[offset + 3], payload[offset + 4]]) as usize;
                offset += 5;
                let end = offset + size;
                let parameter_set = match payload.get(offset..end) {
                    Some(parameter_set) => parameter_set,
                    None => {
                        warn!("Malformed HEVC configuration: truncated {name}");
                        return None;
                    }
                };
                out.extend_from_slice(&ANNEX_B_START_CODE);
                out.extend_from_slice(parameter_set);
                offset = end;
            }
            let bytes = out.freeze();
            self.cached_parameter_sets = Some(bytes.clone());
            self.needs_parameter_sets = true;
            debug!("Parsed HEVC VPS/SPS/PPS parameter sets");
            return Some((PacketKind::HvcC, bytes));
        }

        // Standard H.264 SPS/PPS parsing (UxPlay raop_rtp_mirror.c:733-750)
        let sps_size = u16::from_be_bytes([payload[6], payload[7]]) as usize;
        let sps_start = 8;
        let sps_end = sps_start + sps_size;

        if sps_end + 3 > payload.len() {
            warn!("Malformed H.264 SPS packet in type 0x01: length too short");
            return None;
        }

        let pps_size = u16::from_be_bytes([payload[sps_end + 1], payload[sps_end + 2]]) as usize;
        let pps_start = sps_end + 3;
        let pps_end = pps_start + pps_size;

        if pps_end > payload.len() {
            warn!("Malformed H.264 PPS packet in type 0x01: length too short");
            return None;
        }

        let sps = &payload[sps_start..sps_end];
        let pps = &payload[pps_start..pps_end];

        let mut annex_b = BytesMut::with_capacity(8 + sps_size + pps_size);
        annex_b.extend_from_slice(&ANNEX_B_START_CODE);
        annex_b.extend_from_slice(sps);
        annex_b.extend_from_slice(&ANNEX_B_START_CODE);
        annex_b.extend_from_slice(pps);

        let bytes = annex_b.freeze();
        self.cached_parameter_sets = Some(bytes.clone());
        self.needs_parameter_sets = true;
        debug!("Parsed H.264 parameter sets: SPS ({sps_size} bytes), PPS ({pps_size} bytes)");
        Some((PacketKind::AvcC, bytes))
    }

    /// Convert decrypted AVCC NAL units (4-byte length-prefixed) into Annex-B format.
    /// Prepends SPS/PPS if this is an IDR keyframe or parameter sets are pending.
    pub fn format_nal_units(&mut self, payload: &mut [u8], is_keyframe: bool) -> Bytes {
        // In-place conversion from 4-byte BE length prefix to Annex-B start code
        let mut offset = 0;
        while offset + 4 <= payload.len() {
            let nalu_size = u32::from_be_bytes([
                payload[offset],
                payload[offset + 1],
                payload[offset + 2],
                payload[offset + 3],
            ]) as usize;

            payload[offset..offset + 4].copy_from_slice(&ANNEX_B_START_CODE);
            offset += 4 + nalu_size;
        }

        // If parameter sets should be prepended before keyframe
        if (is_keyframe || self.needs_parameter_sets) && self.cached_parameter_sets.is_some() {
            let params = self.cached_parameter_sets.as_ref().unwrap();
            let mut out = BytesMut::with_capacity(params.len() + payload.len());
            out.extend_from_slice(params);
            out.extend_from_slice(payload);
            self.needs_parameter_sets = false;
            out.freeze()
        } else {
            Bytes::copy_from_slice(payload)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_airplay_hevc_parameter_sets() {
        let mut payload = vec![0_u8; 0x75];
        payload[4..8].copy_from_slice(b"hvc1");
        for (marker, bytes) in [
            ([0xa0, 0x00, 0x01], &[0x40, 0x01][..]),
            ([0xa1, 0x00, 0x01], &[0x42, 0x01, 0x02][..]),
            ([0xa2, 0x00, 0x01], &[0x44, 0x01][..]),
        ] {
            payload.extend_from_slice(&marker);
            payload.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
            payload.extend_from_slice(bytes);
        }

        let (kind, parameter_sets) = MirrorBuffer::new()
            .parse_parameter_sets(&payload)
            .expect("valid HEVC configuration");
        assert_eq!(kind, PacketKind::HvcC);
        assert_eq!(
            parameter_sets.as_ref(),
            &[
                0, 0, 0, 1, 0x40, 0x01, 0, 0, 0, 1, 0x42, 0x01, 0x02, 0, 0, 0, 1, 0x44, 0x01,
            ]
        );
    }
}
