// SPDX-FileCopyrightText: 2026 Uncore <https://github.com/uncor3>
// SPDX-License-Identifier: GPL-3.0-or-later

use std::time::{Duration, Instant};
use std::{collections::HashMap, sync::Arc};

use log::{debug, info, warn};
use tokio::{net::UdpSocket, sync::mpsc};
use tokio_util::sync::CancellationToken;

use crate::{
    crypto::AudioCipher,
    ntp::NtpClock,
    types::{AudioCodec, AudioFormat, AudioSession},
};

const NO_DATA_MARKER: [u8; 4] = [0x00, 0x68, 0x34, 0x00];
const RTP_HEADER_LEN: usize = 12;
const RTP_REORDER_WINDOW: usize = 32;
const RETRANSMIT_HEADER_LEN: usize = 4;

#[derive(Debug, Clone, Copy)]
pub(crate) enum AudioCommand {
    Flush(Option<u16>),
    SetVolume(f32),
}

fn seqnum_cmp(left: u16, right: u16) -> i16 {
    left.wrapping_sub(right) as i16
}

/// Run the audio UDP receiver for incoming RTP data and control packets.
pub(crate) async fn run_audio_receiver(
    data_socket: UdpSocket,
    control_socket: UdpSocket,
    cipher: AudioCipher,
    format: AudioFormat,
    mut session: Box<dyn AudioSession>,
    _ntp_clock: Arc<NtpClock>,
    remote_control: Option<std::net::SocketAddr>,
    mut commands: mpsc::UnboundedReceiver<AudioCommand>,
    cancellation: CancellationToken,
) {
    let mut data_buf = [0u8; 4096];
    let mut control_buf = [0u8; 1024];
    let mut pending = HashMap::<u16, Vec<u8>>::with_capacity(RTP_REORDER_WINDOW);
    let mut next_seq = None::<u16>;
    let mut control_seq = 0u16;
    let mut last_audio_packet = None::<Instant>;
    let mut activity_check = tokio::time::interval(Duration::from_millis(500));

    info!(
        "AirPlay audio receiver started (format: {:?}, {} Hz)",
        format.codec, format.sample_rate
    );

    loop {
        tokio::select! {
            _ = cancellation.cancelled() => {
                debug!("Audio receiver loop cancelled");
                break;
            }

            Some(command) = commands.recv() => {
                match command {
                    AudioCommand::Flush(sequence) => {
                        pending.clear();
                        next_seq = sequence;
                        session.audio_flush();
                        debug!("Flushed AirPlay audio at sequence {sequence:?}");
                    }
                    AudioCommand::SetVolume(volume) => session.set_volume(volume),
                }
            }

            _ = activity_check.tick() => {
                if last_audio_packet.is_some_and(|last| last.elapsed() >= Duration::from_secs(2)) {
                    last_audio_packet = None;
                    session.set_active(false);
                }
            }

            // Incoming RTP Audio Data Packet
            res = data_socket.recv_from(&mut data_buf) => {
                match res {
                    Ok((len, _peer)) => {
                        if len < RTP_HEADER_LEN {
                            continue;
                        }

                        // Check for empty/silence packets (UxPlay raop_buffer.c:178-180)
                        if len == RTP_HEADER_LEN || (len == 16 && data_buf[12..16] == NO_DATA_MARKER) {
                            continue;
                        }

                        let _payload_type = data_buf[1] & 0x7f;
                        let seqnum = u16::from_be_bytes([data_buf[2], data_buf[3]]);
                        let _rtp_ts = u32::from_be_bytes([data_buf[4], data_buf[5], data_buf[6], data_buf[7]]);

                        let expected = *next_seq.get_or_insert(seqnum);
                        if seqnum_cmp(seqnum, expected) < 0 || pending.contains_key(&seqnum) {
                            // RAOP buffer drops these duplicate/stale sequence numbers.
                            continue;
                        }

                        // UxPlay ignores the initial 44-byte ALAC RTP packet. Its
                        // 32-byte payload contains format information rather than audio.
                        if format.codec == AudioCodec::Alac && len == 44 {
                            continue;
                        }

                        // Decrypt audio payload in-place
                        let mut payload = data_buf[RTP_HEADER_LEN..len].to_vec();
                        cipher.decrypt(&mut payload);
                        pending.insert(seqnum, payload);

                        if let (Some(expected), Some(remote)) = (next_seq, remote_control)
                            && seqnum_cmp(seqnum, expected) > 0
                            && !pending.contains_key(&expected)
                        {
                            let count = seqnum.wrapping_sub(expected).min(RTP_REORDER_WINDOW as u16);
                            let mut request = [0u8; 8];
                            request[0] = 0x80;
                            request[1] = 0xd5;
                            request[2..4].copy_from_slice(&control_seq.to_be_bytes());
                            request[4..6].copy_from_slice(&expected.to_be_bytes());
                            request[6..8].copy_from_slice(&count.to_be_bytes());
                            control_seq = control_seq.wrapping_add(1);
                            if let Err(error) = control_socket.send_to(&request, remote).await {
                                warn!("Failed to request AirPlay audio retransmit: {error}");
                            }
                        }

                        if pending.len() >= RTP_REORDER_WINDOW
                            && !pending.contains_key(next_seq.as_ref().unwrap())
                        {
                            *next_seq.as_mut().unwrap() = next_seq.unwrap().wrapping_add(1);
                        }

                        while let Some(payload) = pending.remove(next_seq.as_ref().unwrap()) {
                            last_audio_packet = Some(Instant::now());
                            session.set_active(true);
                            *next_seq.as_mut().unwrap() = next_seq.unwrap().wrapping_add(1);
                            match format.codec {
                                AudioCodec::Alac | AudioCodec::AacEld => {
                                    session.audio_process_encoded(&payload);
                                }
                                AudioCodec::Pcm => {
                                    // RAOP PCM is network-order signed 16-bit audio.
                                    let sample_count = payload.len() / 2;
                                    let mut float_samples = Vec::with_capacity(sample_count);
                                    for chunk in payload.chunks_exact(2) {
                                        let sample_s16 = i16::from_be_bytes([chunk[0], chunk[1]]);
                                        float_samples.push(sample_s16 as f32 / 32768.0);
                                    }
                                    session.audio_process(&float_samples);
                                }
                            }
                        }
                    }
                    Err(e) => {
                        warn!("Audio data socket receive error: {e}");
                    }
                }
            }

            // Incoming RTP Control / Sync Packet (Type 0x54)
            res = control_socket.recv_from(&mut control_buf) => {
                match res {
                    Ok((len, _peer)) => {
                        if len >= 2 {
                            let type_c = control_buf[1] & 0x7f;
                            if type_c == 0x54 && len >= 20 {
                                let sync_rtp = u32::from_be_bytes([control_buf[4], control_buf[5], control_buf[6], control_buf[7]]);
                                let sync_ntp_raw = u64::from_be_bytes([
                                    control_buf[8], control_buf[9], control_buf[10], control_buf[11],
                                    control_buf[12], control_buf[13], control_buf[14], control_buf[15],
                                ]);
                                debug!("Audio RTP sync received: rtp_ts={sync_rtp}, ntp_raw={sync_ntp_raw:#x}");
                            } else if type_c == 0x56 && len > RETRANSMIT_HEADER_LEN + RTP_HEADER_LEN {
                                let packet = &control_buf[RETRANSMIT_HEADER_LEN..len];
                                let seqnum = u16::from_be_bytes([packet[2], packet[3]]);
                                if next_seq.is_some_and(|expected| seqnum_cmp(seqnum, expected) >= 0)
                                    && !pending.contains_key(&seqnum)
                                {
                                    let mut payload = packet[RTP_HEADER_LEN..].to_vec();
                                    cipher.decrypt(&mut payload);
                                    pending.insert(seqnum, payload);
                                }
                            }
                        }
                    }
                    Err(e) => {
                        warn!("Audio control socket receive error: {e}");
                    }
                }
            }
        }
    }

    info!("AirPlay audio receiver stopped");
    session.set_active(false);
    session.audio_flush();
}
