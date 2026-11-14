// SPDX-License-Identifier: AGPL-3.0-only
// SPDX-FileCopyrightText: 2026 SoulInfernoDE
//! Minimal RustDesk wire format: hbb_common `BytesCodec` framing plus the few
//! protobuf messages the probe needs. Hand-written to avoid a protoc build
//! dependency; field numbers follow `protos/rendezvous.proto`.

use std::io::{Read, Write};

use crate::{Error, Result};

/// Upper bound for frames we accept from a server during probing.
const MAX_FRAME: usize = 64 * 1024;

// RendezvousMessage oneof field numbers.
pub const RM_PUNCH_HOLE_REQUEST: u32 = 8;
pub const RM_PUNCH_HOLE_RESPONSE: u32 = 11;
pub const RM_TEST_NAT_REQUEST: u32 = 20;
pub const RM_TEST_NAT_RESPONSE: u32 = 21;

pub fn write_frame(w: &mut impl Write, data: &[u8]) -> Result<()> {
    let n = data.len();
    let mut head = Vec::with_capacity(4);
    if n <= 0x3F {
        head.push((n << 2) as u8);
    } else if n <= 0x3FFF {
        head.extend_from_slice(&(((n << 2) as u16) | 1).to_le_bytes());
    } else if n <= 0x3F_FFFF {
        let h = ((n << 2) as u32) | 2;
        head.extend_from_slice(&h.to_le_bytes()[..3]);
    } else {
        return Err(Error::Protocol("frame too large".into()));
    }
    w.write_all(&head)?;
    w.write_all(data)?;
    w.flush()?;
    Ok(())
}

pub fn read_frame(r: &mut impl Read) -> Result<Vec<u8>> {
    let mut first = [0u8; 1];
    r.read_exact(&mut first)?;
    let head_len = ((first[0] & 0x3) + 1) as usize;
    let mut head = [0u8; 4];
    head[0] = first[0];
    if head_len > 1 {
        r.read_exact(&mut head[1..head_len])?;
    }
    let n = (u32::from_le_bytes(head) >> 2) as usize;
    if n > MAX_FRAME {
        return Err(Error::Protocol(format!("frame of {n} bytes too large")));
    }
    let mut buf = vec![0u8; n];
    r.read_exact(&mut buf)?;
    Ok(buf)
}

// --- protobuf encoding ---------------------------------------------------

fn put_varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push((v as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

pub fn put_len_field(out: &mut Vec<u8>, field: u32, data: &[u8]) {
    put_varint(out, ((field as u64) << 3) | 2);
    put_varint(out, data.len() as u64);
    out.extend_from_slice(data);
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn put_varint_field(out: &mut Vec<u8>, field: u32, v: u64) {
    if v == 0 {
        return; // proto3 default, omitted on the wire
    }
    put_varint(out, (field as u64) << 3);
    put_varint(out, v);
}

/// Wraps an encoded sub-message into a `RendezvousMessage`.
pub fn rendezvous_message(field: u32, inner: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(inner.len() + 4);
    put_len_field(&mut out, field, inner);
    out
}

// --- protobuf decoding ---------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum FieldValue<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
    Fixed64(u64),
    Fixed32(u32),
}

fn get_varint(buf: &[u8], pos: &mut usize) -> Result<u64> {
    let mut v = 0u64;
    for shift in (0..64).step_by(7) {
        let b = *buf
            .get(*pos)
            .ok_or_else(|| Error::Protocol("truncated varint".into()))?;
        *pos += 1;
        v |= ((b & 0x7F) as u64) << shift;
        if b & 0x80 == 0 {
            return Ok(v);
        }
    }
    Err(Error::Protocol("varint too long".into()))
}

/// Parses all top-level fields of a protobuf message.
pub fn parse_fields(buf: &[u8]) -> Result<Vec<(u32, FieldValue<'_>)>> {
    let mut pos = 0;
    let mut fields = Vec::new();
    let take = |pos: &mut usize, n: usize| -> Result<&[u8]> {
        let end = pos
            .checked_add(n)
            .filter(|e| *e <= buf.len())
            .ok_or_else(|| Error::Protocol("truncated field".into()))?;
        let s = &buf[*pos..end];
        *pos = end;
        Ok(s)
    };
    while pos < buf.len() {
        let tag = get_varint(buf, &mut pos)?;
        let field = (tag >> 3) as u32;
        let value = match tag & 7 {
            0 => FieldValue::Varint(get_varint(buf, &mut pos)?),
            1 => FieldValue::Fixed64(u64::from_le_bytes(take(&mut pos, 8)?.try_into().unwrap())),
            2 => {
                let n = get_varint(buf, &mut pos)? as usize;
                FieldValue::Bytes(take(&mut pos, n)?)
            }
            5 => FieldValue::Fixed32(u32::from_le_bytes(take(&mut pos, 4)?.try_into().unwrap())),
            t => return Err(Error::Protocol(format!("unsupported wire type {t}"))),
        };
        fields.push((field, value));
    }
    Ok(fields)
}

pub fn get_varint_of(fields: &[(u32, FieldValue<'_>)], field: u32) -> u64 {
    fields
        .iter()
        .rev()
        .find_map(|(f, v)| match (f, v) {
            (f, FieldValue::Varint(x)) if *f == field => Some(*x),
            _ => None,
        })
        .unwrap_or(0)
}

pub fn get_bytes_of<'a>(fields: &[(u32, FieldValue<'a>)], field: u32) -> Option<&'a [u8]> {
    fields.iter().rev().find_map(|(f, v)| match v {
        FieldValue::Bytes(b) if *f == field => Some(*b),
        _ => None,
    })
}

pub fn get_all_strings_of(fields: &[(u32, FieldValue<'_>)], field: u32) -> Vec<String> {
    fields
        .iter()
        .filter_map(|(f, v)| match v {
            FieldValue::Bytes(b) if *f == field => Some(String::from_utf8_lossy(b).into_owned()),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_roundtrip() {
        for n in [0usize, 1, 0x3F, 0x40, 0x3FFF, 0x4000] {
            let data = vec![7u8; n];
            let mut buf = Vec::new();
            write_frame(&mut buf, &data).unwrap();
            let mut r = &buf[..];
            if n <= MAX_FRAME {
                assert_eq!(read_frame(&mut r).unwrap(), data);
            }
        }
    }

    #[test]
    fn header_matches_upstream() {
        // Upstream encodes 0x3F bytes as a single header byte 0xFC.
        let mut buf = Vec::new();
        write_frame(&mut buf, &[0u8; 0x3F]).unwrap();
        assert_eq!(buf[0], 0xFC);
        assert_eq!(buf.len(), 0x40);
        let mut buf = Vec::new();
        write_frame(&mut buf, &[0u8; 0x40]).unwrap();
        assert_eq!(&buf[..2], &[0x01, 0x01]);
    }

    #[test]
    fn proto_roundtrip() {
        let mut inner = Vec::new();
        put_len_field(&mut inner, 1, b"abc");
        put_varint_field(&mut inner, 3, 3);
        let msg = rendezvous_message(RM_PUNCH_HOLE_RESPONSE, &inner);
        let top = parse_fields(&msg).unwrap();
        let body = get_bytes_of(&top, RM_PUNCH_HOLE_RESPONSE).unwrap();
        let f = parse_fields(body).unwrap();
        assert_eq!(get_bytes_of(&f, 1).unwrap(), b"abc");
        assert_eq!(get_varint_of(&f, 3), 3);
        assert_eq!(get_varint_of(&f, 9), 0);
    }
}
