//! AirPlay Screen Mirroring receiver powered by `rsplay`.

use std::{
    collections::BTreeMap,
    io::Write,
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        mpsc::{self, SyncSender},
    },
};

use anyhow::{Context, Result};
use bytes::Bytes;
use rsplay::{
    AudioFormat, AudioHandler, AudioSession, PacketKind, ReceiverMode, Server, VideoHandler,
    VideoPacket, VideoSession,
};
use tokio::sync::oneshot;

/// Video player backend for AirPlay Screen Mirroring.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum AirPlayPlayer {
    #[default]
    Gstreamer,
    Ffplay,
}

impl AirPlayPlayer {
    /// Parse player name (`gstreamer`/`gst` or `ffplay`).
    pub fn parse(s: &str) -> Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "" | "gstreamer" | "gst" => Ok(Self::Gstreamer),
            "ffplay" => Ok(Self::Ffplay),
            other => anyhow::bail!(
                "unsupported AirPlay player '{other}' (expected 'gstreamer' or 'ffplay')"
            ),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Gstreamer => "gstreamer",
            Self::Ffplay => "ffplay",
        }
    }
}

/// Configuration for the AirPlay Screen Mirroring receiver.
#[derive(Clone, Debug)]
pub struct AirPlayConfig {
    pub name: String,
    pub port: u16,
    pub player: AirPlayPlayer,
}

impl Default for AirPlayConfig {
    fn default() -> Self {
        Self {
            name: "LiTunes-AirPlay".to_string(),
            port: 7000,
            player: AirPlayPlayer::Gstreamer,
        }
    }
}

/// Live lifecycle events emitted by the AirPlay receiver.
#[derive(Clone, Debug)]
pub enum AirPlayEvent {
    Started {
        port: u16,
        name: String,
        player: String,
        mdns_backend: String,
    },
    ClientConnected {
        address: String,
    },
    ClientInfo {
        name: String,
        model: String,
        device_id: String,
    },
    VideoStarted,
    AudioStarted {
        codec: String,
    },
    ResolutionChanged {
        width: u32,
        height: u32,
    },
    VideoEnded,
    ClientDisconnected {
        address: String,
    },
    Error(String),
    Stopped,
}

/// Handle controlling a running AirPlay receiver instance.
pub struct AirPlayHandle {
    stop_tx: Option<oneshot::Sender<()>>,
    task: Option<tokio::task::JoinHandle<()>>,
}

impl AirPlayHandle {
    /// Signal the AirPlay receiver, mDNS publishers, and player to stop.
    pub async fn stop(mut self) {
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(());
        }
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }

    /// Trigger stop without awaiting task completion (useful from sync UI/drop paths).
    pub fn signal_stop(&mut self) {
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(());
        }
    }
}

impl std::fmt::Debug for AirPlayHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AirPlayHandle")
            .field("active", &self.stop_tx.is_some())
            .finish()
    }
}

impl Drop for AirPlayHandle {
    fn drop(&mut self) {
        self.signal_stop();
    }
}

type EventCallback = Arc<dyn Fn(AirPlayEvent) + Send + Sync>;

struct PipeVideoHandler {
    player: AirPlayPlayer,
    on_event: EventCallback,
}

impl VideoHandler for PipeVideoHandler {
    fn video_init(&self) -> Box<dyn VideoSession> {
        (self.on_event)(AirPlayEvent::VideoStarted);
        Box::new(PipeVideoSession::spawn(self.player, self.on_event.clone()))
    }
}

struct PipeVideoSession {
    tx: Option<SyncSender<Bytes>>,
    writer_thread: Option<std::thread::JoinHandle<()>>,
    on_event: EventCallback,
}

impl PipeVideoSession {
    fn spawn(player: AirPlayPlayer, on_event: EventCallback) -> Self {
        let (tx, rx) = mpsc::sync_channel::<Bytes>(128);
        let event_cb = on_event.clone();

        let writer_thread = std::thread::spawn(move || {
            let mut child = match spawn_player(player) {
                Ok(c) => c,
                Err(err) => {
                    (event_cb)(AirPlayEvent::Error(format!(
                        "Failed to launch {}: {err}",
                        player.as_str()
                    )));
                    return;
                }
            };

            let Some(mut stdin) = child.stdin.take() else {
                (event_cb)(AirPlayEvent::Error("Player stdin unavailable".into()));
                let _ = child.kill();
                let _ = child.wait();
                return;
            };
            let stderr_handle = child.stderr.take().map(|stderr| {
                let cb = event_cb.clone();
                let pname = player.as_str();
                std::thread::spawn(move || {
                    use std::io::{BufRead, BufReader};
                    let mut lines_sent = 0usize;
                    for line in BufReader::new(stderr).lines().map_while(std::result::Result::ok) {
                        let t = line.trim();
                        if t.is_empty() {
                            continue;
                        }
                        if lines_sent < 8 {
                            (cb)(AirPlayEvent::Error(format!("{pname}: {t}")));
                            lines_sent += 1;
                        }
                    }
                })
            });

            while let Ok(chunk) = rx.recv() {
                if stdin.write_all(&chunk).is_err() {
                    break;
                }
            }

            drop(stdin);
            let _ = child.kill();
            let _ = child.wait();
            if let Some(h) = stderr_handle {
                let _ = h.join();
            }
        });

        Self {
            tx: Some(tx),
            writer_thread: Some(writer_thread),
            on_event,
        }
    }
}

impl VideoSession for PipeVideoSession {
    fn on_video(&mut self, packet: VideoPacket) {
        match packet.kind {
            PacketKind::AvcC | PacketKind::HvcC | PacketKind::Payload => {
                if let Some(tx) = &self.tx {
                    let _ = tx.try_send(packet.payload);
                }
            }
            PacketKind::Plist | PacketKind::Other(_) => {}
        }
    }

    fn on_resolution_changed(&mut self, width: u32, height: u32) {
        (self.on_event)(AirPlayEvent::ResolutionChanged { width, height });
    }

    fn on_video_end(&mut self) {
        (self.on_event)(AirPlayEvent::VideoEnded);
        self.tx.take();
        if let Some(handle) = self.writer_thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for PipeVideoSession {
    fn drop(&mut self) {
        self.tx.take();
        if let Some(handle) = self.writer_thread.take() {
            let _ = handle.join();
        }
    }
}

struct ReceiverAudioHandler {
    player: AirPlayPlayer,
    on_event: EventCallback,
}

struct PipeAudioSession {
    tx: Option<SyncSender<Vec<u8>>>,
    writer_thread: Option<std::thread::JoinHandle<()>>,
    /// `true` for AAC-ELD / ALAC streams that are re-muxed into Matroska for the player.
    encoded: bool,
}

impl PipeAudioSession {
    fn spawn(player: AirPlayPlayer, format: AudioFormat) -> Self {
        if format.codec != rsplay::AudioCodec::Pcm {
            return Self::spawn_encoded(player, format);
        }
        let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(256);
        let writer_thread = std::thread::spawn(move || {
            let mut child = match spawn_audio_player(player, format) {
                Ok(c) => c,
                Err(_) => return,
            };
            let Some(mut stdin) = child.stdin.take() else {
                let _ = child.kill();
                let _ = child.wait();
                return;
            };
            while let Ok(chunk) = rx.recv() {
                if stdin.write_all(&chunk).is_err() {
                    break;
                }
            }
            drop(stdin);
            let _ = child.kill();
            let _ = child.wait();
        });
        Self {
            tx: Some(tx),
            writer_thread: Some(writer_thread),
            encoded: false,
        }
    }

    /// AAC-ELD (iOS Screen Mirroring) and ALAC access units are wrapped into a streaming
    /// Matroska container (one cluster per packet) and piped to `gstreamer` / `ffplay`, whose
    /// built-in FFmpeg decoders handle both codecs natively.
    fn spawn_encoded(player: AirPlayPlayer, format: AudioFormat) -> Self {
        let (codec_id, codec_private, frames_per_packet): (&'static str, Vec<u8>, u64) =
            match format.codec {
                rsplay::AudioCodec::Alac => ("A_ALAC", alac_magic_cookie(format), 352),
                _ => ("A_AAC", vec![0xF8, 0xE8, 0x50, 0x00], 480),
            };
        let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(256);
        let writer_thread = std::thread::spawn(move || {
            let mut child = match spawn_encoded_audio_player(player) {
                Ok(c) => c,
                Err(_) => return,
            };
            let Some(mut stdin) = child.stdin.take() else {
                let _ = child.kill();
                let _ = child.wait();
                return;
            };
            let header = mkv_audio_header(
                codec_id,
                &codec_private,
                format.sample_rate,
                format.channels,
            );
            if stdin.write_all(&header).is_ok() {
                let rate = u64::from(format.sample_rate.max(1));
                let mut frames: u64 = 0;
                while let Ok(payload) = rx.recv() {
                    let ts_ms = frames * 1000 / rate;
                    frames += frames_per_packet;
                    if stdin.write_all(&mkv_audio_cluster(ts_ms, &payload)).is_err() {
                        break;
                    }
                }
            }
            drop(stdin);
            let _ = child.kill();
            let _ = child.wait();
        });
        Self {
            tx: Some(tx),
            writer_thread: Some(writer_thread),
            encoded: true,
        }
    }

    fn shutdown(&mut self) {
        self.tx.take();
        if let Some(h) = self.writer_thread.take() {
            let _ = h.join();
        }
    }
}

// ---------------------------------------------------------------------------
// Minimal streaming Matroska muxer for AAC-ELD / ALAC audio (no external crates).
// ---------------------------------------------------------------------------

/// EBML element size as an 8-byte vint (`0x01` + 7 length bytes).
fn ebml_size(len: usize) -> [u8; 8] {
    let mut b = [0u8; 8];
    b[0] = 0x01;
    for (i, byte) in b.iter_mut().enumerate().skip(1) {
        *byte = ((len as u64 >> (8 * (7 - i))) & 0xff) as u8;
    }
    b
}

fn mkv_elem(id: &[u8], body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(id.len() + 8 + body.len());
    out.extend_from_slice(id);
    out.extend_from_slice(&ebml_size(body.len()));
    out.extend_from_slice(body);
    out
}

fn mkv_uint(id: &[u8], value: u64) -> Vec<u8> {
    let bytes = value.to_be_bytes();
    let skip = bytes.iter().take_while(|b| **b == 0).count().min(7);
    mkv_elem(id, &bytes[skip..])
}

/// EBML header + unknown-size Segment with Info and a single audio TrackEntry.
fn mkv_audio_header(
    codec_id: &str,
    codec_private: &[u8],
    sample_rate: u32,
    channels: u8,
) -> Vec<u8> {
    let mut ebml_body = Vec::new();
    ebml_body.extend(mkv_uint(&[0x42, 0x86], 1)); // EBMLVersion
    ebml_body.extend(mkv_uint(&[0x42, 0xF7], 1)); // EBMLReadVersion
    ebml_body.extend(mkv_uint(&[0x42, 0xF2], 4)); // EBMLMaxIDLength
    ebml_body.extend(mkv_uint(&[0x42, 0xF3], 8)); // EBMLMaxSizeLength
    ebml_body.extend(mkv_elem(&[0x42, 0x82], b"matroska")); // DocType
    ebml_body.extend(mkv_uint(&[0x42, 0x87], 4)); // DocTypeVersion
    ebml_body.extend(mkv_uint(&[0x42, 0x85], 2)); // DocTypeReadVersion

    let info = mkv_elem(
        &[0x15, 0x49, 0xA9, 0x66],
        &mkv_uint(&[0x2A, 0xD7, 0xB1], 1_000_000), // TimecodeScale = 1 ms
    );

    let mut audio = Vec::new();
    audio.extend(mkv_elem(&[0xB5], &f64::from(sample_rate).to_be_bytes()));
    audio.extend(mkv_uint(&[0x9F], u64::from(channels.max(1))));

    let mut track = Vec::new();
    track.extend(mkv_uint(&[0xD7], 1)); // TrackNumber
    track.extend(mkv_uint(&[0x73, 0xC5], 1)); // TrackUID
    track.extend(mkv_uint(&[0x83], 2)); // TrackType = audio
    track.extend(mkv_elem(&[0x86], codec_id.as_bytes())); // CodecID
    track.extend(mkv_elem(&[0x63, 0xA2], codec_private)); // CodecPrivate
    track.extend(mkv_elem(&[0xE1], &audio)); // Audio
    let tracks = mkv_elem(&[0x16, 0x54, 0xAE, 0x6B], &mkv_elem(&[0xAE], &track));

    let mut out = mkv_elem(&[0x1A, 0x45, 0xDF, 0xA3], &ebml_body);
    out.extend_from_slice(&[0x18, 0x53, 0x80, 0x67, 0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]); // Segment, unknown size
    out.extend(info);
    out.extend(tracks);
    out
}

/// One Cluster carrying a single SimpleBlock with the raw audio access unit.
fn mkv_audio_cluster(timestamp_ms: u64, payload: &[u8]) -> Vec<u8> {
    let mut block = vec![0x81, 0x00, 0x00, 0x80]; // track 1, rel. timecode 0, keyframe
    block.extend_from_slice(payload);
    let mut body = mkv_uint(&[0xE7], timestamp_ms);
    body.extend(mkv_elem(&[0xA3], &block));
    mkv_elem(&[0x1F, 0x43, 0xB6, 0x75], &body)
}

/// ALAC "magic cookie" for the fixed AirPlay parameters (352 spf, 16-bit, pb=40 mb=10 kb=14).
fn alac_magic_cookie(format: AudioFormat) -> Vec<u8> {
    let mut c = Vec::with_capacity(24);
    c.extend_from_slice(&352u32.to_be_bytes()); // frameLength
    c.push(0); // compatibleVersion
    c.push(16); // bitDepth
    c.push(40); // pb
    c.push(10); // mb
    c.push(14); // kb
    c.push(format.channels.max(1)); // numChannels
    c.extend_from_slice(&255u16.to_be_bytes()); // maxRun
    c.extend_from_slice(&0u32.to_be_bytes()); // maxFrameBytes
    c.extend_from_slice(&0u32.to_be_bytes()); // avgBitRate
    c.extend_from_slice(&format.sample_rate.to_be_bytes()); // sampleRate
    c
}

fn spawn_encoded_audio_player(player: AirPlayPlayer) -> std::io::Result<Child> {
    match player {
        AirPlayPlayer::Gstreamer => Command::new("gst-launch-1.0")
            .args([
                "-q",
                "fdsrc",
                "fd=0",
                "!",
                "matroskademux",
                "!",
                "decodebin",
                "!",
                "audioconvert",
                "!",
                "audioresample",
                "!",
                "autoaudiosink",
                "sync=false",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn(),
        AirPlayPlayer::Ffplay => Command::new("ffplay")
            .args([
                "-nodisp",
                "-fflags",
                "nobuffer",
                "-flags",
                "low_delay",
                "-f",
                "matroska",
                "-i",
                "pipe:0",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn(),
    }
}

impl AudioSession for PipeAudioSession {
    fn audio_process(&mut self, samples: &[f32]) {
        if let Some(tx) = &self.tx {
            let mut bytes = Vec::with_capacity(samples.len() * 4);
            for &s in samples {
                bytes.extend_from_slice(&s.to_le_bytes());
            }
            let _ = tx.try_send(bytes);
        }
    }

    fn audio_process_encoded(&mut self, data: &[u8]) {
        if self.encoded
            && let Some(tx) = &self.tx
        {
            let _ = tx.try_send(data.to_vec());
        }
    }

    fn audio_flush(&mut self) {
        // Encoded (AAC-ELD / ALAC) streams keep the player running across RTSP FLUSH;
        // teardown happens on drop. PCM keeps the original behaviour.
        if !self.encoded {
            self.shutdown();
        }
    }
}

impl Drop for PipeAudioSession {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn spawn_audio_player(player: AirPlayPlayer, format: AudioFormat) -> std::io::Result<Child> {
    let rate = format.sample_rate.to_string();
    let ch = format.channels.to_string();
    match player {
        AirPlayPlayer::Gstreamer => Command::new("gst-launch-1.0")
            .args([
                "-q",
                "fdsrc",
                "fd=0",
                "!",
                &format!(
                    "audio/x-raw,format=F32LE,rate={rate},channels={ch},layout=interleaved"
                ),
                "!",
                "audioconvert",
                "!",
                "audioresample",
                "!",
                "autoaudiosink",
                "sync=false",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn(),
        AirPlayPlayer::Ffplay => Command::new("ffplay")
            .args([
                "-nodisp",
                "-fflags",
                "nobuffer",
                "-flags",
                "low_delay",
                "-f",
                "f32le",
                "-ar",
                &rate,
                "-ac",
                &ch,
                "-i",
                "pipe:0",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn(),
    }
}

impl AudioHandler for ReceiverAudioHandler {
    fn audio_init(&self, format: AudioFormat) -> Box<dyn AudioSession> {
        (self.on_event)(AirPlayEvent::AudioStarted {
            codec: format!("{:?} ({} Hz, {} ch)", format.codec, format.sample_rate, format.channels),
        });
        Box::new(PipeAudioSession::spawn(self.player, format))
    }

    fn on_client_connected(&self, address: &str) {
        (self.on_event)(AirPlayEvent::ClientConnected {
            address: address.to_string(),
        });
    }

    fn on_client_disconnected(&self, address: &str) {
        (self.on_event)(AirPlayEvent::ClientDisconnected {
            address: address.to_string(),
        });
    }

    fn on_client_info(&self, device_id: &str, model: &str, name: &str) {
        (self.on_event)(AirPlayEvent::ClientInfo {
            name: name.to_string(),
            model: model.to_string(),
            device_id: device_id.to_string(),
        });
    }

    fn on_error(&self, err: &rsplay::Error) {
        (self.on_event)(AirPlayEvent::Error(err.to_string()));
    }
}

fn spawn_player(player: AirPlayPlayer) -> std::io::Result<Child> {
    match player {
        AirPlayPlayer::Gstreamer => Command::new("gst-launch-1.0")
            .args([
                "-q",
                "fdsrc",
                "fd=0",
                "!",
                "h264parse",
                "!",
                "avdec_h264",
                "max-threads=1",
                "!",
                "queue",
                "max-size-buffers=2",
                "leaky=downstream",
                "!",
                "videoconvert",
                "!",
                "videoscale",
                "!",
                "autovideosink",
                "sync=false",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn(),
        AirPlayPlayer::Ffplay => Command::new("ffplay")
            .args([
                "-f",
                "h264",
                "-fflags",
                "nobuffer+fastseek+discardcorrupt",
                "-flags",
                "low_delay",
                "-probesize",
                "32",
                "-analyzeduration",
                "0",
                "-framedrop",
                "-threads",
                "1",
                "-vf",
                "setpts=N/60/TB",
                "-window_title",
                "LiTunes AirPlay Mirror",
                "-i",
                "pipe:0",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn(),
    }
}

enum MdnsPublisher {
    ChildPair {
        airplay: Child,
        raop: Child,
    },
    PureRust(mdns_sd::ServiceDaemon),
}

impl MdnsPublisher {
    fn stop(self) {
        match self {
            Self::ChildPair {
                mut airplay,
                mut raop,
            } => {
                let _ = airplay.kill();
                let _ = airplay.wait();
                let _ = raop.kill();
                let _ = raop.wait();
            }
            Self::PureRust(daemon) => {
                let _ = daemon.shutdown();
            }
        }
    }
}

fn avahi_daemon_reachable() -> bool {
    std::path::Path::new("/run/avahi-daemon/socket").exists()
        || std::path::Path::new("/var/run/avahi-daemon/socket").exists()
}

fn spawn_cli_mdns(
    program: &str,
    extra_domain: Option<&str>,
    name: &str,
    service_type: &str,
    port: u16,
    txt: &BTreeMap<String, String>,
) -> std::result::Result<Option<Child>, std::io::Error> {
    if program == "avahi-publish" && !avahi_daemon_reachable() {
        return Ok(None);
    }
    let mut cmd = Command::new(program);
    cmd.arg(if program == "avahi-publish" { "-s" } else { "-R" })
        .arg(name)
        .arg(service_type);
    if let Some(dom) = extra_domain {
        cmd.arg(dom);
    }
    cmd.arg(port.to_string());
    for (k, v) in txt {
        cmd.arg(format!("{k}={v}"));
    }
    cmd.stdout(Stdio::null()).stderr(Stdio::null());
    match cmd.spawn() {
        Ok(mut child) => {
            // Verify the CLI publisher did not immediately exit (e.g. daemon not running).
            std::thread::sleep(std::time::Duration::from_millis(120));
            if let Ok(Some(_status)) = child.try_wait() {
                return Ok(None);
            }
            Ok(Some(child))
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

fn start_mdns_advertisement(info: &rsplay::ServiceInfo) -> Result<(&'static str, MdnsPublisher)> {
    if let Some(mut airplay) = spawn_cli_mdns(
        "avahi-publish",
        None,
        &info.airplay_name,
        "_airplay._tcp",
        info.port,
        &info.airplay_txt,
    )? {
        if let Some(raop) = spawn_cli_mdns(
            "avahi-publish",
            None,
            &info.raop_name,
            "_raop._tcp",
            info.port,
            &info.raop_txt,
        )? {
            return Ok(("avahi-publish", MdnsPublisher::ChildPair { airplay, raop }));
        }
        let _ = airplay.kill();
        let _ = airplay.wait();
    }

    if let Some(airplay) = spawn_cli_mdns(
        "dns-sd",
        Some("local"),
        &info.airplay_name,
        "_airplay._tcp",
        info.port,
        &info.airplay_txt,
    )? {
        let raop = spawn_cli_mdns(
            "dns-sd",
            Some("local"),
            &info.raop_name,
            "_raop._tcp",
            info.port,
            &info.raop_txt,
        )?
        .context("spawning dns-sd for _raop._tcp")?;
        return Ok(("dns-sd", MdnsPublisher::ChildPair { airplay, raop }));
    }

    let daemon = mdns_sd::ServiceDaemon::new().context("starting pure-Rust mdns-sd daemon")?;
    let host_name = format!(
        "{}.local.",
        info.airplay_name
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
            .collect::<String>()
            .to_ascii_lowercase()
    );
    let airplay_props: Vec<(String, String)> = info
        .airplay_txt
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let raop_props: Vec<(String, String)> = info
        .raop_txt
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();

    let airplay_svc = mdns_sd::ServiceInfo::new(
        "_airplay._tcp.local.",
        &info.airplay_name,
        &host_name,
        "",
        info.port,
        airplay_props.as_slice(),
    )
    .context("building _airplay._tcp mDNS ServiceInfo")?
    .enable_addr_auto();
    let raop_svc = mdns_sd::ServiceInfo::new(
        "_raop._tcp.local.",
        &info.raop_name,
        &host_name,
        "",
        info.port,
        raop_props.as_slice(),
    )
    .context("building _raop._tcp mDNS ServiceInfo")?
    .enable_addr_auto();

    daemon
        .register(airplay_svc)
        .context("registering _airplay._tcp with mdns-sd")?;
    daemon
        .register(raop_svc)
        .context("registering _raop._tcp with mdns-sd")?;
    Ok(("mdns-sd (pure-Rust)", MdnsPublisher::PureRust(daemon)))
}

/// Start the AirPlay Screen Mirroring receiver and publish mDNS records.
pub async fn start_airplay_receiver<F>(config: AirPlayConfig, on_event: F) -> Result<AirPlayHandle>
where
    F: Fn(AirPlayEvent) + Send + Sync + 'static,
{
    let cb: EventCallback = Arc::new(on_event);
    let mut server = Server::builder()
        .name(&config.name)
        .port(config.port)
        .use_legacy_ports(false)
        .receiver_mode(ReceiverMode::Mirroring)
        .video_handler(Arc::new(PipeVideoHandler {
            player: config.player,
            on_event: cb.clone(),
        }))
        .build(Arc::new(ReceiverAudioHandler {
            player: config.player,
            on_event: cb.clone(),
        }))
        .context("building rsplay AirPlay server")?;

    server
        .start_without_discovery()
        .await
        .context("starting rsplay RTSP listener")?;

    let info = server.service_info();
    let (mdns_backend, mdns_pub) = match start_mdns_advertisement(&info) {
        Ok(res) => res,
        Err(err) => {
            server.stop().await;
            return Err(err);
        }
    };

    (cb)(AirPlayEvent::Started {
        port: info.port,
        name: info.airplay_name,
        player: config.player.as_str().to_string(),
        mdns_backend: mdns_backend.to_string(),
    });

    let (stop_tx, stop_rx) = oneshot::channel::<()>();
    let task = tokio::spawn(async move {
        let _ = stop_rx.await;
        mdns_pub.stop();
        server.stop().await;
        (cb)(AirPlayEvent::Stopped);
    });

    Ok(AirPlayHandle {
        stop_tx: Some(stop_tx),
        task: Some(task),
    })
}

/// Run the AirPlay Screen Mirroring receiver in the foreground until Ctrl+C.
pub async fn run_airplay_until_ctrl_c(config: AirPlayConfig) -> Result<()> {
    let handle = start_airplay_receiver(config, |ev| match ev {
        AirPlayEvent::Started {
            port,
            name,
            player,
            mdns_backend,
        } => {
            eprintln!("[airplay] Listening on 0.0.0.0:{port} (name={name:?}, player={player}, mDNS={mdns_backend})");
            eprintln!("[airplay] Select {name:?} in iPhone Screen Mirroring. Press Ctrl+C to stop.");
        }
        AirPlayEvent::ClientConnected { address } => {
            eprintln!("[airplay] Client connected: {address}");
        }
        AirPlayEvent::ClientInfo {
            name,
            model,
            device_id,
        } => {
            eprintln!("[airplay] Client info: name={name:?}, model={model:?}, device_id={device_id}");
        }
        AirPlayEvent::VideoStarted => eprintln!("[airplay] Video stream started"),
        AirPlayEvent::AudioStarted { codec } => eprintln!("[airplay] Audio stream started: {codec}"),
        AirPlayEvent::ResolutionChanged { width, height } => {
            eprintln!("[airplay] Resolution changed: {width}x{height}");
        }
        AirPlayEvent::VideoEnded => eprintln!("[airplay] Video stream ended"),
        AirPlayEvent::ClientDisconnected { address } => {
            eprintln!("[airplay] Client disconnected: {address}");
        }
        AirPlayEvent::Error(err) => eprintln!("[airplay] Error: {err}"),
        AirPlayEvent::Stopped => eprintln!("[airplay] Stopped"),
    })
    .await?;

    tokio::signal::ctrl_c()
        .await
        .context("waiting for Ctrl+C")?;
    eprintln!("\n[airplay] Stopping...");
    handle.stop().await;
    Ok(())
}
