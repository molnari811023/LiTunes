// SPDX-FileCopyrightText: 2026 Uncore <https://github.com/uncor3>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Top-level Server coordinating RTSP, media streams, and discovery info.

use std::{
    collections::BTreeMap,
    net::{IpAddr, SocketAddr},
    sync::Arc,
};

use log::info;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

use crate::{
    config::{DisplayConfig, ReceiverMode, ServerConfig},
    crypto::PairingIdentity,
    error::{Error, Result},
    protocol::run_rtsp_server,
    types::{AirPlayMode, AudioHandler, PairingStore, VideoHandler},
};

/// Service advertisement metadata for DNS-SD discovery (mDNS).
#[derive(Clone, Debug)]
pub struct ServiceInfo {
    pub airplay_name: String,
    pub raop_name: String,
    pub port: u16,
    pub airplay_txt: BTreeMap<String, String>,
    pub raop_txt: BTreeMap<String, String>,
}

/// Builder for constructing an AirPlay `Server`.
pub struct ServerBuilder {
    config: ServerConfig,
    video_handler: Option<Arc<dyn VideoHandler>>,
    pairing_store: Option<Arc<dyn PairingStore>>,
}

impl ServerBuilder {
    pub fn new() -> Self {
        Self {
            config: ServerConfig::default(),
            video_handler: None,
            pairing_store: None,
        }
    }

    pub fn name(mut self, name: impl Into<String>) -> Self {
        self.config.name = name.into();
        self
    }

    pub fn hwaddr(mut self, hwaddr: [u8; 6]) -> Self {
        self.config.hwaddr = hwaddr;
        self
    }

    pub fn port(mut self, port: u16) -> Self {
        self.config.port = port;
        self
    }

    pub fn use_legacy_ports(mut self, enabled: bool) -> Self {
        self.config.use_legacy_ports = enabled;
        self
    }

    pub fn max_clients(mut self, max: usize) -> Self {
        self.config.max_clients = max;
        self
    }

    pub fn mode(mut self, mode: AirPlayMode) -> Self {
        self.config.mode = mode;
        self
    }

    pub fn display(mut self, display: DisplayConfig) -> Self {
        self.config.display = display;
        self
    }

    pub fn h265(mut self, enabled: bool) -> Self {
        self.config.video.h265 = enabled;
        self
    }

    pub fn receiver_mode(mut self, mode: ReceiverMode) -> Self {
        self.config.receiver_mode = mode;
        self
    }

    pub fn video_handler(mut self, handler: Arc<dyn VideoHandler>) -> Self {
        self.video_handler = Some(handler);
        self
    }

    pub fn pairing_store(mut self, store: Arc<dyn PairingStore>) -> Self {
        self.pairing_store = Some(store);
        self
    }

    pub fn build(self, audio_handler: Arc<dyn AudioHandler>) -> Result<Server> {
        if self.config.display.width == 0 || self.config.display.height == 0 {
            return Err(Error::Config("display dimensions must be non-zero".into()));
        }
        if self.config.display.refresh_rate == 0 || self.config.display.max_fps == 0 {
            return Err(Error::Config(
                "display refresh rate and maximum FPS must be non-zero".into(),
            ));
        }
        let video_handler = self
            .video_handler
            .ok_or_else(|| Error::Config("video_handler must be specified".into()))?;

        let pairing_identity = match self
            .pairing_store
            .as_ref()
            .and_then(|store| store.load_identity())
        {
            Some(seed) => PairingIdentity::from_seed(seed),
            None => {
                let identity = PairingIdentity::generate();
                if let Some(store) = &self.pairing_store {
                    store.save_identity(identity.seed());
                }
                identity
            }
        };

        Ok(Server {
            config: self.config,
            video_handler,
            audio_handler,
            pairing_identity: Arc::new(pairing_identity),
            bound_port: None,
            cancellation: None,
            server_task: None,
        })
    }
}

impl Default for ServerBuilder {
    fn default() -> Self {
        Self::new()
    }
}

/// The core AirPlay receiver server.
pub struct Server {
    config: ServerConfig,
    video_handler: Arc<dyn VideoHandler>,
    audio_handler: Arc<dyn AudioHandler>,
    pairing_identity: Arc<PairingIdentity>,
    bound_port: Option<u16>,
    cancellation: Option<CancellationToken>,
    server_task: Option<tokio::task::JoinHandle<()>>,
}

impl Server {
    pub fn builder() -> ServerBuilder {
        ServerBuilder::new()
    }

    /// Bound listening port.
    pub fn port(&self) -> u16 {
        self.bound_port.unwrap_or(self.config.port)
    }

    /// Generate DNS-SD service metadata and TXT records for mDNS registration.
    pub fn service_info(&self) -> ServiceInfo {
        let port = self.port();
        let mac_colons = format!(
            "{:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
            self.config.hwaddr[0],
            self.config.hwaddr[1],
            self.config.hwaddr[2],
            self.config.hwaddr[3],
            self.config.hwaddr[4],
            self.config.hwaddr[5]
        );
        let mac_compact = format!(
            "{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}",
            self.config.hwaddr[0],
            self.config.hwaddr[1],
            self.config.hwaddr[2],
            self.config.hwaddr[3],
            self.config.hwaddr[4],
            self.config.hwaddr[5]
        );

        let features = self.config.feature_txt();

        let mut airplay_txt = BTreeMap::new();
        airplay_txt.insert("deviceid".into(), mac_colons.clone());
        airplay_txt.insert("features".into(), features.clone());
        airplay_txt.insert("flags".into(), "0x4".into());
        airplay_txt.insert("model".into(), "AppleTV3,2".into());
        airplay_txt.insert("srcvers".into(), "220.68".into());
        airplay_txt.insert("vv".into(), "2".into());

        let mut raop_txt = BTreeMap::new();
        raop_txt.insert("ch".into(), "2".into());
        // PCM, ALAC, and AAC-ELD. Do not invite AAC-LC streams we cannot decode.
        raop_txt.insert("cn".into(), "0,1,3".into());
        raop_txt.insert("da".into(), "true".into());
        raop_txt.insert("et".into(), "0,3,5".into());
        raop_txt.insert("ft".into(), features);
        raop_txt.insert("am".into(), "AppleTV3,2".into());
        raop_txt.insert("md".into(), "0,1,2".into());
        raop_txt.insert("rhd".into(), "5.6.0.0".into());
        raop_txt.insert("pw".into(), "false".into());
        raop_txt.insert("sf".into(), "0x4".into());
        raop_txt.insert("sr".into(), "44100".into());
        raop_txt.insert("ss".into(), "16".into());
        raop_txt.insert("sv".into(), "false".into());
        raop_txt.insert("tp".into(), "UDP".into());
        raop_txt.insert("txtvers".into(), "1".into());
        raop_txt.insert("vs".into(), "220.68".into());
        raop_txt.insert("vn".into(), "65537".into());
        raop_txt.insert("vv".into(), "2".into());

        ServiceInfo {
            airplay_name: self.config.name.clone(),
            raop_name: format!("{}@{}", mac_compact, self.config.name),
            port,
            airplay_txt,
            raop_txt,
        }
    }

    /// Start the RTSP server listener without running built-in discovery.
    pub async fn start_without_discovery(&mut self) -> Result<()> {
        let bind_port = if self.config.use_legacy_ports {
            7000
        } else {
            self.config.port
        };

        let listener = TcpListener::bind(SocketAddr::new(IpAddr::from([0, 0, 0, 0]), bind_port))
            .await
            .map_err(Error::Io)?;

        let local_port = listener.local_addr().map_err(Error::Io)?.port();
        self.bound_port = Some(local_port);

        let cancellation = CancellationToken::new();
        self.cancellation = Some(cancellation.clone());

        let config = self.config.clone();
        let video_handler = self.video_handler.clone();
        let audio_handler = self.audio_handler.clone();
        let pairing_identity = self.pairing_identity.clone();

        let task = tokio::spawn(async move {
            run_rtsp_server(
                listener,
                config,
                video_handler,
                audio_handler,
                pairing_identity,
                cancellation,
            )
            .await;
        });

        self.server_task = Some(task);
        info!("UxPlay AirPlay protocol listener started on port {local_port}");
        Ok(())
    }

    /// Stop the server listener and tear down all active sessions.
    pub async fn stop(&mut self) {
        if let Some(cancel) = self.cancellation.take() {
            cancel.cancel();
        }
        if let Some(task) = self.server_task.take() {
            let _ = task.await;
        }
        info!("AirPlay server stopped");
    }
}
