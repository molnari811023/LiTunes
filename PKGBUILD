# Maintainer: István Molnár <molnaristvan81@proton.me>
# Note: build from the repository root (makepkg -Cf --clean).

pkgname=litunes
pkgver=0.1.0
pkgrel=6
pkgdesc="Linux iOS device manager (TUI + CLI) over USB/usbmuxd and iCloud"
arch=('x86_64')
url="https://github.com/molnari811023/LiTunes"
license=('GPL-3.0-or-later')
depends=(
  'usbmuxd'
  'libimobiledevice'
  'libirecovery'
  'ifuse'
  'ffmpeg'
  'imagemagick'
  'xdg-utils'
  'python'
  'python-pyicloud>=2026.12.0'
)
makedepends=(
  'rust'
  'pkgconf'
)
optdepends=(
  'avahi: mDNS advertisement for AirPlay Screen Mirroring (fallback built-in)'
  'mpv: Recommended low-latency player for AirPlay Screen Mirroring'
  'gphoto2: Camera Roll (/DCIM) fallback import'
  'idevicerestore: iOS IPSW firmware update and clean restore (AUR)'
  'ideviceinstaller: Companion CLI for .ipa management (AUR)'
  'ipatool-bin: App Store search and .ipa download (AUR)'
)
install=litunes.install
provides=('litunes' 'litunes-tui')
conflicts=('litunes-git')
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

  install -d "${pkgdir}/usr/share/litunes/scripts"
  install -Dm755 scripts/litunes_*.py "${pkgdir}/usr/share/litunes/scripts/"

  install -Dm644 README.md "${pkgdir}/usr/share/doc/${pkgname}/README.md"
  install -Dm644 feature_list.md "${pkgdir}/usr/share/doc/${pkgname}/feature_list.md"
  install -Dm644 CHANGELOG.md "${pkgdir}/usr/share/doc/${pkgname}/CHANGELOG.md"
  install -Dm644 docs/CLI.md "${pkgdir}/usr/share/doc/${pkgname}/CLI.md"
  install -Dm644 LICENSE "${pkgdir}/usr/share/licenses/${pkgname}/LICENSE"
  install -Dm644 THIRD_PARTY_LICENSES.txt "${pkgdir}/usr/share/licenses/${pkgname}/THIRD_PARTY_LICENSES.txt"
}
