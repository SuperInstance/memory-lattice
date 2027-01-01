//! Transport frame convention `MLFRAM1`.
//!
//! This is a byte convention for carrying one canonical store image. It is
//! not a network stack, a gossip protocol, or a `bare-lattice` dependency.
//! `bare-lattice` stays mapped-not-depended: every published version needs
//! rustc 1.79 or newer, and this crate's MSRV is 1.70.
//!
//! ```text
//! "MLFRAM1" | payload_len u32 | payload bytes | sha256(payload)[32]
//! ```
//!
//! The payload is the store's canonical `MLAT` encoding. The digest is
//! `receipt_ledger::payload_sha256` over those payload bytes only.

use receipt_ledger::{payload_sha256, Digest};

/// Frame magic.
pub const FRAME_MAGIC: &[u8; 7] = b"MLFRAM1";

/// Why a frame was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameError {
    /// The magic bytes did not match.
    BadMagic,
    /// The input ended before the declared payload and digest.
    ShortInput,
    /// Bytes remained after the declared frame.
    TrailingBytes,
    /// The payload digest did not match the trailer.
    DigestMismatch,
    /// `payload_len` does not fit the platform `usize`.
    LenOverflow,
}

impl core::fmt::Display for FrameError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            FrameError::BadMagic => f.write_str("bad frame magic"),
            FrameError::ShortInput => f.write_str("frame input too short"),
            FrameError::TrailingBytes => f.write_str("trailing bytes after the frame"),
            FrameError::DigestMismatch => f.write_str("frame payload digest mismatch"),
            FrameError::LenOverflow => f.write_str("frame payload length overflow"),
        }
    }
}

impl std::error::Error for FrameError {}

/// Wrap canonical store bytes in an `MLFRAM1` frame.
pub fn encode_frame(payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(7 + 4 + payload.len() + 32);
    out.extend_from_slice(FRAME_MAGIC);
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    out.extend_from_slice(payload);
    out.extend_from_slice(&payload_sha256(payload));
    out
}

/// Open an `MLFRAM1` frame and return the payload bytes.
///
/// Refuses bad magic, truncation, trailing bytes, and a digest mismatch.
pub fn decode_frame(bytes: &[u8]) -> Result<&[u8], FrameError> {
    if bytes.len() < 7 + 4 + 32 {
        return Err(FrameError::ShortInput);
    }
    if &bytes[..7] != FRAME_MAGIC {
        return Err(FrameError::BadMagic);
    }
    let mut len_bytes = [0u8; 4];
    len_bytes.copy_from_slice(&bytes[7..11]);
    let payload_len = u32::from_be_bytes(len_bytes) as usize;
    let payload_end = 11usize
        .checked_add(payload_len)
        .ok_or(FrameError::LenOverflow)?;
    let frame_end = payload_end.checked_add(32).ok_or(FrameError::LenOverflow)?;
    if bytes.len() < frame_end {
        return Err(FrameError::ShortInput);
    }
    if bytes.len() > frame_end {
        return Err(FrameError::TrailingBytes);
    }
    let payload = &bytes[11..payload_end];
    let mut claimed = [0u8; 32];
    claimed.copy_from_slice(&bytes[payload_end..frame_end]);
    let actual: Digest = payload_sha256(payload);
    if claimed != actual {
        return Err(FrameError::DigestMismatch);
    }
    Ok(payload)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_round_trip_and_tamper_refused() {
        let payload = b"MLAT-canonical-bytes";
        let frame = encode_frame(payload);
        assert_eq!(decode_frame(&frame).unwrap(), payload);
        let mut flipped = frame.clone();
        flipped[12] ^= 0x01;
        assert_eq!(decode_frame(&flipped), Err(FrameError::DigestMismatch));
    }
}
