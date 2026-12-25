//! Text that is not UTF-8: which encoding a file is in, and the way back.
//!
//! A guess can be wrong, so only encodings that give back every byte are
//! used: whatever was not typed by the user is written as it was read. The
//! `encoding` attribute (the one git-gui and gitk read) settles it.

use encoding_rs::{BIG5, EUC_JP, EUC_KR, Encoding, GBK, SHIFT_JIS, UTF_8, WINDOWS_1252};
use gf_core::{GfError, Result};

/// The encoding of a file's text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextEncoding(&'static Encoding);

impl Default for TextEncoding {
    fn default() -> Self {
        Self(UTF_8)
    }
}

impl TextEncoding {
    pub fn name(self) -> &'static str {
        self.0.name()
    }

    pub fn is_utf8(self) -> bool {
        self.0 == UTF_8
    }

    /// The text of `bytes`, if it can be turned back into them.
    pub fn decode(self, bytes: &[u8]) -> Option<String> {
        if self.is_utf8() {
            return std::str::from_utf8(bytes).ok().map(str::to_owned);
        }
        let text = self
            .0
            .decode_without_bom_handling_and_without_replacement(bytes)?;
        let (back, _, lossy) = self.0.encode(&text);
        (!lossy && *back == *bytes).then(|| text.into_owned())
    }

    /// `text` as it is written to the file. An error names the first
    /// character this encoding does not have.
    pub fn encode(self, text: &str) -> Result<Vec<u8>> {
        if self.is_utf8() {
            return Ok(text.as_bytes().to_vec());
        }
        let (bytes, _, _) = self.0.encode(text);
        if self.decode(&bytes).as_deref() == Some(text) {
            return Ok(bytes.into_owned());
        }
        let missing = text.chars().find(|c| {
            let mut buffer = [0; 4];
            let c: &str = c.encode_utf8(&mut buffer);
            let (bytes, _, _) = self.0.encode(c);
            self.decode(&bytes).as_deref() != Some(c)
        });
        Err(GfError::Other(format!(
            "`{}` does not exist in {}, the encoding of this file",
            missing.unwrap_or('\u{fffd}'),
            self.name()
        )))
    }

    /// The encoding all of `files` are in: the one `declared`, else the one
    /// they look like. `None` when no single one fits them all.
    pub fn of(files: &[&[u8]], declared: Option<&str>) -> Option<Self> {
        let fits = |encoding: Self| files.iter().all(|bytes| encoding.decode(bytes).is_some());
        if let Some(label) = declared {
            return Encoding::for_label(label.as_bytes())
                // One that switches between character sets as it goes cannot
                // be cut into blocks; UTF-16 has no markers to begin with.
                .filter(|encoding| encoding.is_ascii_compatible())
                .map(Self)
                .filter(|encoding| fits(*encoding));
        }
        let utf8 = Self::default();
        if fits(utf8) {
            return Some(utf8);
        }
        let sample = files.concat();
        [EUC_JP, SHIFT_JIS, EUC_KR, GBK, BIG5, WINDOWS_1252]
            .into_iter()
            .map(Self)
            .find(|encoding| encoding.looks_like(&sample) && fits(*encoding))
    }

    /// Whether `bytes` read in this encoding are the characters its
    /// languages use most. Legacy encodings accept each other's bytes, so
    /// decoding without an error says little.
    fn looks_like(self, bytes: &[u8]) -> bool {
        let high = |b: &u8| *b >= 0x80;
        if self.0 == WINDOWS_1252 {
            // Accented letters stand alone between plain ones.
            let runs = bytes.chunk_by(|a, b| high(a) == high(b));
            let runs = runs.filter(|run| high(&run[0]));
            let (single, all) = runs.fold((0, 0), |(single, all), run| {
                (single + usize::from(run.len() == 1), all + 1)
            });
            return single * 10 >= all * 8;
        }
        let Some(text) = self
            .0
            .decode_without_bom_handling_and_without_replacement(bytes)
        else {
            return false;
        };
        let (mut common, mut all) = (0, 0);
        let kana = self.0 == EUC_JP || self.0 == SHIFT_JIS;
        for c in text.chars().filter(|c| !c.is_ascii()) {
            all += 1;
            common += usize::from(if kana {
                matches!(c, '\u{3041}'..='\u{30ff}')
            } else {
                let mut buffer = [0; 4];
                let (code, _, _) = self.0.encode(c.encode_utf8(&mut buffer));
                match *code {
                    // The everyday part of each character set.
                    [a, b] if self.0 == EUC_KR => matches!(a, 0xb0..=0xc8) && b >= 0xa1,
                    [a, b] if self.0 == GBK => matches!(a, 0xb0..=0xd7) && b >= 0xa1,
                    [a, _] => matches!(a, 0xa4..=0xc6),
                    _ => false,
                }
            });
        }
        // Japanese mixes kana with kanji; the others are nearly all common.
        let (tenths, enough) = if kana { (10, 3) } else { (10, 7) };
        all > 0 && common * tenths >= all * enough
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn guess(encoding: &'static Encoding, text: &str) -> Option<&'static str> {
        let bytes = encoding.encode(text).0.into_owned();
        TextEncoding::of(&[&bytes, b"plain\n"], None).map(TextEncoding::name)
    }

    #[test]
    fn legacy_encodings_are_told_apart_by_the_text_they_give() {
        let ko = "// 할인율을 계산한다. 기본값은 10%\r\nlet 이름 = \"가격\";\n";
        let ja = "// 割引率を計算する。デフォルトは10%\nlet x = \"価格です\";\n";
        let zh = "// 计算折扣率。默认值是百分之十\nlet x = \"价格\";\n";
        let tw = "// 計算折扣率。預設值是百分之十\nlet x = \"價格\";\n";
        let fr = "// Calcule la remise après été, déjà payée à Orléans\n";
        assert_eq!(guess(EUC_KR, ko), Some("EUC-KR"));
        assert_eq!(guess(SHIFT_JIS, ja), Some("Shift_JIS"));
        assert_eq!(guess(EUC_JP, ja), Some("EUC-JP"));
        assert_eq!(guess(GBK, zh), Some("GBK"));
        assert_eq!(guess(BIG5, tw), Some("Big5"));
        assert_eq!(guess(WINDOWS_1252, fr), Some("windows-1252"));
        assert_eq!(guess(UTF_8, ko), Some("UTF-8"));
    }

    #[test]
    fn files_in_different_encodings_have_none_in_common() {
        let ko = EUC_KR.encode("할인율을 계산한다").0;
        assert_eq!(
            TextEncoding::of(&[&ko, "할인율을 계산".as_bytes()], None),
            None
        );
        assert_eq!(TextEncoding::of(&[b"\xff\xfe\x80\x81"], None), None);
    }

    #[test]
    fn a_declared_encoding_wins_when_it_fits() {
        let bytes: &[u8] = b"caf\xe9\n";
        let of = |label| TextEncoding::of(&[bytes], Some(label)).map(TextEncoding::name);
        assert_eq!(of("latin1"), Some("windows-1252"));
        assert_eq!(of("iso-8859-2"), Some("ISO-8859-2"));
        assert_eq!(of("utf-8"), None);
        assert_eq!(of("utf-16le"), None);
        assert_eq!(of("iso-2022-jp"), None);
    }

    #[test]
    fn a_character_the_encoding_lacks_is_refused_by_name() {
        let ko = TextEncoding(EUC_KR);
        assert_eq!(ko.encode("가격").expect("bytes"), b"\xb0\xa1\xb0\xdd");
        let error = ko.encode("가격 🎉").expect_err("no emoji").to_string();
        assert!(error.contains('🎉') && error.contains("EUC-KR"), "{error}");
        // It would come back as another character.
        assert!(TextEncoding(SHIFT_JIS).encode("¥").is_err());
    }
}
