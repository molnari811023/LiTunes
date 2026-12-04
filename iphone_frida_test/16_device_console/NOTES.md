# 16 — Device Console (*Show Device Console* — `com.apple.syslog_relay`)

> **Date:** 2026-12-04  
> **Test:** iMazing *Advanced → Show Device Console* (open, Save, Clear, Pause, Command Prompt)  
> **Test Device:** `iPhone16,2`, iOS `27.2.1` (`24B156`)

---

## 1. Exact Captured Protocol — 100% Unidirectional `com.apple.syslog_relay` Stream

When *Show Device Console* opens, iMazing starts a single service:

```text
[09:36:39.891] AMDeviceSecureStartService("com.apple.syslog_relay")  -> ret=0
```

Afterward, it **sends no commands at all** to the phone — the iPhone continuously streams `0x00` (NULL)-delimited ASCII syslog lines in real time via 128-byte reads:
```text
Dec  4 10:36:39 <DEVICE_NAME> wifid(CoreWiFi)[...] <Notice>: ...
```

### What Do the Console Buttons Do?
- **Save / Clear / Pause:** 100% **PC-side UI operations** (`com.apple.syslog_relay` is a unidirectional read-only stream; during *Clear* and *Save*, zero bytes were sent to the phone; *Pause* simply pauses scrolling/reading, and closing the window just closes the socket).
- **Open in Command Prompt:** launches iMazing's own `iMazing-CLI.exe` command-line tool (on Linux, `rustunes` + `idevice*` CLI replaces this).

---

## 2. Linux Implementation (`libimobiledevice`)

Single built-in command — connects to the exact same `com.apple.syslog_relay` service:

```bash
idevicesyslog                    # Live system log (real-time)
idevicesyslog -p wifid           # Filter by specific process
idevicesyslog -m "error"         # Filter by text
idevicesyslog > device.log       # Save to file
```

*(In a GTK3 GUI, a simple `subprocess.Popen(["idevicesyslog"], stdout=PIPE)` background thread + `TextView` / `Pause` / `Clear` / `Save` / filter entry achieves the exact same thing in ~50 lines of Python!)*
