//! Four-byte big-endian length followed by actual generated Protobuf Frame.
//! Scope/identity are validated by typed peers, before method dispatch.
use crate::{Frame, MAX_FRAME_BYTES, MAX_SAFE_ID};
use anyhow::{bail, ensure, Result};
use prost::{
    encoding::{decode_key, decode_varint, WireType},
    Message,
};
use std::io::{Read, Write};

/// Envelope structure is intentionally strict even though protobuf normally
/// merges repeated singular fields. No duplicate IDs or oneof arms, no extra
/// envelope tags. Inner generated data messages retain protobuf compatibility.
fn check_envelope(bytes: &[u8]) -> Result<()> {
    let mut outer = bytes;
    let (direction, wire) = decode_key(&mut outer)?;
    ensure!(
        (1..=5).contains(&direction) && wire == WireType::LengthDelimited,
        "Invalid RPC direction"
    );
    let n = usize::try_from(decode_varint(&mut outer)?)?;
    ensure!(n == outer.len(), "Ambiguous RPC direction");
    let mut body = outer;
    let mut id_seen = false;
    let mut payload_seen = false;
    while !body.is_empty() {
        let (tag, wire) = decode_key(&mut body)?;
        if tag == 1 {
            ensure!(
                !id_seen && wire == WireType::Varint,
                "Invalid duplicate request ID"
            );
            let id = decode_varint(&mut body)?;
            ensure!((1..=MAX_SAFE_ID).contains(&id), "Invalid RPC request ID");
            id_seen = true;
        } else {
            ensure!(
                tag >= 2 && !payload_seen && wire == WireType::LengthDelimited,
                "Ambiguous RPC operation"
            );
            let len = usize::try_from(decode_varint(&mut body)?)?;
            ensure!(len <= body.len(), "Truncated RPC operation");
            body = &body[len..];
            payload_seen = true;
        }
    }
    ensure!(id_seen && payload_seen, "Incomplete RPC envelope");
    Ok(())
}
pub fn read_frame(reader: &mut impl Read) -> Result<Option<Frame>> {
    let mut header = [0u8; 4];
    loop {
        match reader.read(&mut header[..1]) {
            Ok(0) => return Ok(None),
            Ok(1) => break,
            Ok(_) => unreachable!(),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        }
    }
    reader.read_exact(&mut header[1..])?;
    let n = u32::from_be_bytes(header) as usize;
    ensure!(
        (1..=MAX_FRAME_BYTES).contains(&n),
        "RPC frame exceeds permitted length"
    );
    let mut payload = vec![0u8; n];
    reader.read_exact(&mut payload)?;
    check_envelope(&payload)?;
    let frame = Frame::decode(payload.as_slice())?;
    if frame.direction.is_none() {
        bail!("Unspecified RPC direction");
    }
    // New owner-authoring request/reverse decision identities are closed and
    // canonical. Reject duplicate/unknown fields and noncanonical encoding
    // BEFORE a decoded identity can enter the cancellable mailbox. Legacy
    // frames retain their existing generated protobuf merge compatibility.
    use crate::{frame::Direction,application_request::Method,host_response::Result as HostReply};
    let strict=matches!(&frame.direction,Some(Direction::ApplicationRequest(req)) if matches!(&req.method,
        Some(Method::NativeOwnerRulesOpenEdit(_)|Method::NativeOwnerRulesCommitEdit(_)|Method::CancelNativeReview(_))))
        ||matches!(&frame.direction,Some(Direction::HostResponse(res)) if matches!(&res.result,Some(HostReply::NativeOwnerRulesDecision(_))));
    ensure!(!strict||frame.encode_to_vec()==payload,"Noncanonical native Rules review frame");
    Ok(Some(frame))
}
pub fn write_frame(writer: &mut impl Write, frame: &Frame) -> Result<()> {
    let n = frame.encoded_len();
    ensure!(
        (1..=MAX_FRAME_BYTES).contains(&n),
        "RPC frame exceeds permitted length"
    );
    let payload = frame.encode_to_vec();
    check_envelope(&payload)?;
    writer.write_all(&(n as u32).to_be_bytes())?;
    writer.write_all(&payload)?;
    writer.flush()?;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{application_request::Method, frame::Direction, ApplicationRequest, Empty};
    #[test]
    fn real_protobuf_and_envelope_rejection() {
        let frame = Frame {
            direction: Some(Direction::ApplicationRequest(ApplicationRequest {
                request_id: 1,
                method: Some(Method::Capabilities(Empty {})),
            })),
        };
        let mut wire = Vec::new();
        write_frame(&mut wire, &frame).unwrap();
        assert_eq!(
            u32::from_be_bytes(wire[..4].try_into().unwrap()) as usize,
            wire.len() - 4
        );
        assert_eq!(&wire[4..], &[0x0a, 0x04, 0x08, 0x01, 0x1a, 0x00]); // standard protobuf
        assert_eq!(read_frame(&mut wire.as_slice()).unwrap(), Some(frame));
        let mut wire = ((MAX_FRAME_BYTES + 1) as u32).to_be_bytes().to_vec();
        assert!(read_frame(&mut wire.as_slice()).is_err());
        assert!(read_frame(&mut [0, 0, 0, 3, 0x0a].as_slice()).is_err());
        // One envelope with two occurrences of the same request ID.
        wire = vec![0, 0, 0, 8, 0x0a, 0x06, 0x08, 1, 0x08, 2, 0x1a, 0];
        assert!(read_frame(&mut wire.as_slice()).is_err());
        assert!(read_frame(&mut [].as_slice()).unwrap().is_none());
    }
}
