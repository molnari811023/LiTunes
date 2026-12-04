# 13 — Device Restart (`com.apple.mobile.diagnostics_relay`)

> **Date:** 2026-12-04  
> **Test:** Restarting the iPhone via iMazing's *Restart* menu (`09:00:49`)  
> **Test Device:** `iPhone16,2`, iOS `27.2.1` (`24B156`)

---

## 1. Exact Captured Protocol (Only 2 Plist Messages!)

```text
1. AMDeviceSecureStartService("com.apple.mobile.diagnostics_relay")
2. → {'Request': 'Restart', 'WaitForDisconnect': False}
3. ← {'Status': 'Success'}
4. → {'Request': 'Goodbye'}
5. ← {'Status': 'Success'}
```

*(The same service also supports `'Shutdown'`, `'Sleep'`, and `'IORegistry'` / `'MobileGestalt'` battery and hardware diagnostics queries!)*

---

## 2. Linux Implementation (`libimobiledevice`)

Single built-in command:
```bash
idevicediagnostics restart     # Restart
idevicediagnostics shutdown    # Shut down
idevicediagnostics sleep       # Sleep mode
idevicediagnostics ioregentry AppleSmartBattery   # Battery cycle count / health
```
