// SPDX-FileCopyrightText: 2026 Uncore <https://github.com/uncor3>
// SPDX-License-Identifier: GPL-3.0-or-later

//! RTSP state machine and method handlers (UxPlay raop_handlers.h & http_handlers.h).

use std::{
    io::Cursor,
    net::{IpAddr, SocketAddr},
    sync::Arc,
};

use log::{debug, error, info, warn};
use tokio::{
    net::{TcpListener, UdpSocket},
    sync::mpsc,
};
use tokio_util::sync::CancellationToken;

use crate::{
    audio::{receiver::AudioCommand, run_audio_receiver},
    config::ReceiverMode,
    config::ServerConfig,
    crypto::{
        AudioCipher, FairPlay, PairVerifySession, PairingIdentity, VideoCipher, derive_eaes_key,
        derive_stream_key_iv,
    },
    mirror::run_mirror_receiver,
    ntp::{NtpClock, run_ntp_service},
    protocol::rtsp::{RtspRequest, RtspResponse},
    types::{AudioCodec, AudioFormat, AudioHandler, VideoHandler},
};

pub struct ConnectionHandler {
    client_addr: SocketAddr,
    config: ServerConfig,
    video_handler: Arc<dyn VideoHandler>,
    audio_handler: Arc<dyn AudioHandler>,
    ntp_clock: Arc<NtpClock>,
    fairplay: FairPlay,
    pairing_identity: Arc<PairingIdentity>,
    pair_setup_complete: bool,
    pair_verify: Option<PairVerifySession>,
    ecdh_shared: Option<[u8; 32]>,
    session_aes_key: Option<[u8; 16]>,
    session_aes_iv: Option<[u8; 16]>,
    video_cancel: Option<CancellationToken>,
    audio_cancel: Option<CancellationToken>,
    audio_commands: Option<mpsc::UnboundedSender<AudioCommand>>,
    volume_db: f32,
    ntp_cancel: Option<CancellationToken>,
}

impl ConnectionHandler {
    pub fn new(
        client_addr: SocketAddr,
        config: ServerConfig,
        video_handler: Arc<dyn VideoHandler>,
        audio_handler: Arc<dyn AudioHandler>,
        pairing_identity: Arc<PairingIdentity>,
    ) -> Self {
        Self {
            client_addr,
            config,
            video_handler,
            audio_handler,
            ntp_clock: Arc::new(NtpClock::new()),
            fairplay: FairPlay::new(),
            pairing_identity,
            pair_setup_complete: false,
            pair_verify: None,
            ecdh_shared: None,
            session_aes_key: None,
            session_aes_iv: None,
            video_cancel: None,
            audio_cancel: None,
            audio_commands: None,
            volume_db: 0.0,
            ntp_cancel: None,
        }
    }

    pub async fn handle_request(&mut self, req: &RtspRequest) -> RtspResponse {
        let cseq = req.cseq();
        debug!("RTSP request: {} {} (cseq={:?})", req.method, req.uri, cseq);

        match req.method.as_str() {
            "OPTIONS" => self.handle_options(cseq),
            "GET" if req.uri.contains("/info") => self.handle_info(req, cseq),
            "POST" if req.uri.ends_with("/pair-setup") => self.handle_pair_setup(req, cseq),
            "POST" if req.uri.ends_with("/pair-verify") => self.handle_pair_verify(req, cseq),
            "POST" if req.uri.ends_with("/fp-setup") => self.handle_fp_setup(req, cseq),
            "POST" if req.uri.ends_with("/feedback") => RtspResponse::ok(cseq),
            "POST" if req.uri.ends_with("/audioMode") => self.handle_audio_mode(req, cseq),
            "SETUP" => self.handle_setup(req, cseq).await,
            "RECORD" => self.handle_record(cseq),
            "SET_PARAMETER" => self.handle_set_parameter(req, cseq).await,
            "GET_PARAMETER" => self.handle_get_parameter(req, cseq),
            "FLUSH" => self.handle_flush(req, cseq),
            "PAUSE" => RtspResponse::ok(cseq),
            "TEARDOWN" => self.handle_teardown(req, cseq),
            _ => {
                warn!("Unhandled RTSP method: {} {}", req.method, req.uri);
                RtspResponse::not_found(cseq)
            }
        }
    }

    fn handle_pair_setup(&mut self, req: &RtspRequest, cseq: Option<&str>) -> RtspResponse {
        if req.body.len() != 32 {
            warn!(
                "Invalid pair-setup payload length: {} bytes",
                req.body.len()
            );
            return RtspResponse::not_found(cseq);
        }

        self.pair_setup_complete = true;
        debug!("Legacy pair-setup complete");
        RtspResponse::ok(cseq).body(
            "application/octet-stream",
            self.pairing_identity.public_key().to_vec(),
        )
    }

    fn handle_pair_verify(&mut self, req: &RtspRequest, cseq: Option<&str>) -> RtspResponse {
        if !self.pair_setup_complete {
            warn!("Pair-verify received before pair-setup");
            return RtspResponse::not_found(cseq);
        }
        if req.body.len() != 68 {
            warn!(
                "Invalid pair-verify payload length: {} bytes",
                req.body.len()
            );
            return RtspResponse::not_found(cseq);
        }

        match req.body[0] {
            1 => {
                let mut client_curve_key = [0u8; 32];
                client_curve_key.copy_from_slice(&req.body[4..36]);
                let mut client_signing_key = [0u8; 32];
                client_signing_key.copy_from_slice(&req.body[36..68]);

                match PairVerifySession::begin(
                    &self.pairing_identity,
                    client_curve_key,
                    client_signing_key,
                ) {
                    Ok((session, response)) => {
                        self.pair_verify = Some(session);
                        debug!("Legacy pair-verify phase 1 complete");
                        RtspResponse::ok(cseq).body("application/octet-stream", response.to_vec())
                    }
                    Err(error) => {
                        warn!("Legacy pair-verify phase 1 failed: {error}");
                        RtspResponse::not_found(cseq)
                    }
                }
            }
            0 => {
                let Some(session) = self.pair_verify.take() else {
                    warn!("Pair-verify phase 2 received before phase 1");
                    return RtspResponse::not_found(cseq);
                };
                let mut signature = [0u8; 64];
                signature.copy_from_slice(&req.body[4..68]);
                match session.finish(signature) {
                    Ok(shared_secret) => {
                        self.ecdh_shared = Some(shared_secret);
                        debug!("Legacy pair-verify complete");
                        RtspResponse::ok(cseq).body("application/octet-stream", Vec::new())
                    }
                    Err(error) => {
                        warn!("Legacy pair-verify phase 2 failed: {error}");
                        RtspResponse::not_found(cseq)
                    }
                }
            }
            phase => {
                warn!("Unsupported pair-verify phase: {phase}");
                RtspResponse::not_found(cseq)
            }
        }
    }

    fn handle_options(&self, cseq: Option<&str>) -> RtspResponse {
        RtspResponse::ok(cseq).header(
            "Public",
            "ANNOUNCE, SETUP, RECORD, PAUSE, FLUSH, TEARDOWN, OPTIONS, GET_PARAMETER, SET_PARAMETER, POST, GET",
        )
    }

    fn handle_info(&self, req: &RtspRequest, cseq: Option<&str>) -> RtspResponse {
        let mac = format!(
            "{:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
            self.config.hwaddr[0],
            self.config.hwaddr[1],
            self.config.hwaddr[2],
            self.config.hwaddr[3],
            self.config.hwaddr[4],
            self.config.hwaddr[5]
        );

        let mut dict = plist::Dictionary::new();

        let mut add_txt_airplay = false;
        let mut add_txt_raop = false;
        if let Ok(plist::Value::Dictionary(req_dict)) =
            plist::Value::from_reader(Cursor::new(&req.body))
        {
            if let Some(plist::Value::Array(qualifiers)) = req_dict.get("qualifier") {
                for q in qualifiers {
                    if let Some(s) = q.as_string() {
                        if s == "txtAirPlay" {
                            add_txt_airplay = true;
                        } else if s == "txtRAOP" {
                            add_txt_raop = true;
                        }
                    }
                }
            }
        }

        // UxPlay returns only requested DNS-SD TXT records whenever this is the
        // qualifier form of GET /info, even if the qualifier is unknown.
        if req.content_type().is_some() {
            let mut airplay_txt_bytes = Vec::new();
            let features = self.config.feature_txt();
            for (k, v) in [
                ("deviceid", mac.as_str()),
                ("features", features.as_str()),
                ("flags", "0x4"),
                ("model", "AppleTV3,2"),
                ("srcvers", "220.68"),
                ("vv", "2"),
            ] {
                let entry = format!("{k}={v}");
                airplay_txt_bytes.push(entry.len() as u8);
                airplay_txt_bytes.extend_from_slice(entry.as_bytes());
            }

            if add_txt_airplay {
                dict.insert("txtAirPlay".into(), plist::Value::Data(airplay_txt_bytes));
            }
            if add_txt_raop {
                dict.insert("txtRAOP".into(), plist::Value::Data(Vec::new()));
            }
        } else {
            dict.insert("deviceID".into(), plist::Value::String(mac.clone()));
            dict.insert("macAddress".into(), plist::Value::String(mac));
            dict.insert(
                "pk".into(),
                plist::Value::Data(self.pairing_identity.public_key().to_vec()),
            );
            dict.insert(
                "name".into(),
                plist::Value::String(self.config.name.clone()),
            );
            dict.insert(
                "features".into(),
                plist::Value::Integer((self.config.feature_bits() as i64).into()),
            );
            dict.insert("model".into(), plist::Value::String("AppleTV3,2".into()));
            dict.insert(
                "pi".into(),
                plist::Value::String("2e388006-13ba-4041-9a67-25dd4a43d536".into()),
            );
            dict.insert(
                "sourceVersion".into(),
                plist::Value::String("220.68".into()),
            );
            dict.insert("statusFlags".into(), plist::Value::Integer(68.into()));
            dict.insert("vv".into(), plist::Value::Integer(2.into()));
            dict.insert("keepAliveLowPower".into(), plist::Value::Integer(1.into()));
            dict.insert(
                "keepAliveSendStatsAsBody".into(),
                plist::Value::Boolean(true),
            );

            if cseq.is_some() {
                let audio_latencies = [100_i64, 101]
                    .into_iter()
                    .map(|stream_type| {
                        let mut latency = plist::Dictionary::new();
                        latency.insert("type".into(), plist::Value::Integer(stream_type.into()));
                        latency
                            .insert("inputLatencyMicros".into(), plist::Value::Integer(0.into()));
                        latency.insert("audioType".into(), plist::Value::String("default".into()));
                        latency.insert("outputLatencyMicros".into(), plist::Value::Boolean(false));
                        plist::Value::Dictionary(latency)
                    })
                    .collect();
                dict.insert(
                    "audioLatencies".into(),
                    plist::Value::Array(audio_latencies),
                );

                let audio_formats = [100_i64, 101]
                    .into_iter()
                    .map(|stream_type| {
                        let mut format = plist::Dictionary::new();
                        format.insert("type".into(), plist::Value::Integer(stream_type.into()));
                        format.insert(
                            "audioInputFormats".into(),
                            plist::Value::Integer(0x3fffffc_i64.into()),
                        );
                        format.insert(
                            "audioOutputFormats".into(),
                            plist::Value::Integer(0x3fffffc_i64.into()),
                        );
                        plist::Value::Dictionary(format)
                    })
                    .collect();
                dict.insert("audioFormats".into(), plist::Value::Array(audio_formats));

                if self.config.receiver_mode == ReceiverMode::AudioOnly {
                    let mut body = Vec::new();
                    if let Err(e) = plist::Value::Dictionary(dict).to_writer_binary(&mut body) {
                        error!("Failed to serialize /info plist: {e}");
                        return RtspResponse::not_found(cseq);
                    }
                    return RtspResponse::ok(cseq).body("application/x-apple-binary-plist", body);
                }

                let mut display = plist::Dictionary::new();
                let display_config = &self.config.display;
                display.insert(
                    "uuid".into(),
                    plist::Value::String("e0ff8a27-6738-3d56-8a16-cc53aacee925".into()),
                );
                for key in ["widthPhysical", "heightPhysical"] {
                    display.insert(key.into(), plist::Value::Integer(0.into()));
                }
                for key in ["width", "widthPixels"] {
                    display.insert(
                        key.into(),
                        plist::Value::Integer(display_config.width.into()),
                    );
                }
                for key in ["height", "heightPixels"] {
                    display.insert(
                        key.into(),
                        plist::Value::Integer(display_config.height.into()),
                    );
                }
                display.insert("rotation".into(), plist::Value::Boolean(false));
                display.insert(
                    "refreshRate".into(),
                    plist::Value::Real(1.0 / f64::from(display_config.refresh_rate)),
                );
                display.insert(
                    "maxFPS".into(),
                    plist::Value::Integer(display_config.max_fps.into()),
                );
                display.insert(
                    "overscanned".into(),
                    plist::Value::Boolean(display_config.overscanned),
                );
                display.insert("features".into(), plist::Value::Integer(14.into()));
                dict.insert(
                    "displays".into(),
                    plist::Value::Array(vec![plist::Value::Dictionary(display)]),
                );
            }
        }

        let mut body = Vec::new();
        if let Err(e) = plist::Value::Dictionary(dict).to_writer_binary(&mut body) {
            error!("Failed to serialize /info plist: {e}");
            return RtspResponse::not_found(cseq);
        }

        RtspResponse::ok(cseq).body("application/x-apple-binary-plist", body)
    }

    fn handle_fp_setup(&mut self, req: &RtspRequest, cseq: Option<&str>) -> RtspResponse {
        let data = &req.body;
        if data.len() == 16 {
            // M1: Mode selection
            let req_array: &[u8; 16] = match data.as_slice().try_into() {
                Ok(arr) => arr,
                Err(_) => return RtspResponse::not_found(cseq),
            };
            match self.fairplay.setup(req_array) {
                Ok(reply) => {
                    debug!("FairPlay M1 setup successful (142 bytes)");
                    RtspResponse::ok(cseq).body("application/octet-stream", reply.to_vec())
                }
                Err(e) => {
                    error!("FairPlay M1 setup failed: {e}");
                    RtspResponse::not_found(cseq)
                }
            }
        } else if data.len() == 164 {
            // M2: Key handshake
            let req_array: &[u8; 164] = match data.as_slice().try_into() {
                Ok(arr) => arr,
                Err(_) => return RtspResponse::not_found(cseq),
            };
            match self.fairplay.handshake(req_array) {
                Ok(reply) => {
                    debug!("FairPlay M2 handshake successful (32 bytes)");
                    RtspResponse::ok(cseq).body("application/octet-stream", reply.to_vec())
                }
                Err(e) => {
                    error!("FairPlay M2 handshake failed: {e}");
                    RtspResponse::not_found(cseq)
                }
            }
        } else {
            warn!("Invalid fp-setup payload length: {} bytes", data.len());
            RtspResponse::not_found(cseq)
        }
    }

    fn handle_audio_mode(&self, req: &RtspRequest, cseq: Option<&str>) -> RtspResponse {
        match plist::Value::from_reader(Cursor::new(&req.body)) {
            Ok(plist::Value::Dictionary(dict)) => {
                if let Some(mode) = dict.get("audioMode").and_then(plist::Value::as_string) {
                    // UxPlay acknowledges this notification but does not alter
                    // either media pipeline. The usual value is "default".
                    debug!("AirPlay audio mode notification: {mode}");
                } else {
                    debug!("AirPlay audio mode notification contained no audioMode value");
                }
            }
            Ok(_) => debug!("AirPlay audio mode notification was not a dictionary"),
            Err(error) => debug!("Could not parse AirPlay audio mode notification: {error}"),
        }

        RtspResponse::ok(cseq)
    }

    async fn handle_setup(&mut self, req: &RtspRequest, cseq: Option<&str>) -> RtspResponse {
        // Parse plist
        let plist_val = match plist::Value::from_reader(Cursor::new(&req.body)) {
            Ok(val) => val,
            Err(e) => {
                error!("Failed to parse SETUP plist: {e}");
                return RtspResponse::not_found(cseq);
            }
        };

        let dict = match plist_val.as_dictionary() {
            Some(d) => d,
            None => {
                error!("SETUP plist root is not a dictionary");
                return RtspResponse::not_found(cseq);
            }
        };

        if let (Some(device_id), Some(model), Some(name)) = (
            dict.get("deviceID").and_then(plist::Value::as_string),
            dict.get("model").and_then(plist::Value::as_string),
            dict.get("name").and_then(plist::Value::as_string),
        ) {
            self.audio_handler.on_client_info(device_id, model, name);
        }

        // Decrypt master AES key from ekey using FairPlay
        // AirPlay negotiates keys/timing in the first SETUP and streams in a
        // later SETUP. Preserve the decrypted material across both requests.
        if let Some(ekey_val) = dict.get("ekey").and_then(|v| v.as_data()) {
            if ekey_val.len() == 72 {
                let ekey_arr: &[u8; 72] = ekey_val.try_into().unwrap();
                match self.fairplay.decrypt(ekey_arr) {
                    Ok(k) => {
                        self.session_aes_key = Some(k);
                        debug!("FairPlay decrypted master AES key: {:02x?}", &k[..4]);
                    }
                    Err(e) => {
                        error!("FairPlay key decryption failed: {e}");
                        return RtspResponse::not_found(cseq);
                    }
                }
            }
        }

        let mut aesiv = self.session_aes_iv.unwrap_or([0u8; 16]);
        if let Some(eiv_val) = dict.get("eiv").and_then(|v| v.as_data()) {
            if eiv_val.len() == 16 {
                aesiv.copy_from_slice(eiv_val);
                self.session_aes_iv = Some(aesiv);
            }
        }

        // Setup NTP timing port if requested
        let mut timing_lport = 0u16;
        if let Some(timing_rport_val) = dict.get("timingPort").and_then(|v| v.as_unsigned_integer())
        {
            let timing_rport = timing_rport_val as u16;
            let bind_port = if self.config.use_legacy_ports {
                7011
            } else {
                0
            };
            match UdpSocket::bind(SocketAddr::new(IpAddr::from([0, 0, 0, 0]), bind_port)).await {
                Ok(socket) => {
                    timing_lport = socket.local_addr().map(|a| a.port()).unwrap_or(bind_port);
                    let remote_timing_addr = SocketAddr::new(self.client_addr.ip(), timing_rport);
                    if let Some(cancel) = self.ntp_cancel.take() {
                        cancel.cancel();
                    }
                    let ntp_cancel = CancellationToken::new();
                    self.ntp_cancel = Some(ntp_cancel.clone());
                    tokio::spawn(run_ntp_service(
                        socket,
                        remote_timing_addr,
                        self.ntp_clock.clone(),
                        ntp_cancel,
                    ));
                    debug!("NTP timing bound to UDP {timing_lport}, target {remote_timing_addr}");
                }
                Err(e) => {
                    warn!("Failed to bind UDP timing socket: {e}");
                }
            }
        }

        let mut res_streams = Vec::new();

        // Process streams array
        if let Some(streams) = dict.get("streams").and_then(|v| v.as_array()) {
            for stream in streams {
                let s_dict = match stream.as_dictionary() {
                    Some(d) => d,
                    None => continue,
                };

                let stream_type = s_dict
                    .get("type")
                    .and_then(|v| v.as_unsigned_integer())
                    .unwrap_or(0);
                debug!("Setting up stream type {stream_type}");

                match stream_type {
                    // Type 110: Video Screen Mirroring
                    110 => {
                        if self.config.receiver_mode == ReceiverMode::AudioOnly {
                            warn!("Rejected video stream while running in audio-only mode");
                            return RtspResponse::parameter_not_understood(cseq);
                        }
                        let Some(aeskey) = self.session_aes_key else {
                            error!("Video SETUP received before FairPlay key negotiation");
                            return RtspResponse::not_found(cseq);
                        };
                        let stream_id = s_dict
                            .get("streamConnectionID")
                            .and_then(apple_plist_u64)
                            .unwrap_or(0);

                        let stream_seed = self
                            .ecdh_shared
                            .as_ref()
                            .map_or(aeskey, |shared| derive_eaes_key(&aeskey, shared));
                        let (v_key, v_iv) = derive_stream_key_iv(&stream_seed, stream_id);
                        debug!(
                            "Initializing video AES-CTR: streamConnectionID={stream_id}, paired={}",
                            self.ecdh_shared.is_some()
                        );
                        let cipher = VideoCipher::new(&v_key, &v_iv);

                        let bind_port = if self.config.use_legacy_ports {
                            7100
                        } else {
                            0
                        };
                        let listener = match TcpListener::bind(SocketAddr::new(
                            IpAddr::from([0, 0, 0, 0]),
                            bind_port,
                        ))
                        .await
                        {
                            Ok(l) => l,
                            Err(e) => {
                                error!(
                                    "Failed to bind video mirror TCP socket on {bind_port}: {e}"
                                );
                                return RtspResponse::not_found(cseq);
                            }
                        };
                        let mirror_port =
                            listener.local_addr().map(|a| a.port()).unwrap_or(bind_port);

                        if let Some(cancel) = self.video_cancel.take() {
                            cancel.cancel();
                        }
                        let video_cancel = CancellationToken::new();
                        self.video_cancel = Some(video_cancel.clone());

                        let session = self.video_handler.video_init();
                        tokio::spawn(run_mirror_receiver(
                            listener,
                            cipher,
                            session,
                            self.ntp_clock.clone(),
                            video_cancel,
                        ));

                        let mut s_resp = plist::Dictionary::new();
                        s_resp.insert(
                            "dataPort".into(),
                            plist::Value::Integer((mirror_port as i64).into()),
                        );
                        s_resp.insert("type".into(), plist::Value::Integer(110.into()));
                        res_streams.push(plist::Value::Dictionary(s_resp));
                        info!("Video mirror stream (type 110) ready on TCP port {mirror_port}");
                    }
                    // Type 96: Realtime Audio
                    96 => {
                        let Some(aeskey) = self.session_aes_key else {
                            error!("Audio SETUP received before FairPlay key negotiation");
                            return RtspResponse::not_found(cseq);
                        };
                        let aesiv = self.session_aes_iv.unwrap_or([0u8; 16]);
                        let ct = s_dict
                            .get("ct")
                            .and_then(|v| v.as_unsigned_integer())
                            .unwrap_or(8);
                        let codec = match ct {
                            1 => AudioCodec::Pcm,
                            2 => AudioCodec::Alac,
                            8 => AudioCodec::AacEld,
                            unsupported => {
                                warn!(
                                    "Rejected unsupported AirPlay audio compression type {unsupported}"
                                );
                                return RtspResponse::parameter_not_understood(cseq);
                            }
                        };
                        let format = AudioFormat {
                            codec,
                            sample_rate: 44_100,
                            channels: 2,
                            bit_depth: 16,
                        };

                        let cipher = AudioCipher::new(&aeskey, &aesiv);
                        let session = self.audio_handler.audio_init(format);

                        let (data_bind, control_bind) = if self.config.use_legacy_ports {
                            (6000, 6001)
                        } else {
                            (0, 0)
                        };

                        let data_sock = match UdpSocket::bind(SocketAddr::new(
                            IpAddr::from([0, 0, 0, 0]),
                            data_bind,
                        ))
                        .await
                        {
                            Ok(s) => s,
                            Err(e) => {
                                error!("Failed to bind audio data socket on {data_bind}: {e}");
                                return RtspResponse::not_found(cseq);
                            }
                        };
                        let control_sock = match UdpSocket::bind(SocketAddr::new(
                            IpAddr::from([0, 0, 0, 0]),
                            control_bind,
                        ))
                        .await
                        {
                            Ok(s) => s,
                            Err(e) => {
                                error!(
                                    "Failed to bind audio control socket on {control_bind}: {e}"
                                );
                                return RtspResponse::not_found(cseq);
                            }
                        };

                        let data_port = data_sock
                            .local_addr()
                            .map(|a| a.port())
                            .unwrap_or(data_bind);
                        let control_port = control_sock
                            .local_addr()
                            .map(|a| a.port())
                            .unwrap_or(control_bind);

                        if let Some(cancel) = self.audio_cancel.take() {
                            cancel.cancel();
                        }
                        let audio_cancel = CancellationToken::new();
                        self.audio_cancel = Some(audio_cancel.clone());
                        let (audio_commands, command_rx) = mpsc::unbounded_channel();
                        self.audio_commands = Some(audio_commands.clone());
                        let remote_control = s_dict
                            .get("controlPort")
                            .and_then(apple_plist_u64)
                            .and_then(|port| u16::try_from(port).ok())
                            .filter(|port| *port != 0)
                            .map(|port| SocketAddr::new(self.client_addr.ip(), port));

                        tokio::spawn(run_audio_receiver(
                            data_sock,
                            control_sock,
                            cipher,
                            format,
                            session,
                            self.ntp_clock.clone(),
                            remote_control,
                            command_rx,
                            audio_cancel,
                        ));
                        let _ = audio_commands
                            .send(AudioCommand::SetVolume(db_to_linear(self.volume_db)));

                        let mut s_resp = plist::Dictionary::new();
                        s_resp.insert(
                            "dataPort".into(),
                            plist::Value::Integer((data_port as i64).into()),
                        );
                        s_resp.insert(
                            "controlPort".into(),
                            plist::Value::Integer((control_port as i64).into()),
                        );
                        s_resp.insert("type".into(), plist::Value::Integer(96.into()));
                        res_streams.push(plist::Value::Dictionary(s_resp));
                        info!(
                            "Audio stream (type 96) ready on UDP ports (data={data_port}, control={control_port})"
                        );
                    }
                    _ => {
                        warn!("Ignored unknown stream type {stream_type}");
                    }
                }
            }
        }

        let mut res_dict = plist::Dictionary::new();
        res_dict.insert("eventPort".into(), plist::Value::Integer(0.into()));
        res_dict.insert(
            "timingPort".into(),
            plist::Value::Integer((timing_lport as i64).into()),
        );
        if dict
            .get("streams")
            .and_then(|value| value.as_array())
            .is_some()
        {
            res_dict.insert("streams".into(), plist::Value::Array(res_streams));
        }

        let mut body_bytes = Vec::new();
        if let Err(e) = plist::Value::Dictionary(res_dict).to_writer_binary(&mut body_bytes) {
            error!("Failed to serialize SETUP response plist: {e}");
            return RtspResponse::not_found(cseq);
        }

        RtspResponse::ok(cseq).body("application/x-apple-binary-plist", body_bytes)
    }

    fn handle_record(&self, cseq: Option<&str>) -> RtspResponse {
        debug!("AirPlay recording started");
        RtspResponse::ok(cseq).header("Audio-Latency", "11025")
    }

    fn handle_get_parameter(&self, req: &RtspRequest, cseq: Option<&str>) -> RtspResponse {
        if req.content_type() != Some("text/parameters") {
            return RtspResponse::parameter_not_understood(cseq);
        }

        if req
            .body
            .split(|byte| matches!(byte, b'\r' | b'\n'))
            .any(|parameter| parameter == b"volume")
        {
            return RtspResponse::ok(cseq).body(
                "text/parameters",
                format!("volume: {:.6}\r\n", self.volume_db).into_bytes(),
            );
        }

        RtspResponse::ok(cseq)
    }

    async fn handle_set_parameter(
        &mut self,
        req: &RtspRequest,
        cseq: Option<&str>,
    ) -> RtspResponse {
        if let Ok(text) = std::str::from_utf8(&req.body) {
            for line in text.lines() {
                if let Some(vol_str) = line.strip_prefix("volume: ") {
                    if let Ok(vol_db) = vol_str.trim().parse::<f32>() {
                        // UxPlay volume mapping: -30.0 dB to 0.0 dB, -144.0 dB = mute
                        let linear = if vol_db <= -144.0 {
                            0.0
                        } else {
                            10.0f32.powf(vol_db / 20.0).clamp(0.0, 1.0)
                        };
                        self.volume_db = vol_db;
                        if let Some(commands) = &self.audio_commands {
                            let _ = commands.send(AudioCommand::SetVolume(linear));
                        }
                        debug!("AirPlay volume set: {vol_db:.1} dB -> linear {linear:.2}");
                    }
                }
            }
        }
        RtspResponse::ok(cseq)
    }

    fn handle_flush(&self, req: &RtspRequest, cseq: Option<&str>) -> RtspResponse {
        let sequence = req
            .headers
            .get("rtp-info")
            .and_then(|value| {
                value
                    .split(';')
                    .find_map(|part| part.trim().strip_prefix("seq="))
            })
            .and_then(|value| value.parse::<u16>().ok());
        if let Some(commands) = &self.audio_commands {
            let _ = commands.send(AudioCommand::Flush(sequence));
        }
        RtspResponse::ok(cseq)
    }

    fn handle_teardown(&mut self, req: &RtspRequest, cseq: Option<&str>) -> RtspResponse {
        let stream_types = plist::Value::from_reader(Cursor::new(&req.body))
            .ok()
            .and_then(|value| {
                value
                    .as_dictionary()
                    .and_then(|dict| dict.get("streams"))
                    .and_then(|streams| streams.as_array())
                    .map(|streams| {
                        streams
                            .iter()
                            .filter_map(|stream| {
                                stream
                                    .as_dictionary()
                                    .and_then(|dict| dict.get("type"))
                                    .and_then(apple_plist_u64)
                            })
                            .collect::<Vec<_>>()
                    })
            });
        let teardown_audio = stream_types
            .as_deref()
            .is_some_and(|types| types.contains(&96));
        let teardown_video = stream_types
            .as_deref()
            .is_some_and(|types| types.contains(&110));
        let teardown_all = !teardown_audio && !teardown_video;
        info!(
            "AirPlay teardown: audio={teardown_audio}, video={teardown_video}, all={teardown_all}"
        );

        if teardown_audio || teardown_all {
            if let Some(cancel) = self.audio_cancel.take() {
                cancel.cancel();
            }
            self.audio_commands = None;
        }
        if teardown_video || teardown_all {
            if let Some(cancel) = self.video_cancel.take() {
                cancel.cancel();
            }
        }
        if teardown_all {
            if let Some(cancel) = self.ntp_cancel.take() {
                cancel.cancel();
            }
        }
        RtspResponse::ok(cseq)
    }
}

fn db_to_linear(volume_db: f32) -> f32 {
    if volume_db <= -144.0 {
        0.0
    } else {
        10.0f32.powf(volume_db / 20.0).clamp(0.0, 1.0)
    }
}

/// libplist's `plist_get_uint_val` preserves all 64 bits even when the high bit
/// is set. Apple's binary plist integers are otherwise decoded as signed by the
/// Rust plist crate, so reinterpret negative `i64` values instead of rejecting
/// valid AirPlay identifiers above `i64::MAX`.
fn apple_plist_u64(value: &plist::Value) -> Option<u64> {
    value
        .as_unsigned_integer()
        .or_else(|| value.as_signed_integer().map(|signed| signed as u64))
}

#[cfg(test)]
mod tests {
    use super::apple_plist_u64;

    #[test]
    fn preserves_high_bit_apple_uint64_values() {
        let expected = 15_666_720_958_763_190_516_u64;
        let encoded = plist::Value::Integer((expected as i64).into());
        assert_eq!(apple_plist_u64(&encoded), Some(expected));
    }
}

impl Drop for ConnectionHandler {
    fn drop(&mut self) {
        if let Some(cancel) = self.video_cancel.take() {
            cancel.cancel();
        }
        if let Some(cancel) = self.audio_cancel.take() {
            cancel.cancel();
        }
        if let Some(cancel) = self.ntp_cancel.take() {
            cancel.cancel();
        }
    }
}
