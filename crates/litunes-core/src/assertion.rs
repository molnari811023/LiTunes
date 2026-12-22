//! Wi-Fi keep-awake power assertion via `com.apple.mobile.assertion_agent`.
//!
//! Holds an active `AMDPowerAssertionTypeWirelessSync` assertion and automatically
//! renews it every 10 minutes (well inside the 1200s assertion timeout) so long
//! Wi-Fi backups and Wi-Fi media syncs do not drop with `early eof` on screen lock.

use anyhow::{Context, Result};
use idevice::{IdeviceService, provider::IdeviceProvider, services::lockdown::LockdownClient};

/// Guard that keeps `AMDPowerAssertionTypeWirelessSync` alive until dropped.
pub struct WirelessSyncAssertion {
    renew_task: tokio::task::JoinHandle<()>,
}

impl Drop for WirelessSyncAssertion {
    fn drop(&mut self) {
        self.renew_task.abort();
    }
}

fn build_wireless_sync_assertion_frame(name: &str, detail: &str) -> Result<Vec<u8>> {
    let mut req = plist::Dictionary::new();
    req.insert(
        "CommandKey".into(),
        plist::Value::String("CommandCreateAssertion".into()),
    );
    req.insert(
        "AssertionTypeKey".into(),
        plist::Value::String("AMDPowerAssertionTypeWirelessSync".into()),
    );
    req.insert("AssertionNameKey".into(), plist::Value::String(name.into()));
    req.insert("AssertionTimeoutKey".into(), plist::Value::Real(1200.0));
    req.insert(
        "AssertionDetailKey".into(),
        plist::Value::String(detail.into()),
    );

    let mut xml_buf = Vec::new();
    plist::to_writer_xml(&mut xml_buf, &plist::Value::Dictionary(req))
        .context("serializing CommandCreateAssertion plist")?;
    let mut frame = Vec::with_capacity(4 + xml_buf.len());
    frame.extend_from_slice(&(xml_buf.len() as u32).to_be_bytes());
    frame.extend_from_slice(&xml_buf);
    Ok(frame)
}

async fn send_wireless_sync_assertion_once(dev: &mut idevice::Idevice, frame: &[u8]) -> Result<()> {
    dev.send_raw(frame)
        .await
        .context("sending CommandCreateAssertion")?;
    let _ = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        if let Ok(hdr) = dev.read_raw(4).await
            && hdr.len() == 4
        {
            let len = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as usize;
            if len > 0 && len < 64 * 1024 {
                let _ = dev.read_raw(len).await;
            }
        }
    })
    .await;
    Ok(())
}

/// Acquire a `com.apple.mobile.assertion_agent` wireless-sync keep-awake assertion.
///
/// The returned guard renews the assertion every 600s and releases it on drop.
pub async fn acquire_wireless_sync_assertion(
    provider: &dyn IdeviceProvider,
    name: &str,
    detail: &str,
) -> Result<WirelessSyncAssertion> {
    let mut lc = LockdownClient::connect(provider)
        .await
        .context("connecting lockdownd for assertion_agent")?;
    let pairing = provider
        .get_pairing_file()
        .await
        .context("reading pairing file for assertion_agent")?;
    lc.start_session(&pairing)
        .await
        .context("starting lockdown session for assertion_agent")?;
    let (port, ssl) = lc
        .start_service("com.apple.mobile.assertion_agent")
        .await
        .context("starting com.apple.mobile.assertion_agent")?;

    let mut dev = provider
        .connect(port)
        .await
        .context("connecting to com.apple.mobile.assertion_agent")?;
    if ssl {
        dev.start_session(&pairing, false)
            .await
            .context("starting TLS session for assertion_agent")?;
    }

    let frame = build_wireless_sync_assertion_frame(name, detail)?;
    send_wireless_sync_assertion_once(&mut dev, &frame).await?;

    let renew_task = tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(600));
        interval.tick().await;
        loop {
            interval.tick().await;
            if send_wireless_sync_assertion_once(&mut dev, &frame)
                .await
                .is_err()
            {
                break;
            }
        }
    });
    Ok(WirelessSyncAssertion { renew_task })
}
