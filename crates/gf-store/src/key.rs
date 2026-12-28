//! Keys as bytes. The encoding is fixed: changing it loses what is stored.
//! Keys sort as their parts do, and no part runs into the next.

/// A key of a collection: its parts, broadest first.
pub trait Key: Sized {
    fn write(&self, w: &mut KeyWriter);
    fn read(r: &mut KeyReader<'_>) -> Result<Self, KeyError>;
}

/// The bytes are not the key that was expected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("not a key of this collection")]
pub struct KeyError;

/// Builds a key, or the first parts of one to list by.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeyWriter(Vec<u8>);

impl KeyWriter {
    pub fn new() -> Self {
        Self::default()
    }

    /// UTF-8, `00` written as `00 FF`, ended by `00 00`.
    pub fn text(&mut self, text: &str) -> &mut Self {
        for &byte in text.as_bytes() {
            self.0.push(byte);
            if byte == 0 {
                self.0.push(0xff);
            }
        }
        self.0.extend([0, 0]);
        self
    }

    /// Eight bytes, big-endian.
    pub fn u64(&mut self, number: u64) -> &mut Self {
        self.0.extend(number.to_be_bytes());
        self
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

/// Takes the parts of a key apart, in the order they were written.
#[derive(Debug)]
pub struct KeyReader<'a>(&'a [u8]);

impl<'a> KeyReader<'a> {
    pub(crate) fn new(bytes: &'a [u8]) -> Self {
        Self(bytes)
    }

    pub fn text(&mut self) -> Result<String, KeyError> {
        let mut text = Vec::new();
        loop {
            match self.0 {
                [0, 0, rest @ ..] => {
                    self.0 = rest;
                    return String::from_utf8(text).map_err(|_| KeyError);
                }
                [0, 0xff, rest @ ..] => {
                    text.push(0);
                    self.0 = rest;
                }
                [0, ..] | [] => return Err(KeyError),
                [byte, rest @ ..] => {
                    text.push(*byte);
                    self.0 = rest;
                }
            }
        }
    }

    pub fn u64(&mut self) -> Result<u64, KeyError> {
        let (number, rest) = self.0.split_first_chunk().ok_or(KeyError)?;
        self.0 = rest;
        Ok(u64::from_be_bytes(*number))
    }

    pub(crate) fn finished(&self) -> bool {
        self.0.is_empty()
    }
}
