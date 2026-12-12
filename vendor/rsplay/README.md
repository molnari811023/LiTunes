# Rsplay

`rsplay` is a pure Rust AirPlay screen-mirroring and audio receiver protocol library. It handles the RTSP session, FairPlay handshake, media decryption, RTP audio transport, mirror-stream parsing, and AirPlay clock synchronization while leaving discovery and playback to the application.


# Credits

Even though `rsplay` is a pure Rust library, it has code references from 

https://github.com/FDH2/UxPlay <br>
https://github.com/antimof/UxPlay <br>
https://github.com/rcarmo/RPiPlay which is a fork of https://github.com/FD-/RPiPlay which is a fork of https://github.com/KqSMea8/AirplayServer


# Differences between shairplay-rust and rsplay

You might have come across with [shairplay-rust](https://github.com/metaneutrons/shairplay-rust)

There is only one major difference between the two projects:

Rsplay has **Zero Proprietary Keys**

* **shairplay-rust**: Uses Apple's leaked 2048-bit AirPort Express private key
  (`airport.key`) to handle legacy AirPlay 1 authentication. Distributing or embedding this
  proprietary key introduces serious DMCA, licensing, and app-store compliance risks (e.g.,
  Flathub, Microsoft Store, macOS notarization, Apple App Store).

  We utilize Apple's FairPlay SAP (`fp-setup` M1/M2) handshake (modeled after UxPlay) with feature
  bitmask `0x527FFEE6` (disabling bit 27 legacy pairing). This forces Apple devices to use
  standard FairPlay key exchange, making `rsplay` 100% legal for public
  redistribution.

While we could fork `shairplay-rust` and remove the use of `airport.key`, we decided not to do so and maintain a different AirPlay implementation.

This library was mainly built to be used in [iDescriptor](https://github.com/iDescriptor/iDescriptor), however it can be used in any Rust project.

You will need to implement the audio and video callback traits, then build and start the server. 

TODO: add usage example
