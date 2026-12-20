# Maintainer: István Molnár <molnaristvan81@proton.me>
# Note: build from the repository root (makepkg -Cf --clean).

pkgname=litunes
pkgver=0.3.0
pkgrel=1
pkgdesc="Linux iOS device manager (TUI + CLI) over USB/Wi-Fi and iCloud"
arch=('x86_64')
url="https://github.com/molnari811023/LiTunes"
license=('GPL-3.0-or-later')
depends=(
  'gcc-libs'
  'glibc'
  'fuse3'
  'ffmpeg'
  'xdg-utils'
)
makedepends=(
  'cargo'
  'git'
)
optdepends=(
  'usbmuxd: shared USB iOS daemon (built-in pure-Rust rusbmux direct USB fallback works without it)'
  'gstreamer: default AirPlay Screen Mirroring player (gst-launch-1.0)'
  'gst-libav: H.264/AAC decoding for AirPlay Screen Mirroring'
  'gst-plugins-good: video/audio sinks for AirPlay Screen Mirroring'
  'avahi: optional system mDNS advertisement for AirPlay (pure-Rust mdns-sd fallback is built-in)'
  'gphoto2: optional Camera Roll (/DCIM) PTP delete fallback'
)
install=litunes.install
provides=('litunes-tui')
conflicts=('litunes-git' 'litunes-bin')
options=('!lto')

build() {
  cd "${startdir}"
  export CARGO_TARGET_DIR="${srcdir}/target"
  cargo build --workspace --release --locked
}

check() {
  cd "${startdir}"
  export CARGO_TARGET_DIR="${srcdir}/target"
  cargo test --workspace --locked
}

package() {
  cd "${startdir}"

  install -Dm755 "${srcdir}/target/release/litunes-tui" "${pkgdir}/usr/bin/litunes-tui"
  install -Dm755 "${srcdir}/target/release/litunes" "${pkgdir}/usr/bin/litunes"

  install -Dm644 README.md "${pkgdir}/usr/share/doc/${pkgname}/README.md"
  install -Dm644 feature_list.md "${pkgdir}/usr/share/doc/${pkgname}/feature_list.md"
  install -Dm644 CHANGELOG.md "${pkgdir}/usr/share/doc/${pkgname}/CHANGELOG.md"
  install -Dm644 docs/CLI.md "${pkgdir}/usr/share/doc/${pkgname}/CLI.md"
  install -Dm644 LICENSE "${pkgdir}/usr/share/licenses/${pkgname}/LICENSE"
  install -Dm644 THIRD_PARTY_LICENSES.txt "${pkgdir}/usr/share/licenses/${pkgname}/THIRD_PARTY_LICENSES.txt"
}
