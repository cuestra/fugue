//! OSC 1.0 wire codec.

use super::{OscArg, OscBundle, OscError, OscMessage, OscPacket, OscTimetag};

pub const MAX_PACKET_SIZE: usize = 64 * 1024;
const MAX_BUNDLE_DEPTH: usize = 16;
const BUNDLE_HEADER: &[u8; 8] = b"#bundle\0";

pub fn encode_packet(packet: &OscPacket) -> Result<Vec<u8>, OscError> {
    encode_packet_with_limit(packet, MAX_PACKET_SIZE)
}

pub fn encode_packet_with_limit(packet: &OscPacket, max: usize) -> Result<Vec<u8>, OscError> {
    encode_packet_depth(packet, max, 0)
}

pub fn decode_packet(bytes: &[u8]) -> Result<OscPacket, OscError> {
    decode_packet_with_limit(bytes, MAX_PACKET_SIZE)
}

pub fn decode_packet_with_limit(bytes: &[u8], max: usize) -> Result<OscPacket, OscError> {
    if bytes.len() > max {
        return Err(OscError::PacketTooLarge {
            len: bytes.len(),
            max,
        });
    }
    decode_packet_depth(bytes, 0)
}

fn encode_packet_depth(packet: &OscPacket, max: usize, depth: usize) -> Result<Vec<u8>, OscError> {
    if depth > MAX_BUNDLE_DEPTH {
        return Err(OscError::Encode(format!(
            "bundle nesting exceeds {MAX_BUNDLE_DEPTH}"
        )));
    }
    let bytes = match packet {
        OscPacket::Message(message) => encode_message(message)?,
        OscPacket::Bundle(bundle) => encode_bundle(bundle, max, depth)?,
    };
    if bytes.len() > max {
        return Err(OscError::PacketTooLarge {
            len: bytes.len(),
            max,
        });
    }
    Ok(bytes)
}

fn decode_packet_depth(bytes: &[u8], depth: usize) -> Result<OscPacket, OscError> {
    if bytes.starts_with(BUNDLE_HEADER) {
        if depth > MAX_BUNDLE_DEPTH {
            return Err(OscError::Malformed(format!(
                "bundle nesting exceeds {MAX_BUNDLE_DEPTH}"
            )));
        }
        decode_bundle(bytes, depth)
    } else {
        Ok(OscPacket::Message(decode_message(bytes)?))
    }
}

fn encode_message(message: &OscMessage) -> Result<Vec<u8>, OscError> {
    if message.address.is_empty() || !message.address.starts_with('/') {
        return Err(OscError::InvalidAddress(message.address.clone()));
    }
    let mut output = Vec::new();
    write_string(&mut output, &message.address)?;

    let mut tags = String::from(",");
    for arg in &message.args {
        tags.push(arg.type_tag());
    }
    write_string(&mut output, &tags)?;

    for arg in &message.args {
        match arg {
            OscArg::Int(value) => output.extend_from_slice(&value.to_be_bytes()),
            OscArg::Float(value) => output.extend_from_slice(&value.to_bits().to_be_bytes()),
            OscArg::Double(value) => output.extend_from_slice(&value.to_bits().to_be_bytes()),
            OscArg::String(value) => write_string(&mut output, value)?,
            OscArg::Blob(value) => {
                let len = i32::try_from(value.len())
                    .map_err(|_| OscError::Encode("blob is larger than i32".to_owned()))?;
                output.extend_from_slice(&len.to_be_bytes());
                output.extend_from_slice(value);
                pad_to_four(&mut output);
            }
            OscArg::Bool(_) | OscArg::Nil | OscArg::Impulse => {}
        }
    }
    Ok(output)
}

fn encode_bundle(bundle: &OscBundle, max: usize, depth: usize) -> Result<Vec<u8>, OscError> {
    let mut output = Vec::new();
    output.extend_from_slice(BUNDLE_HEADER);
    output.extend_from_slice(&bundle.timetag.0.to_be_bytes());
    for packet in &bundle.packets {
        let element = encode_packet_depth(packet, max, depth + 1)?;
        let len = i32::try_from(element.len())
            .map_err(|_| OscError::Encode("bundle element is larger than i32".to_owned()))?;
        output.extend_from_slice(&len.to_be_bytes());
        output.extend_from_slice(&element);
    }
    Ok(output)
}

fn decode_bundle(bytes: &[u8], depth: usize) -> Result<OscPacket, OscError> {
    if bytes.len() < 16 {
        return Err(OscError::Malformed(
            "bundle is shorter than its header and timetag".to_owned(),
        ));
    }
    let timetag =
        OscTimetag(u64::from_be_bytes(bytes[8..16].try_into().map_err(
            |_| OscError::Malformed("bundle timetag is truncated".to_owned()),
        )?));
    let mut offset = 16;
    let mut packets = Vec::new();
    while offset < bytes.len() {
        let size = read_i32(bytes, &mut offset, "bundle element size")?;
        if size <= 0 {
            return Err(OscError::Malformed(
                "bundle element size must be positive".to_owned(),
            ));
        }
        let size = size as usize;
        if !size.is_multiple_of(4) {
            return Err(OscError::Malformed(
                "bundle element size is not a multiple of four".to_owned(),
            ));
        }
        let end = offset
            .checked_add(size)
            .ok_or_else(|| OscError::Malformed("bundle element size overflows".to_owned()))?;
        if end > bytes.len() {
            return Err(OscError::Malformed(
                "bundle element is truncated".to_owned(),
            ));
        }
        packets.push(decode_packet_depth(&bytes[offset..end], depth + 1)?);
        offset = end;
    }
    Ok(OscPacket::Bundle(OscBundle { timetag, packets }))
}

fn decode_message(bytes: &[u8]) -> Result<OscMessage, OscError> {
    let mut offset = 0;
    let address = read_string(bytes, &mut offset, "address")?;
    if address.is_empty() || !address.starts_with('/') {
        return Err(OscError::InvalidAddress(address));
    }
    let tags = read_string(bytes, &mut offset, "type tag string")?;
    let Some(tags) = tags.strip_prefix(',') else {
        return Err(OscError::Malformed(
            "type tag string must start with `,`".to_owned(),
        ));
    };

    let mut args = Vec::new();
    for tag in tags.chars() {
        let arg = match tag {
            'i' => OscArg::Int(read_i32(bytes, &mut offset, "i32 argument")?),
            'f' => OscArg::Float(f32::from_bits(read_u32(
                bytes,
                &mut offset,
                "f32 argument",
            )?)),
            'd' => OscArg::Double(f64::from_bits(read_u64(
                bytes,
                &mut offset,
                "f64 argument",
            )?)),
            's' => OscArg::String(read_string(bytes, &mut offset, "string argument")?),
            'b' => OscArg::Blob(read_blob(bytes, &mut offset)?),
            'T' => OscArg::Bool(true),
            'F' => OscArg::Bool(false),
            'N' => OscArg::Nil,
            'I' => OscArg::Impulse,
            other => return Err(OscError::UnsupportedType(other)),
        };
        args.push(arg);
    }

    if offset != bytes.len() {
        return Err(OscError::Malformed(format!(
            "message has {} trailing bytes",
            bytes.len() - offset
        )));
    }
    Ok(OscMessage { address, args })
}

fn read_blob(bytes: &[u8], offset: &mut usize) -> Result<Vec<u8>, OscError> {
    let size = read_i32(bytes, offset, "blob size")?;
    if size < 0 {
        return Err(OscError::Malformed("blob size is negative".to_owned()));
    }
    let size = size as usize;
    let end = offset
        .checked_add(size)
        .ok_or_else(|| OscError::Malformed("blob size overflows".to_owned()))?;
    if end > bytes.len() {
        return Err(OscError::Malformed("blob is truncated".to_owned()));
    }
    let blob = bytes[*offset..end].to_vec();
    *offset = end;
    let padding = (4 - (size % 4)) % 4;
    if offset
        .checked_add(padding)
        .is_none_or(|end| end > bytes.len())
    {
        return Err(OscError::Malformed("blob padding is truncated".to_owned()));
    }
    *offset += padding;
    Ok(blob)
}

fn read_string(bytes: &[u8], offset: &mut usize, field: &str) -> Result<String, OscError> {
    if *offset > bytes.len() {
        return Err(OscError::Malformed(format!(
            "{field} offset is out of range"
        )));
    }
    let rest = &bytes[*offset..];
    let Some(length) = rest.iter().position(|byte| *byte == 0) else {
        return Err(OscError::Malformed(format!(
            "{field} is not null-terminated"
        )));
    };
    let end = *offset + length;
    let value = std::str::from_utf8(&bytes[*offset..end])
        .map_err(|_| OscError::Malformed(format!("{field} is not UTF-8")))?
        .to_owned();
    let padded = (length + 1 + 3) & !3;
    let next = offset
        .checked_add(padded)
        .ok_or_else(|| OscError::Malformed(format!("{field} padding overflows")))?;
    if next > bytes.len() {
        return Err(OscError::Malformed(format!("{field} padding is truncated")));
    }
    *offset = next;
    Ok(value)
}

fn read_i32(bytes: &[u8], offset: &mut usize, field: &str) -> Result<i32, OscError> {
    let value = take(bytes, offset, 4, field)?;
    Ok(i32::from_be_bytes(value.try_into().expect("four bytes")))
}

fn read_u32(bytes: &[u8], offset: &mut usize, field: &str) -> Result<u32, OscError> {
    let value = take(bytes, offset, 4, field)?;
    Ok(u32::from_be_bytes(value.try_into().expect("four bytes")))
}

fn read_u64(bytes: &[u8], offset: &mut usize, field: &str) -> Result<u64, OscError> {
    let value = take(bytes, offset, 8, field)?;
    Ok(u64::from_be_bytes(value.try_into().expect("eight bytes")))
}

fn take<'a>(
    bytes: &'a [u8],
    offset: &mut usize,
    length: usize,
    field: &str,
) -> Result<&'a [u8], OscError> {
    let end = offset
        .checked_add(length)
        .ok_or_else(|| OscError::Malformed(format!("{field} size overflows")))?;
    if end > bytes.len() {
        return Err(OscError::Malformed(format!("{field} is truncated")));
    }
    let value = &bytes[*offset..end];
    *offset = end;
    Ok(value)
}

fn write_string(output: &mut Vec<u8>, value: &str) -> Result<(), OscError> {
    if value.as_bytes().contains(&0) {
        return Err(OscError::Encode(
            "OSC strings cannot contain a NUL byte".to_owned(),
        ));
    }
    output.extend_from_slice(value.as_bytes());
    output.push(0);
    pad_to_four(output);
    Ok(())
}

fn pad_to_four(output: &mut Vec<u8>) {
    while !output.len().is_multiple_of(4) {
        output.push(0);
    }
}
