//! ANSI E1.31 data-packet encoder and decoder.

use super::{SACN_MAX_UNIVERSE, SACN_SLOTS, SacnError, SacnPacket, validate_source_name};

pub const SACN_PACKET_SIZE: usize = 638;
pub const SACN_MAX_PACKET_SIZE: usize = SACN_PACKET_SIZE;

const ACN_IDENTIFIER: &[u8; 12] = b"ASC-E1.17\0\0\0";
const ROOT_VECTOR: u32 = 0x0000_0004;
const FRAMING_VECTOR: u32 = 0x0000_0002;
const DMP_VECTOR: u8 = 0x02;
const DMP_ADDRESS_TYPE: u8 = 0xa1;
const DMP_FIRST_PROPERTY: u16 = 0;
const DMP_INCREMENT: u16 = 1;
const DMP_PROPERTY_COUNT: u16 = 1 + SACN_SLOTS as u16;
const START_CODE: u8 = 0;

const ROOT_OFFSET: usize = 16;
const FRAMING_OFFSET: usize = 38;
const DMP_OFFSET: usize = 115;
const SLOTS_OFFSET: usize = 126;

pub fn encode_packet(packet: &SacnPacket) -> Result<Vec<u8>, SacnError> {
    packet.validate()?;
    let mut output = Vec::with_capacity(SACN_PACKET_SIZE);
    output.extend_from_slice(&0x0010u16.to_be_bytes());
    output.extend_from_slice(&0x0000u16.to_be_bytes());
    output.extend_from_slice(ACN_IDENTIFIER);

    write_flags_len(&mut output, 0x7, SACN_PACKET_SIZE - ROOT_OFFSET)?;
    output.extend_from_slice(&ROOT_VECTOR.to_be_bytes());
    output.extend_from_slice(&packet.cid);

    write_flags_len(&mut output, 0x7, SACN_PACKET_SIZE - FRAMING_OFFSET)?;
    output.extend_from_slice(&FRAMING_VECTOR.to_be_bytes());
    let mut source_name = [0u8; 64];
    let name_bytes = packet.source_name.as_bytes();
    source_name[..name_bytes.len()].copy_from_slice(name_bytes);
    output.extend_from_slice(&source_name);
    output.push(packet.priority);
    output.extend_from_slice(&packet.sync_address.to_be_bytes());
    output.push(packet.sequence);
    output.push(packet.options);
    output.extend_from_slice(&packet.universe.to_be_bytes());

    write_flags_len(&mut output, 0x7, SACN_PACKET_SIZE - DMP_OFFSET)?;
    output.push(DMP_VECTOR);
    output.push(DMP_ADDRESS_TYPE);
    output.extend_from_slice(&DMP_FIRST_PROPERTY.to_be_bytes());
    output.extend_from_slice(&DMP_INCREMENT.to_be_bytes());
    output.extend_from_slice(&DMP_PROPERTY_COUNT.to_be_bytes());
    output.push(START_CODE);
    output.extend_from_slice(&packet.slots);

    if output.len() != SACN_PACKET_SIZE {
        return Err(SacnError::Encode(format!(
            "encoded {} bytes, expected {SACN_PACKET_SIZE}",
            output.len()
        )));
    }
    Ok(output)
}

pub fn decode_packet(bytes: &[u8]) -> Result<SacnPacket, SacnError> {
    if bytes.len() > SACN_MAX_PACKET_SIZE {
        return Err(SacnError::PacketTooLarge {
            len: bytes.len(),
            max: SACN_MAX_PACKET_SIZE,
        });
    }
    if bytes.len() != SACN_PACKET_SIZE {
        return Err(SacnError::Malformed(format!(
            "data packet must be {SACN_PACKET_SIZE} bytes, got {}",
            bytes.len()
        )));
    }

    expect_u16(bytes, 0, 0x0010, "preamble")?;
    expect_u16(bytes, 2, 0x0000, "postamble")?;
    if &bytes[4..16] != ACN_IDENTIFIER {
        return Err(SacnError::Malformed(
            "root layer ACN packet identifier is wrong".to_owned(),
        ));
    }

    read_flags_len(
        bytes,
        ROOT_OFFSET,
        SACN_PACKET_SIZE - ROOT_OFFSET,
        "root layer",
    )?;
    expect_u32(bytes, 18, ROOT_VECTOR, "root vector")?;
    let mut cid = [0u8; 16];
    cid.copy_from_slice(&bytes[22..38]);

    read_flags_len(
        bytes,
        FRAMING_OFFSET,
        SACN_PACKET_SIZE - FRAMING_OFFSET,
        "framing layer",
    )?;
    expect_u32(bytes, 40, FRAMING_VECTOR, "framing vector")?;
    let source_name = read_source_name(bytes)?;
    let priority = bytes[108];
    let sync_address = u16::from_be_bytes([bytes[109], bytes[110]]);
    let sequence = bytes[111];
    let options = bytes[112];
    let universe = u16::from_be_bytes([bytes[113], bytes[114]]);
    if !(1..=SACN_MAX_UNIVERSE).contains(&universe) {
        return Err(SacnError::InvalidUniverse(universe));
    }

    read_flags_len(
        bytes,
        DMP_OFFSET,
        SACN_PACKET_SIZE - DMP_OFFSET,
        "DMP layer",
    )?;
    if bytes[117] != DMP_VECTOR {
        return Err(SacnError::Malformed(
            "DMP vector is not set-property".to_owned(),
        ));
    }
    if bytes[118] != DMP_ADDRESS_TYPE {
        return Err(SacnError::Malformed(
            "DMP address type is not 0xa1".to_owned(),
        ));
    }
    expect_u16(bytes, 119, DMP_FIRST_PROPERTY, "first property address")?;
    expect_u16(bytes, 121, DMP_INCREMENT, "address increment")?;
    if u16::from_be_bytes([bytes[123], bytes[124]]) != DMP_PROPERTY_COUNT {
        return Err(SacnError::Malformed(
            "DMP property value count is not 513".to_owned(),
        ));
    }
    if bytes[125] != START_CODE {
        return Err(SacnError::Malformed(
            "sACN start code is not zero".to_owned(),
        ));
    }
    let mut slots = [0u8; SACN_SLOTS];
    slots.copy_from_slice(&bytes[SLOTS_OFFSET..]);

    let packet = SacnPacket {
        cid,
        source_name,
        priority,
        sync_address,
        sequence,
        options,
        universe,
        slots,
    };
    packet.validate()?;
    Ok(packet)
}

fn read_source_name(bytes: &[u8]) -> Result<String, SacnError> {
    let field = &bytes[44..108];
    let Some(nul) = field.iter().position(|byte| *byte == 0) else {
        return Err(SacnError::Malformed(
            "source name is not null-terminated".to_owned(),
        ));
    };
    let source_name = std::str::from_utf8(&field[..nul])
        .map_err(|_| SacnError::Malformed("source name is not UTF-8".to_owned()))?
        .to_owned();
    validate_source_name(&source_name)?;
    Ok(source_name)
}

fn write_flags_len(output: &mut Vec<u8>, flags: u8, length: usize) -> Result<(), SacnError> {
    if length > 0x0fff {
        return Err(SacnError::Encode(format!(
            "layer length {length} does not fit in 12 bits"
        )));
    }
    let value = (u16::from(flags) << 12) | length as u16;
    output.extend_from_slice(&value.to_be_bytes());
    Ok(())
}

fn read_flags_len(
    bytes: &[u8],
    offset: usize,
    expected: usize,
    field: &str,
) -> Result<(), SacnError> {
    let value = read_u16(bytes, offset, field)?;
    if value & 0xf000 != 0x7000 {
        return Err(SacnError::Malformed(format!("{field} flags are not 0x7")));
    }
    let length = usize::from(value & 0x0fff);
    if length != expected {
        return Err(SacnError::Malformed(format!(
            "{field} length is {length}, expected {expected}"
        )));
    }
    Ok(())
}

fn expect_u16(bytes: &[u8], offset: usize, expected: u16, field: &str) -> Result<(), SacnError> {
    let value = read_u16(bytes, offset, field)?;
    if value != expected {
        return Err(SacnError::Malformed(format!(
            "{field} is {value:#06x}, expected {expected:#06x}"
        )));
    }
    Ok(())
}

fn expect_u32(bytes: &[u8], offset: usize, expected: u32, field: &str) -> Result<(), SacnError> {
    let value = read_u32(bytes, offset, field)?;
    if value != expected {
        return Err(SacnError::Malformed(format!(
            "{field} is {value:#010x}, expected {expected:#010x}"
        )));
    }
    Ok(())
}

fn read_u16(bytes: &[u8], offset: usize, field: &str) -> Result<u16, SacnError> {
    let end = offset
        .checked_add(2)
        .ok_or_else(|| SacnError::Malformed(format!("{field} offset overflows")))?;
    let value = bytes
        .get(offset..end)
        .ok_or_else(|| SacnError::Malformed(format!("{field} is truncated")))?;
    Ok(u16::from_be_bytes([value[0], value[1]]))
}

fn read_u32(bytes: &[u8], offset: usize, field: &str) -> Result<u32, SacnError> {
    let end = offset
        .checked_add(4)
        .ok_or_else(|| SacnError::Malformed(format!("{field} offset overflows")))?;
    let value = bytes
        .get(offset..end)
        .ok_or_else(|| SacnError::Malformed(format!("{field} is truncated")))?;
    Ok(u32::from_be_bytes([value[0], value[1], value[2], value[3]]))
}
