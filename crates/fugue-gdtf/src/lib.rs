//! A deliberately small GDTF fixture-profile importer.
//!
//! A `.gdtf` file is a ZIP archive containing `Description.xml` and optional
//! thumbnails/models. This crate reads only `Description.xml`, extracts one
//! fixture type, its named DMX modes and the semantic channels Fugue can drive
//! today: pan, tilt and dimmer, including fine pan/tilt. Anything outside that
//! subset is retained as an explicit unsupported channel name rather than
//! silently inventing a mapping.
//!
//! The importer is fail-closed for archive and XML structure, but does not
//! claim complete GDTF compatibility. Stored and DEFLATE ZIP entries are
//! supported; encryption, Zip64 and unsafe entries are rejected.

use std::fmt;
use std::io::{Cursor, Read};

use flate2::read::DeflateDecoder;
use quick_xml::Reader;
use quick_xml::events::Event;

const DESCRIPTION: &str = "Description.xml";
const MAX_DESCRIPTION_BYTES: usize = 4 * 1024 * 1024;
const MAX_ARCHIVE_BYTES: usize = 64 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub struct GdtfProfile {
    pub fixture_type_id: String,
    pub name: String,
    pub manufacturer: String,
    pub modes: Vec<GdtfMode>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GdtfMode {
    pub name: String,
    pub footprint: u16,
    pub channels: Vec<GdtfChannel>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChannelFunction {
    Pan,
    Tilt,
    Dimmer,
    Red,
    Green,
    Blue,
    Other,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GdtfChannel {
    pub name: String,
    pub offset: u16,
    pub function: ChannelFunction,
    pub fine: bool,
    /// Physical minimum in the semantic unit: radians for pan/tilt, normalized
    /// intensity for dimmer. `None` when the profile does not state it.
    pub minimum: Option<f64>,
    pub maximum: Option<f64>,
}

impl GdtfProfile {
    pub fn mode(&self, name: &str) -> Option<&GdtfMode> {
        self.modes.iter().find(|mode| mode.name == name)
    }

    /// Validate the subset this importer claims to support.
    pub fn validate(&self) -> Result<(), GdtfError> {
        if self.fixture_type_id.trim().is_empty() {
            return Err(GdtfError::InvalidProfile(
                "fixture type has no FixtureTypeID".to_owned(),
            ));
        }
        if self.name.trim().is_empty() {
            return Err(GdtfError::InvalidProfile(
                "fixture type has no Name".to_owned(),
            ));
        }
        if self.modes.is_empty() {
            return Err(GdtfError::InvalidProfile(
                "fixture type has no DMX modes".to_owned(),
            ));
        }
        let mut mode_names = std::collections::BTreeSet::new();
        for mode in &self.modes {
            if mode.name.trim().is_empty() {
                return Err(GdtfError::InvalidProfile(
                    "a DMX mode has an empty name".to_owned(),
                ));
            }
            if !mode_names.insert(mode.name.clone()) {
                return Err(GdtfError::InvalidProfile(format!(
                    "DMX mode `{}` appears twice",
                    mode.name
                )));
            }
            if mode.footprint == 0 || mode.footprint as usize > 512 {
                return Err(GdtfError::InvalidProfile(format!(
                    "DMX mode `{}` has footprint {} outside 1..=512",
                    mode.name, mode.footprint
                )));
            }
            let mut offsets = std::collections::BTreeSet::new();
            for channel in &mode.channels {
                if channel.offset == 0 || channel.offset > 512 {
                    return Err(GdtfError::InvalidProfile(format!(
                        "DMX mode `{}` channel `{}` has invalid offset {}",
                        mode.name, channel.name, channel.offset
                    )));
                }
                if !offsets.insert(channel.offset) {
                    return Err(GdtfError::InvalidProfile(format!(
                        "DMX mode `{}` has overlapping offset {}",
                        mode.name, channel.offset
                    )));
                }
                if let (Some(minimum), Some(maximum)) = (channel.minimum, channel.maximum)
                    && minimum > maximum
                {
                    return Err(GdtfError::InvalidProfile(format!(
                        "DMX mode `{}` channel `{}` has minimum greater than maximum",
                        mode.name, channel.name
                    )));
                }
            }
            let has_color = mode.channels.iter().any(|channel| {
                matches!(
                    channel.function,
                    ChannelFunction::Red | ChannelFunction::Green | ChannelFunction::Blue
                )
            });
            let required: &[ChannelFunction] = if has_color {
                &[
                    ChannelFunction::Red,
                    ChannelFunction::Green,
                    ChannelFunction::Blue,
                ]
            } else {
                &[
                    ChannelFunction::Pan,
                    ChannelFunction::Tilt,
                    ChannelFunction::Dimmer,
                ]
            };
            for required in required {
                if !mode
                    .channels
                    .iter()
                    .any(|channel| channel.function == *required)
                {
                    return Err(GdtfError::InvalidProfile(format!(
                        "DMX mode `{}` is missing the required {} channel",
                        mode.name,
                        function_label(*required)
                    )));
                }
            }
        }
        Ok(())
    }

    pub fn semantics(&self, mode: &str) -> Result<ModeSemantics, GdtfError> {
        let mode = self.mode(mode).ok_or_else(|| {
            GdtfError::InvalidProfile(format!("fixture `{}` has no mode `{mode}`", self.name))
        })?;
        let mut semantics = ModeSemantics {
            footprint: mode.footprint,
            ..ModeSemantics::default()
        };
        for channel in &mode.channels {
            let slot = match channel.function {
                ChannelFunction::Pan if channel.fine => &mut semantics.pan_fine,
                ChannelFunction::Pan => &mut semantics.pan,
                ChannelFunction::Tilt if channel.fine => &mut semantics.tilt_fine,
                ChannelFunction::Tilt => &mut semantics.tilt,
                ChannelFunction::Dimmer if channel.fine => &mut semantics.dimmer_fine,
                ChannelFunction::Dimmer => &mut semantics.dimmer,
                ChannelFunction::Red => &mut semantics.red,
                ChannelFunction::Green => &mut semantics.green,
                ChannelFunction::Blue => &mut semantics.blue,
                ChannelFunction::Other => continue,
            };
            if slot.is_some() {
                return Err(GdtfError::InvalidProfile(format!(
                    "DMX mode `{}` has more than one {} channel",
                    mode.name,
                    function_label(channel.function)
                )));
            }
            *slot = Some(channel.offset);
        }
        Ok(semantics)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModeSemantics {
    pub footprint: u16,
    pub pan: Option<u16>,
    pub pan_fine: Option<u16>,
    pub tilt: Option<u16>,
    pub tilt_fine: Option<u16>,
    pub dimmer: Option<u16>,
    pub dimmer_fine: Option<u16>,
    pub red: Option<u16>,
    pub green: Option<u16>,
    pub blue: Option<u16>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GdtfError {
    Io(String),
    Archive(String),
    Xml(String),
    InvalidProfile(String),
    Unsupported(String),
}

impl fmt::Display for GdtfError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GdtfError::Io(message) => write!(f, "GDTF I/O: {message}"),
            GdtfError::Archive(message) => write!(f, "GDTF archive: {message}"),
            GdtfError::Xml(message) => write!(f, "GDTF XML: {message}"),
            GdtfError::InvalidProfile(message) => write!(f, "invalid GDTF profile: {message}"),
            GdtfError::Unsupported(message) => write!(f, "unsupported GDTF: {message}"),
        }
    }
}

impl std::error::Error for GdtfError {}

pub fn load_path(path: impl AsRef<std::path::Path>) -> Result<GdtfProfile, GdtfError> {
    let path = path.as_ref();
    let bytes = std::fs::read(path)
        .map_err(|error| GdtfError::Io(format!("cannot read `{}`: {error}", path.display())))?;
    load_bytes(&bytes)
}

pub fn load_bytes(bytes: &[u8]) -> Result<GdtfProfile, GdtfError> {
    if bytes.len() > MAX_ARCHIVE_BYTES {
        return Err(GdtfError::Archive(format!(
            "archive is {} bytes; limit is {MAX_ARCHIVE_BYTES}",
            bytes.len()
        )));
    }
    let xml = read_zip_entry(bytes, DESCRIPTION)?;
    if xml.len() > MAX_DESCRIPTION_BYTES {
        return Err(GdtfError::Archive(format!(
            "{DESCRIPTION} is {} bytes; limit is {MAX_DESCRIPTION_BYTES}",
            xml.len()
        )));
    }
    let profile = parse_description(&xml)?;
    profile.validate()?;
    Ok(profile)
}

fn read_zip_entry(bytes: &[u8], wanted: &str) -> Result<Vec<u8>, GdtfError> {
    let eocd = find_eocd(bytes)?;
    if u16::from_le_bytes([bytes[eocd + 4], bytes[eocd + 5]]) != 0
        || u16::from_le_bytes([bytes[eocd + 6], bytes[eocd + 7]]) != 0
    {
        return Err(GdtfError::Unsupported(
            "multi-disk ZIP archives are not supported".to_owned(),
        ));
    }
    let entries = read_u16(bytes, eocd + 10)?;
    let directory_offset = read_u32(bytes, eocd + 16)? as usize;
    if entries == u16::MAX || directory_offset == u32::MAX as usize {
        return Err(GdtfError::Unsupported(
            "Zip64 archives are not supported".to_owned(),
        ));
    }
    let mut position = directory_offset;
    for _ in 0..entries {
        let signature = read_u32(bytes, position)?;
        if signature != 0x0201_4b50 {
            return Err(GdtfError::Archive(format!(
                "bad central-directory signature at byte {position}"
            )));
        }
        let flags = read_u16(bytes, position + 8)?;
        let method = read_u16(bytes, position + 10)?;
        let compressed_size = read_u32(bytes, position + 20)? as usize;
        let uncompressed_size = read_u32(bytes, position + 24)? as usize;
        let name_len = read_u16(bytes, position + 28)? as usize;
        let extra_len = read_u16(bytes, position + 30)? as usize;
        let comment_len = read_u16(bytes, position + 32)? as usize;
        let local_offset = read_u32(bytes, position + 42)? as usize;
        let name_start = position + 46;
        let name_end = name_start + name_len;
        if name_end > bytes.len() {
            return Err(GdtfError::Archive(
                "central-directory name is truncated".to_owned(),
            ));
        }
        let name = std::str::from_utf8(&bytes[name_start..name_end])
            .map_err(|_| GdtfError::Archive("entry name is not UTF-8".to_owned()))?;
        position = name_end + extra_len + comment_len;
        if name != wanted {
            continue;
        }
        if flags & 0x0001 != 0 {
            return Err(GdtfError::Unsupported(
                "encrypted ZIP entries are not supported".to_owned(),
            ));
        }
        if uncompressed_size > MAX_DESCRIPTION_BYTES {
            return Err(GdtfError::Archive(format!(
                "{wanted} is {uncompressed_size} bytes; limit is {MAX_DESCRIPTION_BYTES}"
            )));
        }
        let local = local_offset;
        if read_u32(bytes, local)? != 0x0403_4b50 {
            return Err(GdtfError::Archive("bad local file header".to_owned()));
        }
        let local_name_len = read_u16(bytes, local + 26)? as usize;
        let local_extra_len = read_u16(bytes, local + 28)? as usize;
        let data_start = local + 30 + local_name_len + local_extra_len;
        let data_end = data_start
            .checked_add(compressed_size)
            .filter(|end| *end <= bytes.len())
            .ok_or_else(|| GdtfError::Archive("entry data is truncated".to_owned()))?;
        let data = &bytes[data_start..data_end];
        let output = match method {
            0 => data.to_vec(),
            8 => {
                let mut decoder = DeflateDecoder::new(Cursor::new(data));
                let mut output = Vec::with_capacity(uncompressed_size);
                decoder.read_to_end(&mut output).map_err(|error| {
                    GdtfError::Archive(format!("cannot inflate entry: {error}"))
                })?;
                output
            }
            other => {
                return Err(GdtfError::Unsupported(format!(
                    "ZIP compression method {other} is not supported"
                )));
            }
        };
        if output.len() != uncompressed_size {
            return Err(GdtfError::Archive(format!(
                "entry size mismatch: header {uncompressed_size}, decoded {}",
                output.len()
            )));
        }
        return Ok(output);
    }
    Err(GdtfError::Archive(format!("archive has no `{wanted}`")))
}

fn find_eocd(bytes: &[u8]) -> Result<usize, GdtfError> {
    if bytes.len() < 22 {
        return Err(GdtfError::Archive(
            "file is too short for a ZIP archive".to_owned(),
        ));
    }
    let start = bytes.len().saturating_sub(22 + u16::MAX as usize);
    (start..=bytes.len() - 22)
        .rev()
        .find(|offset| read_u32(bytes, *offset).ok() == Some(0x0605_4b50))
        .ok_or_else(|| GdtfError::Archive("no end-of-central-directory record".to_owned()))
}

fn read_u16(bytes: &[u8], offset: usize) -> Result<u16, GdtfError> {
    bytes
        .get(offset..offset + 2)
        .and_then(|slice| slice.try_into().ok())
        .map(u16::from_le_bytes)
        .ok_or_else(|| GdtfError::Archive("truncated ZIP header".to_owned()))
}

fn read_u32(bytes: &[u8], offset: usize) -> Result<u32, GdtfError> {
    bytes
        .get(offset..offset + 4)
        .and_then(|slice| slice.try_into().ok())
        .map(u32::from_le_bytes)
        .ok_or_else(|| GdtfError::Archive("truncated ZIP header".to_owned()))
}

fn parse_description(xml: &[u8]) -> Result<GdtfProfile, GdtfError> {
    let mut reader = Reader::from_reader(Cursor::new(xml));
    reader.config_mut().trim_text(true);
    let mut profile: Option<GdtfProfile> = None;
    let mut current_mode: Option<GdtfMode> = None;
    let mut current_channel: Option<GdtfChannel> = None;
    let mut inside_fixture_type = false;
    let mut buffer = Vec::new();
    loop {
        match reader.read_event_into(&mut buffer) {
            Ok(Event::Start(event)) => {
                let name = local_name(event.name().as_ref());
                match name.as_slice() {
                    b"FixtureType" => {
                        if profile.is_some() {
                            return Err(GdtfError::Unsupported(
                                "multiple FixtureType elements are not supported".to_owned(),
                            ));
                        }
                        inside_fixture_type = true;
                        let attributes = attributes(&event)?;
                        profile = Some(GdtfProfile {
                            fixture_type_id: attributes
                                .get("FixtureTypeID")
                                .cloned()
                                .unwrap_or_default(),
                            name: attributes.get("Name").cloned().unwrap_or_default(),
                            manufacturer: attributes
                                .get("Manufacturer")
                                .cloned()
                                .unwrap_or_default(),
                            modes: Vec::new(),
                        });
                    }
                    b"DMXMode" if inside_fixture_type => {
                        let attributes = attributes(&event)?;
                        current_mode = Some(GdtfMode {
                            name: attributes.get("Name").cloned().unwrap_or_default(),
                            footprint: 0,
                            channels: Vec::new(),
                        });
                    }
                    b"DMXChannel" if current_mode.is_some() => {
                        let attributes = attributes(&event)?;
                        let offset = attributes
                            .get("Offset")
                            .and_then(|value| value.parse::<u16>().ok())
                            .ok_or_else(|| {
                                GdtfError::Xml(
                                    "DMXChannel has no integer Offset attribute".to_owned(),
                                )
                            })?;
                        current_channel = Some(GdtfChannel {
                            name: String::new(),
                            offset,
                            function: ChannelFunction::Other,
                            fine: false,
                            minimum: None,
                            maximum: None,
                        });
                    }
                    b"ChannelFunction" if current_channel.is_some() => {
                        let channel = current_channel.as_mut().expect("checked above");
                        apply_channel_function(&event, channel)?;
                    }
                    _ => {}
                }
            }
            Ok(Event::Empty(event)) => {
                let name = local_name(event.name().as_ref());
                if name == b"ChannelFunction"
                    && let Some(channel) = current_channel.as_mut()
                {
                    apply_channel_function(&event, channel)?;
                } else if name == b"DMXChannel"
                    && let Some(mode) = current_mode.as_mut()
                {
                    let attributes = attributes(&event)?;
                    if let Some(offset) = attributes
                        .get("Offset")
                        .and_then(|value| value.parse::<u16>().ok())
                    {
                        mode.channels.push(GdtfChannel {
                            name: attributes.get("Name").cloned().unwrap_or_default(),
                            offset,
                            function: ChannelFunction::Other,
                            fine: false,
                            minimum: None,
                            maximum: None,
                        });
                        mode.footprint = mode.footprint.max(offset);
                    }
                }
            }
            Ok(Event::End(event)) => {
                let name = local_name(event.name().as_ref());
                match name.as_slice() {
                    b"DMXChannel" => {
                        if let (Some(mode), Some(channel)) =
                            (current_mode.as_mut(), current_channel.take())
                        {
                            mode.footprint = mode.footprint.max(channel.offset);
                            if channel.name.is_empty() {
                                mode.channels.push(GdtfChannel {
                                    name: format!("channel-{}", channel.offset),
                                    ..channel
                                });
                            } else {
                                mode.channels.push(channel);
                            }
                        }
                    }
                    b"DMXMode" => {
                        if let (Some(profile), Some(mode)) = (profile.as_mut(), current_mode.take())
                        {
                            profile.modes.push(mode);
                        }
                    }
                    b"FixtureType" => inside_fixture_type = false,
                    _ => {}
                }
            }
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(error) => {
                return Err(GdtfError::Xml(format!(
                    "at byte {}: {error}",
                    reader.buffer_position()
                )));
            }
        }
        buffer.clear();
    }
    profile.ok_or_else(|| GdtfError::Xml("no FixtureType element".to_owned()))
}

fn apply_channel_function(
    event: &quick_xml::events::BytesStart<'_>,
    channel: &mut GdtfChannel,
) -> Result<(), GdtfError> {
    let attributes = attributes(event)?;
    let attribute = attributes
        .get("Attribute")
        .cloned()
        .unwrap_or_default()
        .to_ascii_lowercase();
    channel.function = match attribute.as_str() {
        "pan" | "panfine" => ChannelFunction::Pan,
        "tilt" | "tiltfine" => ChannelFunction::Tilt,
        "dimmer" | "intensity" => ChannelFunction::Dimmer,
        "red" | "color.r" | "coloradd_r" | "rgb.red" => ChannelFunction::Red,
        "green" | "color.g" | "coloradd_g" | "rgb.green" => ChannelFunction::Green,
        "blue" | "color.b" | "coloradd_b" | "rgb.blue" => ChannelFunction::Blue,
        _ => ChannelFunction::Other,
    };
    channel.fine = attribute.ends_with("fine")
        || attributes
            .get("Fine")
            .is_some_and(|value| matches!(value.as_str(), "1" | "true"));
    if let Some(name) = attributes.get("Name") {
        channel.name = name.clone();
    }
    if let Some(value) = attributes.get("PhysicalFrom") {
        channel.minimum = parse_physical(value, channel.function);
    }
    if let Some(value) = attributes.get("PhysicalTo") {
        channel.maximum = parse_physical(value, channel.function);
    }
    Ok(())
}

fn parse_physical(value: &str, function: ChannelFunction) -> Option<f64> {
    let value = value.parse::<f64>().ok()?;
    match function {
        ChannelFunction::Pan | ChannelFunction::Tilt => Some(value.to_radians()),
        ChannelFunction::Dimmer
        | ChannelFunction::Red
        | ChannelFunction::Green
        | ChannelFunction::Blue
        | ChannelFunction::Other => Some(value),
    }
}

fn attributes(
    event: &quick_xml::events::BytesStart<'_>,
) -> Result<BTreeMap<String, String>, GdtfError> {
    let mut result = BTreeMap::new();
    for attribute in event.attributes() {
        let attribute = attribute.map_err(|error| GdtfError::Xml(error.to_string()))?;
        let key = String::from_utf8_lossy(attribute.key.local_name().as_ref()).into_owned();
        let value = attribute
            .decode_and_unescape_value(event.decoder())
            .map_err(|error| GdtfError::Xml(error.to_string()))?
            .into_owned();
        result.insert(key, value);
    }
    Ok(result)
}

fn local_name(name: &[u8]) -> Vec<u8> {
    name.rsplit(|byte| *byte == b':')
        .next()
        .unwrap_or(name)
        .to_vec()
}

fn function_label(function: ChannelFunction) -> &'static str {
    match function {
        ChannelFunction::Pan => "pan",
        ChannelFunction::Tilt => "tilt",
        ChannelFunction::Dimmer => "dimmer",
        ChannelFunction::Red => "red",
        ChannelFunction::Green => "green",
        ChannelFunction::Blue => "blue",
        ChannelFunction::Other => "unsupported",
    }
}

use std::collections::BTreeMap;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_the_committed_profile() {
        let bytes = include_bytes!("../../../examples/assets/fixtures/spot.gdtf");
        let profile = load_bytes(bytes).expect("profile parses");
        assert_eq!(profile.name, "Fugue Spot");
        assert_eq!(profile.modes.len(), 2);
        let standard = profile.semantics("Standard").expect("standard mode");
        assert_eq!(standard.footprint, 5);
        assert_eq!(standard.pan, Some(1));
        assert_eq!(standard.pan_fine, Some(2));
        assert_eq!(standard.tilt, Some(3));
        assert_eq!(standard.dimmer, Some(5));
    }

    #[test]
    fn rejects_missing_semantic_channels() {
        let xml = br#"<GDTF><FixtureType Name="Bad" FixtureTypeID="bad"><DMXModes><DMXMode Name="Basic"><DMXChannels><DMXChannel Offset="1"><ChannelFunction Attribute="Dimmer" Name="Dim"/></DMXChannel></DMXChannels></DMXMode></DMXModes></FixtureType></GDTF>"#;
        let archive = test_zip(xml, 0);
        let error = load_bytes(&archive).unwrap_err().to_string();
        assert!(
            error.contains("missing the required pan channel"),
            "{error}"
        );
    }

    fn test_zip(data: &[u8], method: u16) -> Vec<u8> {
        // A tiny stored-only ZIP writer used to exercise archive errors.
        let name = DESCRIPTION.as_bytes();
        let mut local = Vec::new();
        local.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        local.extend_from_slice(&20u16.to_le_bytes());
        local.extend_from_slice(&0u16.to_le_bytes());
        local.extend_from_slice(&method.to_le_bytes());
        local.extend_from_slice(&0u16.to_le_bytes());
        local.extend_from_slice(&0u16.to_le_bytes());
        local.extend_from_slice(&0u32.to_le_bytes());
        local.extend_from_slice(&(data.len() as u32).to_le_bytes());
        local.extend_from_slice(&(data.len() as u32).to_le_bytes());
        local.extend_from_slice(&(name.len() as u16).to_le_bytes());
        local.extend_from_slice(&0u16.to_le_bytes());
        local.extend_from_slice(name);
        local.extend_from_slice(data);
        let central_offset = local.len();
        let mut central = Vec::new();
        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&method.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&(data.len() as u32).to_le_bytes());
        central.extend_from_slice(&(data.len() as u32).to_le_bytes());
        central.extend_from_slice(&(name.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(name);
        let central_size = central.len();
        let mut result = local;
        result.extend_from_slice(&central);
        result.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        result.extend_from_slice(&0u16.to_le_bytes());
        result.extend_from_slice(&0u16.to_le_bytes());
        result.extend_from_slice(&1u16.to_le_bytes());
        result.extend_from_slice(&1u16.to_le_bytes());
        result.extend_from_slice(&(central_size as u32).to_le_bytes());
        result.extend_from_slice(&(central_offset as u32).to_le_bytes());
        result.extend_from_slice(&0u16.to_le_bytes());
        result
    }
}

#[cfg(test)]
mod rgb_tests {
    use super::*;

    #[test]
    fn imports_rgb_color_channels() {
        let bytes = include_bytes!("../../../examples/assets/fixtures/rgb.gdtf");
        let profile = load_bytes(bytes).expect("RGB profile parses");
        assert_eq!(profile.name, "Fugue RGB");
        let semantics = profile.semantics("RGB").expect("RGB mode");
        assert_eq!(semantics.footprint, 3);
        assert_eq!(semantics.red, Some(1));
        assert_eq!(semantics.green, Some(2));
        assert_eq!(semantics.blue, Some(3));
        assert_eq!(semantics.pan, None);
    }
}
