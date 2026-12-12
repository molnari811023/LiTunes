// SPDX-FileCopyrightText: 2026 Uncore <https://github.com/uncor3>
// SPDX-License-Identifier: GPL-3.0-or-later

//! NTP clock synchronization for AirPlay (UxPlay raop_ntp.c).

use std::{
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicI64, AtomicU64, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use log::{debug, warn};
use tokio::net::UdpSocket;
use tokio_util::sync::CancellationToken;

const NTP_DATA_COUNT: usize = 8;
const NTP_UNIX_EPOCH_OFFSET_SECONDS: u64 = 2_208_988_800;
const NANOS_PER_SECOND: u64 = 1_000_000_000;

fn unix_ns_to_ntp(timestamp_ns: u64) -> u64 {
    let seconds = timestamp_ns / NANOS_PER_SECOND + NTP_UNIX_EPOCH_OFFSET_SECONDS;
    let nanoseconds = timestamp_ns % NANOS_PER_SECOND;
    let fraction = ((nanoseconds as u128) << 32) / NANOS_PER_SECOND as u128;
    (seconds << 32) | fraction as u64
}

fn ntp_to_ns(timestamp: u64, account_for_unix_epoch: bool) -> Option<u64> {
    let mut seconds = timestamp >> 32;
    if account_for_unix_epoch {
        seconds = seconds.checked_sub(NTP_UNIX_EPOCH_OFFSET_SECONDS)?;
    }
    let fraction = timestamp & 0xffff_ffff;
    Some(
        seconds
            .saturating_mul(NANOS_PER_SECOND)
            .saturating_add(((fraction as u128 * NANOS_PER_SECOND as u128) >> 32) as u64),
    )
}

fn clamp_i128_to_i64(value: i128) -> i64 {
    value.clamp(i64::MIN as i128, i64::MAX as i128) as i64
}

/// Thread-safe AirPlay NTP clock managing time conversions between remote and local clocks.
#[derive(Debug)]
pub struct NtpClock {
    /// Clock offset in nanoseconds: `remote_time - local_time`.
    sync_offset: AtomicI64,
    /// Round-trip delay in nanoseconds.
    sync_delay: AtomicI64,
    /// Offset between first video frame arrival and local clock.
    video_arrival_offset: AtomicU64,
}

impl Default for NtpClock {
    fn default() -> Self {
        Self::new()
    }
}

impl NtpClock {
    pub fn new() -> Self {
        Self {
            sync_offset: AtomicI64::new(0),
            sync_delay: AtomicI64::new(0),
            video_arrival_offset: AtomicU64::new(0),
        }
    }

    /// Current local wall-clock time in nanoseconds since UNIX epoch.
    pub fn local_time_ns() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos() as u64
    }

    /// Convert a remote AirPlay timestamp to local nanoseconds.
    pub fn remote_to_local_time(&self, remote_time_ns: u64) -> u64 {
        let offset = self.sync_offset.load(Ordering::Acquire);
        if offset == 0 {
            remote_time_ns
        } else {
            (remote_time_ns as i128 - offset as i128).clamp(0, u64::MAX as i128) as u64
        }
    }

    pub fn set_video_arrival_offset(&self, offset: u64) {
        self.video_arrival_offset.store(offset, Ordering::Release);
    }

    pub fn video_arrival_offset(&self) -> u64 {
        self.video_arrival_offset.load(Ordering::Acquire)
    }

    pub fn sync_offset(&self) -> i64 {
        self.sync_offset.load(Ordering::Acquire)
    }

    pub fn sync_delay(&self) -> i64 {
        self.sync_delay.load(Ordering::Acquire)
    }

    fn update_offset_and_delay(&self, offset: i64, delay: i64) {
        self.sync_offset.store(offset, Ordering::Release);
        self.sync_delay.store(delay, Ordering::Release);
    }
}

/// Start the NTP timing loop over UDP.
pub async fn run_ntp_service(
    socket: UdpSocket,
    remote_addr: SocketAddr,
    clock: Arc<NtpClock>,
    cancellation: CancellationToken,
) {
    let mut request = [0u8; 32];
    request[0] = 0x80;
    request[1] = 0xd2; // NTP timing packet
    request[3] = 0x07;

    let mut recv_buf = [0u8; 128];
    let mut recent_offsets: Vec<i64> = Vec::with_capacity(NTP_DATA_COUNT);

    let mut interval = tokio::time::interval(Duration::from_secs(3));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    let mut recv_time: u64 = 0;
    let mut client_ref_time: u64 = 0;

    debug!("NTP timing service started, querying {remote_addr}");

    loop {
        tokio::select! {
            _ = cancellation.cancelled() => {
                debug!("NTP timing loop cancelled");
                break;
            }
            _ = interval.tick() => {
                let send_time = NtpClock::local_time_ns();
                // AirPlay timing packets carry NTP fixed-point timestamps, not
                // raw Unix nanoseconds.
                let sent_ntp = unix_ns_to_ntp(send_time);
                request[24..32].copy_from_slice(&sent_ntp.to_be_bytes());

                if recv_time > 0 {
                    request[8..16].copy_from_slice(&client_ref_time.to_be_bytes());
                    request[16..24].copy_from_slice(&unix_ns_to_ntp(recv_time).to_be_bytes());
                }

                if let Err(e) = socket.send_to(&request, remote_addr).await {
                    warn!("Failed to send NTP timing packet to {remote_addr}: {e}");
                    continue;
                }

                // Wait up to 500ms for reply
                match tokio::time::timeout(Duration::from_millis(500), socket.recv_from(&mut recv_buf)).await {
                    Ok(Ok((len, peer))) if peer == remote_addr && len >= 32 => {
                        let now = NtpClock::local_time_ns();
                        recv_time = now;

                        let t0_raw = u64::from_be_bytes(recv_buf[8..16].try_into().unwrap());
                        let t1_raw = u64::from_be_bytes(recv_buf[16..24].try_into().unwrap());
                        let t2_raw = u64::from_be_bytes(recv_buf[24..32].try_into().unwrap());
                        if t0_raw != sent_ntp {
                            debug!("Ignored stale NTP response for {t0_raw:#x}; current request is {sent_ntp:#x}");
                            continue;
                        }
                        let Some(t0) = ntp_to_ns(t0_raw, true) else {
                            warn!("Ignored NTP response with an invalid originate timestamp");
                            continue;
                        };
                        let Some(t1) = ntp_to_ns(t1_raw, true) else {
                            warn!("Ignored NTP response with an invalid receive timestamp");
                            continue;
                        };
                        let Some(t2) = ntp_to_ns(t2_raw, true) else {
                            warn!("Ignored NTP response with an invalid transmit timestamp");
                            continue;
                        };
                        let t0 = t0 as i128;
                        let t1 = t1 as i128;
                        let t2 = t2 as i128;
                        let t3 = now as i128;

                        // Echo the client's raw NTP reference in the next request.
                        client_ref_time = t2_raw;

                        // Use a wider signed type: the iOS clock may be based on
                        // device uptime, producing a large negative offset from
                        // the receiver's Unix wall clock.
                        let offset = clamp_i128_to_i64(((t1 - t0) + (t2 - t3)) / 2);
                        let delay = clamp_i128_to_i64((t3 - t0) - (t2 - t1));
                        if !(0..=1_000_000_000).contains(&delay) {
                            debug!("Ignored implausible NTP delay {:.3}ms", delay as f64 / 1_000_000.0);
                            continue;
                        }

                        if recent_offsets.len() >= NTP_DATA_COUNT {
                            recent_offsets.remove(0);
                        }
                        recent_offsets.push(offset);

                        // Median filtering across recent offsets
                        let mut sorted = recent_offsets.clone();
                        sorted.sort_unstable();
                        let median_offset = sorted[sorted.len() / 2];

                        clock.update_offset_and_delay(median_offset, delay);
                        debug!("NTP sync: offset={:.3}ms, delay={:.3}ms", median_offset as f64 / 1_000_000.0, delay as f64 / 1_000_000.0);
                    }
                    Ok(Ok((len, peer))) => {
                        debug!("Ignored short NTP packet ({len} bytes) from {peer}");
                    }
                    Ok(Err(e)) => {
                        warn!("NTP recv error from {remote_addr}: {e}");
                    }
                    Err(_) => {
                        // Timeout - normal occasionally over WiFi
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ntp_fixed_point_round_trip_is_within_one_nanosecond() {
        let timestamp = 1_796_000_123_456_789_012;
        let decoded = ntp_to_ns(unix_ns_to_ntp(timestamp), true).unwrap();
        assert!(timestamp.abs_diff(decoded) <= 1);
    }

    #[test]
    fn remote_conversion_handles_large_negative_offset_without_wrapping() {
        let clock = NtpClock::new();
        clock.update_offset_and_delay(-1_700_000_000_000_000_000, 1_000_000);
        assert_eq!(
            clock.remote_to_local_time(10_000_000_000),
            1_700_000_010_000_000_000
        );
    }
}
