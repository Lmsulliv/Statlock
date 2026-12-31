//! Compressed storage for API responses: matches.raw_json and raw_api_responses.body.
//!
//! They make up most of the database (a metadata body is 1.2-1.6 MB) and zlib shrinks
//! them to about a fifth, without losing a byte. No migration is needed: SQLite is dynamically typed, so a compressed body is a BLOB in the same
//! column where an old row holds TEXT, and the stored type says which one it is.
//! Every read goes through `load` and every write through `dump`.

use std::io::{Read, Write};

use flate2::Compression;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use rusqlite::types::ValueRef;

/// First byte of the zlib streams this module writes.
const ZLIB_MAGIC: u8 = 0x78;

#[derive(Debug, thiserror::Error)]
pub enum RawStoreError {
    #[error("the stored body is corrupt: {0}")]
    Corrupt(#[from] std::io::Error),
    #[error("the stored body is not UTF-8: {0}")]
    NotUtf8(#[from] std::string::FromUtf8Error),
    #[error("the stored body has an unexpected column type: {0}")]
    WrongType(rusqlite::types::Type),
}

/// Compress a body for storage as a BLOB. `load(dump(s)) == s`, byte for byte.
pub fn dump(text: &str) -> Vec<u8> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::new(6));
    encoder.write_all(text.as_bytes()).expect("writing to a Vec cannot fail");
    encoder.finish().expect("writing to a Vec cannot fail")
}

/// The text of a stored value, whichever way it was stored. NULL gives None.
/// Read it with `rawstore::load(row.get_ref("raw_json")?)`.
pub fn load(value: ValueRef<'_>) -> Result<Option<String>, RawStoreError> {
    match value {
        ValueRef::Null => Ok(None),
        ValueRef::Text(text) => Ok(Some(String::from_utf8(text.to_vec())?)),
        ValueRef::Blob(blob) if blob.first() == Some(&ZLIB_MAGIC) => {
            let mut text = String::new();
            ZlibDecoder::new(blob).read_to_string(&mut text)?;
            Ok(Some(text))
        }
        ValueRef::Blob(blob) => Ok(Some(String::from_utf8(blob.to_vec())?)),
        other => Err(RawStoreError::WrongType(other.data_type())),
    }
}
