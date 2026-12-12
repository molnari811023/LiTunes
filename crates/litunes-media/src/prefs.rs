//! Library identity: the `iTunesPrefs` / `iTunesPrefs.plist` pair a computer
//! writes to a phone it adopts, plus the parser that reads it back.
//!
//! The phone never reads these files; a computer does. Apple Devices compares
//! the library persistent ID at offset 12 with its own, and when they differ it
//! treats the phone as another library's instead of silently adopting it and
//! replacing its music.
//!
//! Ported from the MIT-licensed `rustunes`
//! (`crates/music-protocol/src/catalogue/{identity,prefs}.rs`). The byte layout
//! is the image Apple Devices writes when it adopts a phone with Music sync
//! off: its default image with `configured`, the two identity components, a
//! copy of the library ID at `0x60`, the user and computer names, and four flag
//! bytes.

use anyhow::{Context, Result, anyhow, ensure};
use plist::{Dictionary, Value};
use std::io::Cursor;

pub const PREFS_BYTES: usize = 1232;
const NAME_BYTES: usize = 64;
const USER_NAME: &str = "litunes";
const MAX_INPUT_BYTES: usize = 1024 * 1024;
/// Where the computer name starts in the image; nothing before it depends on
/// the name.
const HOST_NAME_AT: usize = 0x1c0;

/// Bytes Apple Devices' adoption image holds besides the magic, version,
/// identity and names.
const FLAGS: [(usize, u8); 26] = [
    (0x08, 0x01), // configured
    (0x0b, 0x01),
    (0x23, 0x01),
    (0x30, 0x01),
    (0x35, 0x02),
    (0x4b, 0x01),
    (0x4c, 0x01),
    (0x59, 0x01),
    (0x5b, 0x04),
    (0x68, 0x02),
    (0x7a, 0x01),
    (0x99, 0x02),
    (0x9d, 0x01),
    (0x9e, 0x01),
    (0xa9, 0x01),
    (0xab, 0x01),
    (0xae, 0x01),
    (0xf4, 0xff),
    (0x10f, 0x01),
    (0x117, 0x0f),
    (0x11d, 0x01),
    (0x11f, 0x01),
    (0x124, 0x01),
    (0x125, 0x01),
    (0x126, 0x80),
    (0x06, 0x19), // minor version 25
];

/// The lists Apple Devices' plist carries next to `iPodPrefs`, all empty for
/// a phone with nothing synced.
const ID_LISTS: [&str; 18] = [
    "AudiobookPlaylistIDs",
    "AudiobookTrackIDs",
    "BookTrackIDs",
    "LibraryBookTrackIDs",
    "MoviePlaylistIDs",
    "MovieTrackIDs",
    "MusicAlbumIDs",
    "MusicArtistIDs",
    "MusicGenreIDs",
    "MusicPlaylistIDs",
    "MusicTrackIDs",
    "PodcastChannelIDs",
    "PodcastPlaylistIDs",
    "PodcastTrackIDs",
    "TVShowAlbumIDs",
    "TVShowPlaylistIDs",
    "TVShowSeriesIDs",
    "TVShowTrackIDs",
];

/// The two persisted identity components and their reference-host XOR encoding.
/// Deliberately omits `Debug` to avoid including opaque identities in logs.
pub struct LibraryIdentity {
    catalog_id: u64,
    user_id: u64,
    library_id: String,
}

impl LibraryIdentity {
    pub fn catalog_id(&self) -> u64 {
        self.catalog_id
    }

    pub fn user_id(&self) -> u64 {
        self.user_id
    }

    /// The 16 uppercase hexadecimal characters sessions send as `LibraryID`.
    pub fn library_id(&self) -> &str {
        &self.library_id
    }

    /// Reject conflicting copies, including different components with equal XOR.
    pub fn ensure_matches(&self, other: &Self) -> Result<()> {
        ensure!(
            self.catalog_id == other.catalog_id && self.user_id == other.user_id,
            "copied preferences contain conflicting library identities"
        );
        Ok(())
    }
}

/// Parse a raw 1232-byte `iTunesPrefs` image or a plist dictionary's
/// `iPodPrefs` value. Unsupported, incomplete, unconfigured and zero
/// identities are rejected.
pub fn parse_identity(input: &[u8]) -> Result<LibraryIdentity> {
    ensure!(
        input.len() <= MAX_INPUT_BYTES,
        "copied preferences exceed the 1 MiB input limit"
    );

    let document;
    let raw = if input.starts_with(b"frpd") {
        input
    } else {
        document = Value::from_reader(Cursor::new(input)).map_err(|_| {
            anyhow!("copied preferences are neither raw frpd data nor a valid plist")
        })?;
        document
            .as_dictionary()
            .and_then(|dictionary| dictionary.get("iPodPrefs"))
            .and_then(Value::as_data)
            .context("copied preference plist must contain an iPodPrefs data value")?
    };

    ensure!(
        raw.len() == PREFS_BYTES,
        "raw preferences must contain exactly 1232 bytes"
    );
    ensure!(&raw[..4] == b"frpd", "raw preference magic is invalid");
    ensure!(
        u16::from_le_bytes([raw[4], raw[5]]) == 1 && u16::from_le_bytes([raw[6], raw[7]]) == 25,
        "raw preference version must be 1.25"
    );
    ensure!(raw[8] == 1, "raw preferences must be configured");

    let catalog_id = u64::from_le_bytes(raw[12..20].try_into()?);
    let user_id = u64::from_le_bytes(raw[20..28].try_into()?);
    ensure!(
        catalog_id != 0 && user_id != 0,
        "persisted library identity components must be nonzero"
    );
    let combined_id = catalog_id ^ user_id;
    ensure!(combined_id != 0, "derived library identity must be nonzero");

    Ok(LibraryIdentity {
        catalog_id,
        user_id,
        library_id: format!("{combined_id:016X}"),
    })
}

/// No `Debug`: both files carry the library identity.
pub struct Prefs {
    pub raw: Vec<u8>,
    pub plist: Vec<u8>,
}

impl Prefs {
    /// The identity both files carry, checked as every reader checks it.
    pub fn identity(&self) -> Result<LibraryIdentity> {
        let raw = parse_identity(&self.raw)?;
        raw.ensure_matches(&parse_identity(&self.plist)?)?;
        Ok(raw)
    }
}

/// The pair for a library whose persistent ID is `catalog_id`, on a computer
/// whose persistent user ID is `user_id`, named `host_name`. Their XOR is the
/// `LibraryID` sessions send.
pub fn adoption(catalog_id: u64, user_id: u64, host_name: &str) -> Result<Prefs> {
    ensure!(
        catalog_id != 0 && user_id != 0 && catalog_id ^ user_id != 0,
        "library identity components and their XOR must be nonzero"
    );
    ensure!(
        !host_name.is_empty()
            && host_name.len() < NAME_BYTES
            && host_name.bytes().all(|b| b.is_ascii_graphic() || b == b' '),
        "host name must be 1..=63 printable ASCII characters"
    );
    let mut raw = vec![0; PREFS_BYTES];
    raw[..4].copy_from_slice(b"frpd");
    raw[4] = 0x01;
    for (at, value) in FLAGS {
        raw[at] = value;
    }
    raw[0x0c..0x14].copy_from_slice(&catalog_id.to_le_bytes());
    raw[0x14..0x1c].copy_from_slice(&user_id.to_le_bytes());
    raw[0x60..0x68].copy_from_slice(&catalog_id.to_le_bytes());
    for (at, name) in [
        (0x180, USER_NAME),
        (HOST_NAME_AT, host_name),
        (0x240, USER_NAME),
        (0x280, host_name),
    ] {
        raw[at..at + name.len()].copy_from_slice(name.as_bytes());
    }
    // Apple's writer emits the keys sorted, as CFPropertyList does.
    let mut entries: Vec<(&str, Value)> = ID_LISTS
        .iter()
        .map(|key| (*key, Value::Array(Vec::new())))
        .collect();
    entries.push(("DevicesVersion", "1.6.4".into()));
    entries.push(("iPodPrefs", Value::Data(raw.clone())));
    entries.sort_unstable_by_key(|(key, _)| *key);
    let dictionary: Dictionary = entries
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value))
        .collect();
    let mut plist = Vec::new();
    Value::Dictionary(dictionary).to_writer_xml(&mut plist)?;
    let prefs = Prefs { raw, plist };
    prefs.identity()?;
    Ok(prefs)
}

/// Generate two independent, nonzero 64-bit identity components whose XOR is
/// also nonzero.
pub fn generate_identity() -> (u64, u64) {
    loop {
        let catalog_id = random_nonzero_u64();
        let user_id = random_nonzero_u64();
        if catalog_id ^ user_id != 0 {
            return (catalog_id, user_id);
        }
    }
}

fn random_nonzero_u64() -> u64 {
    let uuid = uuid::Uuid::new_v4();
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&uuid.as_bytes()[..8]);
    let value = u64::from_le_bytes(bytes);
    if value == 0 { 1 } else { value }
}

// `Context` is imported at the top for `parse_identity`.

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pair_parses_to_the_given_identity() {
        let prefs = adoption(0x0123_4567_89AB_CDEF, 0x1111_2222_3333_4444, "litunes").unwrap();
        assert_eq!(prefs.identity().unwrap().library_id(), "10326745BA9889AB");
        assert_eq!(prefs.raw.len(), PREFS_BYTES);
    }

    #[test]
    fn the_raw_image_is_apples_adoption_image_with_these_values() {
        let prefs = adoption(0x1122_3344_5566_7788, 0x99AA_BBCC_DDEE_FF01, "host").unwrap();
        let raw = &prefs.raw;
        assert_eq!(
            &raw[..0x20],
            [
                0x66, 0x72, 0x70, 0x64, 0x01, 0x00, 0x19, 0x00, 0x01, 0x00, 0x00, 0x01, 0x88, 0x77,
                0x66, 0x55, 0x44, 0x33, 0x22, 0x11, 0x01, 0xff, 0xee, 0xdd, 0xcc, 0xbb, 0xaa, 0x99,
                0x00, 0x00, 0x00, 0x00
            ]
        );
        assert_eq!(&raw[0x60..0x68], &raw[0x0c..0x14]);
        assert_eq!(&raw[0x180..0x188], b"litunes\0");
        assert_eq!(&raw[0x1c0..0x1c5], b"host\0");
        assert_eq!(&raw[0x240..0x248], b"litunes\0");
        assert_eq!(&raw[0x280..0x285], b"host\0");
    }

    #[test]
    fn the_plist_has_apples_keys_in_order() {
        let prefs = adoption(1, 2, "litunes").unwrap();
        let text = String::from_utf8(prefs.plist.clone()).unwrap();
        assert!(text.starts_with("<?xml"));
        let value = Value::from_reader_xml(prefs.plist.as_slice()).unwrap();
        let dictionary = value.as_dictionary().unwrap();
        let keys: Vec<_> = dictionary.keys().map(String::as_str).collect();
        let mut sorted = keys.clone();
        sorted.sort_unstable();
        assert_eq!(keys, sorted);
        assert_eq!(keys.len(), 20);
        assert_eq!(dictionary["DevicesVersion"].as_string(), Some("1.6.4"));
        assert_eq!(
            dictionary["iPodPrefs"].as_data(),
            Some(prefs.raw.as_slice())
        );
    }

    #[test]
    fn refuses_zero_identities_and_unprintable_names() {
        assert!(adoption(0, 1, "x").is_err());
        assert!(adoption(1, 0, "x").is_err());
        assert!(adoption(7, 7, "x").is_err());
        assert!(adoption(1, 2, "").is_err());
        assert!(adoption(1, 2, "tab\there").is_err());
        assert!(adoption(1, 2, "é").is_err());
        assert!(adoption(1, 2, &"x".repeat(64)).is_err());
        assert!(adoption(1, 2, &"x".repeat(63)).is_ok());
    }

    #[test]
    fn generated_identities_are_nonzero_and_parse_back() {
        for _ in 0..32 {
            let (catalog_id, user_id) = generate_identity();
            let prefs = adoption(catalog_id, user_id, "litunes").unwrap();
            let identity = prefs.identity().unwrap();
            assert_eq!(identity.catalog_id(), catalog_id);
            assert_eq!(identity.user_id(), user_id);
            assert_ne!(identity.library_id(), "0000000000000000");
        }
    }

    #[test]
    fn rejects_conflicting_copies_even_when_xor_matches() {
        let first = parse_identity(&adoption(1, 2, "x").unwrap().raw).unwrap();
        let different = parse_identity(&adoption(4, 8, "x").unwrap().plist).unwrap();
        assert!(first.ensure_matches(&different).is_err());
        let collision = parse_identity(&adoption(4, 7, "x").unwrap().raw).unwrap();
        assert_eq!(first.library_id(), collision.library_id());
        assert!(first.ensure_matches(&collision).is_err());
    }
}
