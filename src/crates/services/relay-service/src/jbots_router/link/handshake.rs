//! The bundled EasyTier WebSocket transport sends a `PeerManagerHeader`
//! followed by `peer_rpc.HandshakeRequest` in its first binary message. Read
//! only the two admission fields; the node still receives the original frame
//! and validates the full EasyTier handshake. Do not scan arbitrary payloads.
const HEADER_LEN: usize = 16;
const HANDSHAKE_TYPE: u8 = 2;
const MAX_HANDSHAKE: usize = 8192;

pub(super) fn credentials(frame: &[u8]) -> Option<(&str, &str)> {
    let (header, mut body) = frame.split_at_checked(HEADER_LEN)?;
    let len = u32::from_le_bytes(header[12..16].try_into().ok()?) as usize;
    if header[8] != HANDSHAKE_TYPE || header[9] != 0 || len != body.len() || len > MAX_HANDSHAKE {
        return None;
    }
    let mut network = None;
    let mut ticket = None;
    while !body.is_empty() {
        let key = u32::try_from(varint(&mut body)?).ok()?;
        match (key >> 3, key & 7) {
            (0, _) => return None,
            (5, 2) if network.is_none() => network = Some(text(&mut body, 64)?),
            (1001, 2) if ticket.is_none() => ticket = Some(text(&mut body, 2048)?),
            (5 | 1001, _) => return None,
            (_, 0) => {
                varint(&mut body)?;
            }
            (_, 1) => {
                take(&mut body, 8)?;
            }
            (_, 2) => {
                let len = usize::try_from(varint(&mut body)?).ok()?;
                take(&mut body, len)?;
            }
            (_, 5) => {
                take(&mut body, 4)?;
            }
            _ => return None,
        }
    }
    Some((network?, ticket?))
}

fn text<'a>(body: &mut &'a [u8], max: usize) -> Option<&'a str> {
    let len = usize::try_from(varint(body)?).ok()?;
    if !(1..=max).contains(&len) {
        return None;
    }
    std::str::from_utf8(take(body, len)?).ok()
}

fn take<'a>(body: &mut &'a [u8], len: usize) -> Option<&'a [u8]> {
    let (field, rest) = body.split_at_checked(len)?;
    *body = rest;
    Some(field)
}

fn varint(body: &mut &[u8]) -> Option<u64> {
    let mut value = 0;
    for shift in (0..64).step_by(7) {
        let byte = *take(body, 1)?.first()?;
        if shift == 63 && byte > 1 {
            return None;
        }
        value |= u64::from(byte & 127) << shift;
        if byte < 128 {
            return Some(value);
        }
    }
    None
}
