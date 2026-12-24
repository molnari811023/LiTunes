# Maintainer: István Molnár <molnaristvan81@proton.me>
# Note: build from the repository root (makepkg -Cf --clean).

pkgname=litunes
pkgver=0.3.3
pkgrel=1
pkgdesc="Linux iOS device manager (TUI + CLI) over USB/Wi-Fi and iCloud"
arch=('x86_64')
url="https://github.com/molnari811023/LiTunes"
license=('GPL-3.0-or-later')
depends=(
  'gcc-libs'
  'glibc'
  'usbmuxd'
  'fuse3'
  'ffmpeg'
  'xdg-utils'
  'gstreamer'
  'gst-libav'
  'gst-plugins-base'
  'gst-plugins-good'
  'gst-plugins-bad-libs'
  'avahi'
  'icloud-rs-bin'
)
optdepends=(
  'litunes-gui-bin: Desktop GUI frontend (Tauri v2 + React)'
)
makedepends=(
  'cargo'
  'git'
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

  install -dm755 \
    "${pkgdir}/usr/share/bash-completion/completions" \
    "${pkgdir}/usr/share/zsh/site-functions" \
    "${pkgdir}/usr/share/fish/vendor_completions.d"
  "${srcdir}/target/release/litunes" completions bash > "${pkgdir}/usr/share/bash-completion/completions/litunes"
  "${srcdir}/target/release/litunes" completions zsh  > "${pkgdir}/usr/share/zsh/site-functions/_litunes"
  "${srcdir}/target/release/litunes" completions fish > "${pkgdir}/usr/share/fish/vendor_completions.d/litunes.fish"

  install -Dm644 README.md "${pkgdir}/usr/share/doc/${pkgname}/README.md"
  install -Dm644 feature_list.md "${pkgdir}/usr/share/doc/${pkgname}/feature_list.md"
  install -Dm644 CHANGELOG.md "${pkgdir}/usr/share/doc/${pkgname}/CHANGELOG.md"
  install -Dm644 docs/CLI.md "${pkgdir}/usr/share/doc/${pkgname}/CLI.md"
  install -Dm644 LICENSE "${pkgdir}/usr/share/licenses/${pkgname}/LICENSE"
  install -Dm644 THIRD_PARTY_LICENSES.txt "${pkgdir}/usr/share/licenses/${pkgname}/THIRD_PARTY_LICENSES.txt"
}
