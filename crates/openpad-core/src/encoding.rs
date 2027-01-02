//! Turning bytes into text and back.
//!
//! Detection follows the order that is right most often: a byte order mark is
//! decisive, valid UTF-8 is almost never anything else, and only then is it
//! worth guessing among the older encodings.

use std::{borrow::Cow, collections::HashMap, fmt, str::FromStr};

use encoding_rs::{EncoderResult, Encoding as WebEncoding};
use serde::{Deserialize, Serialize};

use crate::codepages as cp;

/// A text encoding, including whether files carry a byte order mark.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(try_from = "String", into = "String")]
pub enum Encoding {
    #[default]
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    Web(&'static WebEncoding),
    Table(&'static Table),
}

/// A single-byte encoding defined by what its upper half means.
pub struct Table {
    name: &'static str,
    label: &'static str,
    upper: &'static str,
}

impl PartialEq for Table {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
    }
}

impl Eq for Table {}

impl std::hash::Hash for Table {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.name.hash(state);
    }
}

macro_rules! tables {
    ($($ident:ident = $name:literal, $label:literal, $upper:expr;)*) => {
        $(static $ident: Table = Table { name: $name, label: $label, upper: $upper };)*
        static TABLES: &[&Table] = &[$(&$ident),*];
    };
}

tables! {
    LATIN1 = "ISO-8859-1", "Western European (ISO Latin 1)", cp::ISO_8859_1;
    LATIN3 = "ISO-8859-3", "South European (ISO Latin 3)", cp::ISO_8859_3;
    LATIN5 = "ISO-8859-9", "Turkish (ISO Latin 5)", cp::ISO_8859_9;
    CP437 = "CP437", "Latin US (DOS)", cp::CP437;
    CP720 = "CP720", "Arabic (DOS)", cp::CP720;
    CP737 = "CP737", "Greek (DOS)", cp::CP737;
    CP775 = "CP775", "Baltic (DOS)", cp::CP775;
    CP850 = "CP850", "Western European (DOS)", cp::CP850;
    CP852 = "CP852", "Central European (DOS)", cp::CP852;
    CP855 = "CP855", "Cyrillic (DOS 855)", cp::CP855;
    CP857 = "CP857", "Turkish (DOS)", cp::CP857;
    CP858 = "CP858", "Western European with € (DOS)", cp::CP858;
    CP860 = "CP860", "Portuguese (DOS)", cp::CP860;
    CP861 = "CP861", "Icelandic (DOS)", cp::CP861;
    CP862 = "CP862", "Hebrew (DOS)", cp::CP862;
    CP863 = "CP863", "French Canadian (DOS)", cp::CP863;
    CP865 = "CP865", "Nordic (DOS)", cp::CP865;
    CP869 = "CP869", "Greek (DOS 869)", cp::CP869;
}

/// Encodings as they are offered to people: grouped by where they are used.
pub fn groups() -> Vec<(&'static str, Vec<Encoding>)> {
    use encoding_rs as web;
    let w = Encoding::Web;
    let t = Encoding::Table;
    vec![
        (
            "Unicode",
            vec![
                Encoding::Utf8,
                Encoding::Utf8Bom,
                Encoding::Utf16Le,
                Encoding::Utf16Be,
            ],
        ),
        (
            "Western European",
            vec![
                w(web::WINDOWS_1252),
                t(&LATIN1),
                w(web::ISO_8859_15),
                w(web::MACINTOSH),
                t(&CP437),
                t(&CP850),
                t(&CP858),
                t(&CP860),
                t(&CP863),
            ],
        ),
        (
            "Central European",
            vec![
                w(web::WINDOWS_1250),
                w(web::ISO_8859_2),
                w(web::ISO_8859_16),
                t(&CP852),
            ],
        ),
        (
            "Cyrillic",
            vec![
                w(web::WINDOWS_1251),
                w(web::KOI8_R),
                w(web::KOI8_U),
                w(web::ISO_8859_5),
                w(web::X_MAC_CYRILLIC),
                w(web::IBM866),
                t(&CP855),
            ],
        ),
        (
            "Japanese",
            vec![w(web::SHIFT_JIS), w(web::EUC_JP), w(web::ISO_2022_JP)],
        ),
        ("Chinese", vec![w(web::GB18030), w(web::GBK), w(web::BIG5)]),
        ("Korean", vec![w(web::EUC_KR)]),
        (
            "Greek",
            vec![
                w(web::WINDOWS_1253),
                w(web::ISO_8859_7),
                t(&CP737),
                t(&CP869),
            ],
        ),
        (
            "Turkish",
            vec![w(web::WINDOWS_1254), t(&LATIN5), t(&LATIN3), t(&CP857)],
        ),
        (
            "Baltic and Nordic",
            vec![
                w(web::WINDOWS_1257),
                w(web::ISO_8859_4),
                w(web::ISO_8859_10),
                w(web::ISO_8859_13),
                w(web::ISO_8859_14),
                t(&CP775),
                t(&CP861),
                t(&CP865),
            ],
        ),
        (
            "Hebrew",
            vec![w(web::WINDOWS_1255), w(web::ISO_8859_8), t(&CP862)],
        ),
        (
            "Arabic",
            vec![w(web::WINDOWS_1256), w(web::ISO_8859_6), t(&CP720)],
        ),
        ("Thai", vec![w(web::WINDOWS_874)]),
        ("Vietnamese", vec![w(web::WINDOWS_1258)]),
    ]
}

/// The result of reading a file.
#[derive(Debug)]
pub struct Decoded {
    pub text: String,
    pub encoding: Encoding,
    /// Some bytes meant nothing in this encoding and became U+FFFD. Saving
    /// would lose them.
    pub lossy: bool,
}

/// The result of preparing text for saving.
#[derive(Debug)]
pub struct Encoded {
    pub bytes: Vec<u8>,
    /// Characters the encoding cannot represent, with their offsets. They were
    /// written as `?`.
    pub unmappable: Vec<(usize, char)>,
}

impl Encoding {
    /// The short name shown in the status bar.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Utf8 => "UTF-8",
            Self::Utf8Bom => "UTF-8 with BOM",
            Self::Utf16Le => "UTF-16 LE",
            Self::Utf16Be => "UTF-16 BE",
            Self::Web(encoding) => encoding.name(),
            Self::Table(table) => table.name,
        }
    }

    /// A description for menus.
    pub fn label(&self) -> &'static str {
        use encoding_rs as web;
        match self {
            Self::Table(table) => table.label,
            Self::Web(encoding) => {
                let labels: [(&WebEncoding, &str); 28] = [
                    (web::WINDOWS_1252, "Western European (Windows)"),
                    (web::ISO_8859_15, "Western European (ISO Latin 9)"),
                    (web::MACINTOSH, "Western European (Mac Roman)"),
                    (web::WINDOWS_1250, "Central European (Windows)"),
                    (web::ISO_8859_2, "Central European (ISO Latin 2)"),
                    (web::ISO_8859_16, "Romanian (ISO Latin 10)"),
                    (web::WINDOWS_1251, "Cyrillic (Windows)"),
                    (web::KOI8_R, "Cyrillic (KOI8-R)"),
                    (web::KOI8_U, "Cyrillic (KOI8-U)"),
                    (web::ISO_8859_5, "Cyrillic (ISO)"),
                    (web::X_MAC_CYRILLIC, "Cyrillic (Mac)"),
                    (web::IBM866, "Cyrillic (DOS 866)"),
                    (web::SHIFT_JIS, "Japanese (Shift JIS)"),
                    (web::EUC_JP, "Japanese (EUC)"),
                    (web::ISO_2022_JP, "Japanese (ISO 2022-JP)"),
                    (web::GB18030, "Chinese (GB 18030)"),
                    (web::GBK, "Simplified Chinese (GBK)"),
                    (web::BIG5, "Traditional Chinese (Big5)"),
                    (web::EUC_KR, "Korean (Windows)"),
                    (web::WINDOWS_1253, "Greek (Windows)"),
                    (web::ISO_8859_7, "Greek (ISO)"),
                    (web::WINDOWS_1254, "Turkish (Windows)"),
                    (web::WINDOWS_1257, "Baltic (Windows)"),
                    (web::ISO_8859_4, "Baltic (ISO Latin 4)"),
                    (web::ISO_8859_10, "Nordic (ISO Latin 6)"),
                    (web::ISO_8859_13, "Baltic (ISO Latin 7)"),
                    (web::ISO_8859_14, "Celtic (ISO Latin 8)"),
                    (web::WINDOWS_1255, "Hebrew (Windows)"),
                ];
                let more: [(&WebEncoding, &str); 5] = [
                    (web::ISO_8859_8, "Hebrew (ISO)"),
                    (web::WINDOWS_1256, "Arabic (Windows)"),
                    (web::ISO_8859_6, "Arabic (ISO)"),
                    (web::WINDOWS_874, "Thai (Windows)"),
                    (web::WINDOWS_1258, "Vietnamese (Windows)"),
                ];
                labels
                    .iter()
                    .chain(more.iter())
                    .find(|(candidate, _)| candidate == encoding)
                    .map_or(encoding.name(), |(_, label)| label)
            }
            _ => self.name(),
        }
    }

    pub fn is_unicode(&self) -> bool {
        matches!(
            self,
            Self::Utf8 | Self::Utf8Bom | Self::Utf16Le | Self::Utf16Be
        )
    }

    /// Works out the encoding of a file and decodes it.
    pub fn detect(bytes: &[u8]) -> Decoded {
        if let Some(rest) = bytes.strip_prefix(b"\xEF\xBB\xBF") {
            return Self::Utf8Bom.decode_body(rest);
        }
        if let Some(rest) = bytes.strip_prefix(b"\xFF\xFE") {
            return Self::Utf16Le.decode_body(rest);
        }
        if let Some(rest) = bytes.strip_prefix(b"\xFE\xFF") {
            return Self::Utf16Be.decode_body(rest);
        }
        if let Some(encoding) = guess_utf16(bytes) {
            return encoding.decode_body(bytes);
        }
        if let Ok(text) = std::str::from_utf8(bytes) {
            return Decoded {
                text: text.to_owned(),
                encoding: Self::Utf8,
                lossy: false,
            };
        }
        if looks_binary(bytes) {
            // Latin 1 maps every byte to a character and back, so even a
            // binary file survives being opened and saved.
            return Self::Table(&LATIN1).decode_body(bytes);
        }
        let mut detector = chardetng::EncodingDetector::new(chardetng::Iso2022JpDetection::Allow);
        // Enough to be sure of; the detector is not fast.
        let sample = &bytes[..bytes.len().min(1 << 20)];
        detector.feed(sample, sample.len() == bytes.len());
        let guess = detector.guess(None, chardetng::Utf8Detection::Deny);
        let decoded = Self::Web(guess).decode_body(bytes);
        if decoded.lossy {
            let fallback = Self::Web(encoding_rs::WINDOWS_1252).decode_body(bytes);
            if !fallback.lossy {
                return fallback;
            }
        }
        decoded
    }

    /// Decodes as this encoding, whatever the bytes look like. A byte order
    /// mark that matches is dropped.
    pub fn decode(&self, bytes: &[u8]) -> Decoded {
        let mark: &[u8] = match self {
            Self::Utf8 | Self::Utf8Bom => b"\xEF\xBB\xBF",
            Self::Utf16Le => b"\xFF\xFE",
            Self::Utf16Be => b"\xFE\xFF",
            _ => b"",
        };
        self.decode_body(bytes.strip_prefix(mark).unwrap_or(bytes))
    }

    fn decode_body(&self, bytes: &[u8]) -> Decoded {
        let (text, lossy) = match self {
            Self::Utf8 | Self::Utf8Bom => match String::from_utf8_lossy(bytes) {
                Cow::Borrowed(text) => (text.to_owned(), false),
                Cow::Owned(text) => (text, true),
            },
            Self::Utf16Le => decode_utf16(bytes, u16::from_le_bytes),
            Self::Utf16Be => decode_utf16(bytes, u16::from_be_bytes),
            Self::Web(encoding) => {
                let (text, lossy) = encoding.decode_without_bom_handling(bytes);
                (text.into_owned(), lossy)
            }
            Self::Table(table) => {
                let upper: Vec<char> = table.upper.chars().collect();
                let mut lossy = false;
                let text = bytes
                    .iter()
                    .map(|&byte| match byte {
                        0..=0x7F => byte as char,
                        _ => {
                            let c = upper[byte as usize - 0x80];
                            lossy |= c == char::REPLACEMENT_CHARACTER;
                            c
                        }
                    })
                    .collect();
                (text, lossy)
            }
        };
        Decoded {
            text,
            encoding: *self,
            lossy,
        }
    }

    /// Encodes for writing to disk, byte order mark included.
    pub fn encode(&self, text: &str) -> Encoded {
        let mut unmappable = Vec::new();
        let bytes = match self {
            Self::Utf8 => text.as_bytes().to_vec(),
            Self::Utf8Bom => [b"\xEF\xBB\xBF", text.as_bytes()].concat(),
            Self::Utf16Le => b"\xFF\xFE"
                .iter()
                .copied()
                .chain(text.encode_utf16().flat_map(u16::to_le_bytes))
                .collect(),
            Self::Utf16Be => b"\xFE\xFF"
                .iter()
                .copied()
                .chain(text.encode_utf16().flat_map(u16::to_be_bytes))
                .collect(),
            Self::Web(encoding) => encode_web(encoding, text, &mut unmappable),
            Self::Table(table) => {
                let reverse: HashMap<char, u8> = table
                    .upper
                    .chars()
                    .zip(0x80u8..=0xFF)
                    .filter(|(c, _)| *c != char::REPLACEMENT_CHARACTER)
                    .collect();
                text.char_indices()
                    .map(|(offset, c)| {
                        if c.is_ascii() {
                            return c as u8;
                        }
                        reverse.get(&c).copied().unwrap_or_else(|| {
                            unmappable.push((offset, c));
                            b'?'
                        })
                    })
                    .collect()
            }
        };
        Encoded { bytes, unmappable }
    }
}

fn encode_web(
    encoding: &'static WebEncoding,
    text: &str,
    unmappable: &mut Vec<(usize, char)>,
) -> Vec<u8> {
    let mut encoder = encoding.new_encoder();
    let mut bytes = Vec::with_capacity(text.len() + 16);
    let mut position = 0;
    loop {
        bytes.reserve(text.len() - position + 16);
        let (result, read) = encoder.encode_from_utf8_to_vec_without_replacement(
            &text[position..],
            &mut bytes,
            true,
        );
        position += read;
        match result {
            EncoderResult::InputEmpty => return bytes,
            EncoderResult::OutputFull => {}
            EncoderResult::Unmappable(c) => {
                unmappable.push((position - c.len_utf8(), c));
                bytes.push(b'?');
            }
        }
    }
}

fn decode_utf16(bytes: &[u8], unit: fn([u8; 2]) -> u16) -> (String, bool) {
    let mut lossy = bytes.len() % 2 == 1;
    let units = bytes.as_chunks::<2>().0.iter().map(|pair| unit(*pair));
    let text = char::decode_utf16(units)
        .map(|c| {
            c.unwrap_or_else(|_| {
                lossy = true;
                char::REPLACEMENT_CHARACTER
            })
        })
        .collect();
    (text, lossy)
}

/// UTF-16 without a byte order mark gives itself away: in most text every other
/// byte is zero.
fn guess_utf16(bytes: &[u8]) -> Option<Encoding> {
    let sample = &bytes[..bytes.len().min(4096) & !1];
    if sample.len() < 4 {
        return None;
    }
    let zeros = |offset: usize| {
        sample
            .iter()
            .skip(offset)
            .step_by(2)
            .filter(|&&byte| byte == 0)
            .count()
    };
    let (even, odd) = (zeros(0), zeros(1));
    let half = sample.len() / 2;
    let encoding = match () {
        _ if odd * 10 >= half * 4 && even * 20 <= half => Encoding::Utf16Le,
        _ if even * 10 >= half * 4 && odd * 20 <= half => Encoding::Utf16Be,
        _ => return None,
    };
    let decoded = encoding.decode_body(sample);
    let printable = decoded
        .text
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\r' | '\t'))
        .count();
    (printable * 10 >= decoded.text.chars().count() * 9).then_some(encoding)
}

/// Whether a file is probably not text at all.
pub fn looks_binary(bytes: &[u8]) -> bool {
    if bytes.starts_with(b"\xFF\xFE") || bytes.starts_with(b"\xFE\xFF") {
        return false;
    }
    let sample = &bytes[..bytes.len().min(8192)];
    memchr::memchr(0, sample).is_some() && guess_utf16(bytes).is_none()
}

impl fmt::Debug for Encoding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl fmt::Display for Encoding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[derive(Debug)]
pub struct UnknownEncoding(String);

impl fmt::Display for UnknownEncoding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "unknown text encoding “{}”", self.0)
    }
}

impl std::error::Error for UnknownEncoding {}

impl FromStr for Encoding {
    type Err = UnknownEncoding;

    fn from_str(name: &str) -> Result<Self, Self::Err> {
        for encoding in [Self::Utf8, Self::Utf8Bom, Self::Utf16Le, Self::Utf16Be] {
            if encoding.name().eq_ignore_ascii_case(name) {
                return Ok(encoding);
            }
        }
        if let Some(table) = TABLES
            .iter()
            .find(|table| table.name.eq_ignore_ascii_case(name))
        {
            return Ok(Self::Table(table));
        }
        match WebEncoding::for_label(name.as_bytes()) {
            Some(encoding) if encoding == encoding_rs::UTF_8 => Ok(Self::Utf8),
            Some(encoding) if encoding == encoding_rs::UTF_16LE => Ok(Self::Utf16Le),
            Some(encoding) if encoding == encoding_rs::UTF_16BE => Ok(Self::Utf16Be),
            Some(encoding) => Ok(Self::Web(encoding)),
            None => Err(UnknownEncoding(name.to_owned())),
        }
    }
}

impl TryFrom<String> for Encoding {
    type Error = UnknownEncoding;

    fn try_from(name: String) -> Result<Self, Self::Error> {
        name.parse()
    }
}

impl From<Encoding> for String {
    fn from(encoding: Encoding) -> Self {
        encoding.name().to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all() -> Vec<Encoding> {
        groups().into_iter().flat_map(|(_, list)| list).collect()
    }

    #[test]
    fn every_offered_encoding_has_a_distinct_name_that_parses_back() {
        let mut names = std::collections::HashSet::new();
        for encoding in all() {
            assert!(names.insert(encoding.name()), "{encoding} offered twice");
            assert_eq!(encoding.name().parse::<Encoding>().unwrap(), encoding);
            assert!(!encoding.label().is_empty());
        }
        assert_eq!(names.len(), all().len());
    }

    #[test]
    fn every_encoding_round_trips_what_it_can_represent() {
        for encoding in all() {
            let sample = match encoding.name() {
                "Shift_JIS" | "EUC-JP" | "ISO-2022-JP" => "日本語 kana かな",
                "gb18030" | "GBK" => "简体中文 test",
                "Big5" => "繁體中文 test",
                "EUC-KR" => "한국어 test",
                "windows-1251" | "KOI8-R" | "KOI8-U" | "ISO-8859-5" | "IBM866"
                | "x-mac-cyrillic" | "CP855" => "Привет, мир",
                "windows-1253" | "ISO-8859-7" | "CP737" | "CP869" => "Γειά σου",
                "windows-1255" | "ISO-8859-8" | "CP862" => "שלום",
                "windows-1256" | "ISO-8859-6" | "CP720" => "مرحبا",
                "windows-874" => "สวัสดี",
                name if name.starts_with("UTF") => "é 😀 漢字\r\n",
                _ => "plain ascii\r\n\ttext",
            };
            let encoded = encoding.encode(sample);
            assert!(encoded.unmappable.is_empty(), "{encoding}: {encoded:?}");
            let decoded = encoding.decode(&encoded.bytes);
            assert_eq!(decoded.text, sample, "{encoding}");
            assert!(!decoded.lossy);
        }
    }

    #[test]
    fn detection_prefers_marks_then_utf8_then_a_guess() {
        let detect = |bytes: &[u8]| {
            let decoded = Encoding::detect(bytes);
            (decoded.encoding.name(), decoded.text)
        };
        assert_eq!(detect(b"").0, "UTF-8");
        assert_eq!(detect(b"plain").0, "UTF-8");
        assert_eq!(detect("é漢".as_bytes()), ("UTF-8", "é漢".into()));
        assert_eq!(detect(b"\xEF\xBB\xBFhi"), ("UTF-8 with BOM", "hi".into()));
        assert_eq!(detect(b"\xFF\xFEh\0i\0"), ("UTF-16 LE", "hi".into()));
        assert_eq!(detect(b"\xFE\xFF\0h\0i"), ("UTF-16 BE", "hi".into()));
        let bare: Vec<u8> = "no mark here\n"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(detect(&bare), ("UTF-16 LE", "no mark here\n".into()));

        let russian = "Съешь же ещё этих мягких французских булок, да выпей чаю";
        let bytes = Encoding::Web(encoding_rs::WINDOWS_1251)
            .encode(russian)
            .bytes;
        assert_eq!(detect(&bytes), ("windows-1251", russian.into()));

        let japanese = "色は匂へど散りぬるを我が世誰ぞ常ならむ。カタカナとひらがな。";
        let bytes = Encoding::Web(encoding_rs::SHIFT_JIS).encode(japanese).bytes;
        assert_eq!(detect(&bytes), ("Shift_JIS", japanese.into()));

        let french = "Le cœur déçu mais l'âme plutôt naïve, Louÿs rêva";
        let bytes = Encoding::Web(encoding_rs::WINDOWS_1252)
            .encode(french)
            .bytes;
        assert_eq!(detect(&bytes), ("windows-1252", french.into()));
    }

    #[test]
    fn any_file_at_all_survives_open_and_save() {
        let mut bytes: Vec<u8> = (0..=255).collect();
        bytes.extend((0..=255).rev());
        let decoded = Encoding::detect(&bytes);
        assert!(!decoded.lossy);
        assert_eq!(decoded.encoding.encode(&decoded.text).bytes, bytes);
        assert!(looks_binary(&bytes));
    }

    #[test]
    fn unmappable_characters_are_reported_where_they_are() {
        for name in ["windows-1252", "ISO-8859-1", "Shift_JIS"] {
            let encoding: Encoding = name.parse().unwrap();
            let encoded = encoding.encode("a😀b");
            assert_eq!(encoded.unmappable, [(1, '😀')], "{name}");
            assert_eq!(encoded.bytes, b"a?b");
        }
    }

    #[test]
    fn dos_box_drawing_comes_through() {
        let cp437: Encoding = "cp437".parse().unwrap();
        assert_eq!(cp437.decode(b"\xC9\xCD\xBB \xE0").text, "╔═╗ α");
    }

    #[test]
    fn forcing_the_wrong_encoding_admits_it() {
        assert!(Encoding::Utf8.decode(b"caf\xE9").lossy);
        assert!(!Encoding::Utf8.decode("café".as_bytes()).lossy);
    }
}
