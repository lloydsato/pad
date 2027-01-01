//! Encoding, decoding and hashing.

use base64::{
    Engine, alphabet,
    engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig, general_purpose::STANDARD},
};
use serde::{Deserialize, Serialize};
use sha2::Digest as _;
use unicode_normalization::UnicodeNormalization;

use super::data;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Convert {
    Base64Encode,
    Base64Decode,
    UrlEncode,
    UrlDecode,
    HexEncode,
    HexDecode,
    HtmlEncode,
    HtmlDecode,
    /// Makes text safe to put between the quotes of a JSON string.
    JsonEscape,
    JsonUnescape,
    JsonFormat,
    JsonMinify,
    XmlFormat,
    XmlMinify,
    /// Accented letters as one character, as nearly everything expects.
    UnicodeCompose,
    /// Accented letters as a letter and an accent, as in macOS file names.
    UnicodeDecompose,
}

/// Converts text, or explains why it cannot be. `indent` is one level of
/// indentation for the ones that format.
pub fn convert(text: &str, how: Convert, indent: &str) -> Result<String, String> {
    match how {
        Convert::Base64Encode => Ok(STANDARD.encode(text)),
        Convert::Base64Decode => base64_decode(text),
        Convert::UrlEncode => Ok(url_encode(text)),
        Convert::UrlDecode => url_decode(text),
        Convert::HexEncode => Ok(hex(text.as_bytes())),
        Convert::HexDecode => hex_decode(text),
        Convert::HtmlEncode => Ok(html_encode(text)),
        Convert::HtmlDecode => Ok(html_decode(text)),
        Convert::JsonEscape => {
            let quoted = serde_json::to_string(text).map_err(|error| error.to_string())?;
            Ok(quoted[1..quoted.len() - 1].to_owned())
        }
        Convert::JsonUnescape => {
            // Real line breaks are not allowed in a JSON string, but pasting
            // one into the selection is no reason to refuse.
            let text = text.replace('\n', "\\n").replace('\r', "\\r");
            serde_json::from_str(&format!("\"{text}\""))
                .map_err(|_| "This is not escaped JSON text".to_owned())
        }
        Convert::JsonFormat => data::format_json(text, indent),
        Convert::JsonMinify => data::minify_json(text),
        Convert::XmlFormat => data::format_xml(text, indent),
        Convert::XmlMinify => data::minify_xml(text),
        Convert::UnicodeCompose => Ok(text.nfc().collect()),
        Convert::UnicodeDecompose => Ok(text.nfd().collect()),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Digest {
    Md5,
    Sha1,
    Sha256,
    Sha512,
}

impl Digest {
    pub const ALL: [Self; 4] = [Self::Md5, Self::Sha1, Self::Sha256, Self::Sha512];

    pub fn name(self) -> &'static str {
        match self {
            Self::Md5 => "MD5",
            Self::Sha1 => "SHA-1",
            Self::Sha256 => "SHA-256",
            Self::Sha512 => "SHA-512",
        }
    }
}

pub fn digest(bytes: &[u8], digest: Digest) -> String {
    match digest {
        Digest::Md5 => hex(&md5::Md5::digest(bytes)),
        Digest::Sha1 => hex(&sha1::Sha1::digest(bytes)),
        Digest::Sha256 => hex(&sha2::Sha256::digest(bytes)),
        Digest::Sha512 => hex(&sha2::Sha512::digest(bytes)),
    }
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    bytes
        .iter()
        .flat_map(|byte| [DIGITS[(byte >> 4) as usize], DIGITS[(byte & 15) as usize]])
        .map(char::from)
        .collect()
}

fn not_text<E>(_: E) -> String {
    "The result is not text".to_owned()
}

fn base64_decode(text: &str) -> Result<String, String> {
    let url_safe = text.contains(['-', '_']);
    let engine = GeneralPurpose::new(
        if url_safe {
            &alphabet::URL_SAFE
        } else {
            &alphabet::STANDARD
        },
        GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
    );
    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    let bytes = engine
        .decode(compact)
        .map_err(|_| "This is not Base64".to_owned())?;
    String::from_utf8(bytes).map_err(not_text)
}

fn url_encode(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                result.push(byte as char);
            }
            _ => result.push_str(&format!("%{byte:02X}")),
        }
    }
    result
}

fn url_decode(text: &str) -> Result<String, String> {
    let bytes = text.as_bytes();
    let mut result = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let pair = (bytes[at] == b'%')
            .then(|| text.get(at + 1..at + 3))
            .flatten()
            .and_then(|pair| u8::from_str_radix(pair, 16).ok());
        match pair {
            Some(byte) => {
                result.push(byte);
                at += 3;
            }
            None => {
                result.push(if bytes[at] == b'+' { b' ' } else { bytes[at] });
                at += 1;
            }
        }
    }
    String::from_utf8(result).map_err(not_text)
}

fn hex_decode(text: &str) -> Result<String, String> {
    let text = text.replace("0x", "").replace("\\x", "");
    let digits: Vec<u8> = text
        .bytes()
        .filter(|byte| !byte.is_ascii_whitespace() && !matches!(byte, b':' | b',' | b'-'))
        .collect();
    let value = |digit: u8| (digit as char).to_digit(16).map(|value| value as u8);
    if !digits.len().is_multiple_of(2) {
        return Err("This is not hexadecimal: a digit is missing".to_owned());
    }
    let bytes = digits
        .as_chunks::<2>()
        .0
        .iter()
        .map(|[high, low]| Some(value(*high)? << 4 | value(*low)?))
        .collect::<Option<Vec<u8>>>()
        .ok_or("This is not hexadecimal")?;
    String::from_utf8(bytes).map_err(not_text)
}

fn html_encode(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => result.push_str("&amp;"),
            '<' => result.push_str("&lt;"),
            '>' => result.push_str("&gt;"),
            '"' => result.push_str("&quot;"),
            '\'' => result.push_str("&#39;"),
            _ => result.push(c),
        }
    }
    result
}

/// The named characters people actually write. Anything unknown is left alone.
const ENTITIES: &[(&str, char)] = &[
    ("amp", '&'),
    ("lt", '<'),
    ("gt", '>'),
    ("quot", '"'),
    ("apos", '\''),
    ("nbsp", '\u{a0}'),
    ("iexcl", '¡'),
    ("cent", '¢'),
    ("pound", '£'),
    ("curren", '¤'),
    ("yen", '¥'),
    ("brvbar", '¦'),
    ("sect", '§'),
    ("uml", '¨'),
    ("copy", '©'),
    ("ordf", 'ª'),
    ("laquo", '«'),
    ("not", '¬'),
    ("shy", '\u{ad}'),
    ("reg", '®'),
    ("macr", '¯'),
    ("deg", '°'),
    ("plusmn", '±'),
    ("sup2", '²'),
    ("sup3", '³'),
    ("acute", '´'),
    ("micro", 'µ'),
    ("para", '¶'),
    ("middot", '·'),
    ("cedil", '¸'),
    ("sup1", '¹'),
    ("ordm", 'º'),
    ("raquo", '»'),
    ("frac14", '¼'),
    ("frac12", '½'),
    ("frac34", '¾'),
    ("iquest", '¿'),
    ("Agrave", 'À'),
    ("Aacute", 'Á'),
    ("Acirc", 'Â'),
    ("Atilde", 'Ã'),
    ("Auml", 'Ä'),
    ("Aring", 'Å'),
    ("AElig", 'Æ'),
    ("Ccedil", 'Ç'),
    ("Egrave", 'È'),
    ("Eacute", 'É'),
    ("Ecirc", 'Ê'),
    ("Euml", 'Ë'),
    ("Igrave", 'Ì'),
    ("Iacute", 'Í'),
    ("Icirc", 'Î'),
    ("Iuml", 'Ï'),
    ("ETH", 'Ð'),
    ("Ntilde", 'Ñ'),
    ("Ograve", 'Ò'),
    ("Oacute", 'Ó'),
    ("Ocirc", 'Ô'),
    ("Otilde", 'Õ'),
    ("Ouml", 'Ö'),
    ("times", '×'),
    ("Oslash", 'Ø'),
    ("Ugrave", 'Ù'),
    ("Uacute", 'Ú'),
    ("Ucirc", 'Û'),
    ("Uuml", 'Ü'),
    ("Yacute", 'Ý'),
    ("THORN", 'Þ'),
    ("szlig", 'ß'),
    ("agrave", 'à'),
    ("aacute", 'á'),
    ("acirc", 'â'),
    ("atilde", 'ã'),
    ("auml", 'ä'),
    ("aring", 'å'),
    ("aelig", 'æ'),
    ("ccedil", 'ç'),
    ("egrave", 'è'),
    ("eacute", 'é'),
    ("ecirc", 'ê'),
    ("euml", 'ë'),
    ("igrave", 'ì'),
    ("iacute", 'í'),
    ("icirc", 'î'),
    ("iuml", 'ï'),
    ("eth", 'ð'),
    ("ntilde", 'ñ'),
    ("ograve", 'ò'),
    ("oacute", 'ó'),
    ("ocirc", 'ô'),
    ("otilde", 'õ'),
    ("ouml", 'ö'),
    ("divide", '÷'),
    ("oslash", 'ø'),
    ("ugrave", 'ù'),
    ("uacute", 'ú'),
    ("ucirc", 'û'),
    ("uuml", 'ü'),
    ("yacute", 'ý'),
    ("thorn", 'þ'),
    ("yuml", 'ÿ'),
    ("OElig", 'Œ'),
    ("oelig", 'œ'),
    ("Scaron", 'Š'),
    ("scaron", 'š'),
    ("Yuml", 'Ÿ'),
    ("fnof", 'ƒ'),
    ("circ", 'ˆ'),
    ("tilde", '˜'),
    ("ensp", '\u{2002}'),
    ("emsp", '\u{2003}'),
    ("thinsp", '\u{2009}'),
    ("zwnj", '\u{200c}'),
    ("zwj", '\u{200d}'),
    ("ndash", '–'),
    ("mdash", '—'),
    ("lsquo", '‘'),
    ("rsquo", '’'),
    ("sbquo", '‚'),
    ("ldquo", '“'),
    ("rdquo", '”'),
    ("bdquo", '„'),
    ("dagger", '†'),
    ("Dagger", '‡'),
    ("bull", '•'),
    ("hellip", '…'),
    ("permil", '‰'),
    ("prime", '′'),
    ("Prime", '″'),
    ("lsaquo", '‹'),
    ("rsaquo", '›'),
    ("euro", '€'),
    ("trade", '™'),
    ("larr", '←'),
    ("uarr", '↑'),
    ("rarr", '→'),
    ("darr", '↓'),
    ("harr", '↔'),
    ("minus", '−'),
    ("infin", '∞'),
    ("asymp", '≈'),
    ("ne", '≠'),
    ("le", '≤'),
    ("ge", '≥'),
    ("check", '✓'),
    ("alpha", 'α'),
    ("beta", 'β'),
    ("gamma", 'γ'),
    ("delta", 'δ'),
    ("Delta", 'Δ'),
    ("lambda", 'λ'),
    ("mu", 'μ'),
    ("pi", 'π'),
    ("sigma", 'σ'),
    ("Omega", 'Ω'),
    ("omega", 'ω'),
];

fn html_decode(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        result.push_str(&rest[..at]);
        rest = &rest[at..];
        let end = rest.bytes().take(12).position(|byte| byte == b';');
        let decoded = end.and_then(|end| {
            let name = &rest[1..end];
            let c = match name.strip_prefix('#') {
                Some(number) => {
                    let code = match number.strip_prefix(['x', 'X']) {
                        Some(digits) => u32::from_str_radix(digits, 16).ok()?,
                        None => number.parse().ok()?,
                    };
                    char::from_u32(code)?
                }
                None => ENTITIES.iter().find(|(known, _)| *known == name)?.1,
            };
            Some((c, end + 1))
        });
        let (c, used) = decoded.unwrap_or(('&', 1));
        result.push(c);
        rest = &rest[used..];
    }
    result.push_str(rest);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(text: &str, how: Convert) -> Result<String, String> {
        convert(text, how, "  ")
    }

    #[test]
    fn everything_that_encodes_also_decodes() {
        let text = "Grüße & <b>\"ok\"</b>\n100% 'x' \\ 😀";
        for (encode, decode) in [
            (Convert::Base64Encode, Convert::Base64Decode),
            (Convert::UrlEncode, Convert::UrlDecode),
            (Convert::HexEncode, Convert::HexDecode),
            (Convert::HtmlEncode, Convert::HtmlDecode),
            (Convert::JsonEscape, Convert::JsonUnescape),
            (Convert::UnicodeDecompose, Convert::UnicodeCompose),
        ] {
            let encoded = run(text, encode).unwrap();
            assert_ne!(encoded, text);
            assert_eq!(run(&encoded, decode).unwrap(), text, "{encode:?}");
        }
    }

    #[test]
    fn decoding_forgives_what_it_can_and_explains_the_rest() {
        assert_eq!(run("aGk", Convert::Base64Decode).unwrap(), "hi");
        assert_eq!(run("aG k=\n", Convert::Base64Decode).unwrap(), "hi");
        assert_eq!(run("Pz8_", Convert::Base64Decode).unwrap(), "???");
        assert!(run("!!!", Convert::Base64Decode).is_err());
        assert_eq!(
            run("/w==", Convert::Base64Decode).unwrap_err(),
            "The result is not text"
        );
        assert_eq!(run("a+b%zz%C3%A9", Convert::UrlDecode).unwrap(), "a b%zzé");
        assert_eq!(run("0x48 0x69", Convert::HexDecode).unwrap(), "Hi");
        assert_eq!(run("48:69", Convert::HexDecode).unwrap(), "Hi");
        assert!(run("4", Convert::HexDecode).is_err());
        assert_eq!(
            run("&copy; &#x41;&#66; &nope; & &mdash;", Convert::HtmlDecode).unwrap(),
            "© AB &nope; & —"
        );
    }

    #[test]
    fn digests_match_the_published_ones() {
        assert_eq!(
            digest(b"abc", Digest::Md5),
            "900150983cd24fb0d6963f7d28e17f72"
        );
        assert_eq!(
            digest(b"abc", Digest::Sha1),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(
            digest(b"abc", Digest::Sha256),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert!(digest(b"abc", Digest::Sha512).starts_with("ddaf35a193617aba"));
    }
}
