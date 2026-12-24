//! Recursive Photoshop Action Descriptor binary parser (version 16) used by
//! `lfx2` / `lmfx` (Layer Effects), `TySh` (Type Tool), `SoCo` / `GdFl` (Fill Layers), and `artb`.

use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq)]
pub struct PsdDescriptor {
    pub class_name: String,
    pub class_id: String,
    pub items: HashMap<String, DescValue>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum DescValue {
    Object(PsdDescriptor),
    List(Vec<DescValue>),
    Double(f64),
    UnitFloat { unit: String, value: f64 },
    Long(i32),
    LargeInt(i64),
    Bool(bool),
    Enum { type_id: String, value: String },
    Text(String),
    RawData(Vec<u8>),
    Class { name: String, class_id: String },
}

impl PsdDescriptor {
    pub fn get_bool(&self, key: &str) -> Option<bool> {
        match self.items.get(key) {
            Some(DescValue::Bool(v)) => Some(*v),
            _ => None,
        }
    }

    pub fn get_f64(&self, key: &str) -> Option<f64> {
        match self.items.get(key) {
            Some(DescValue::Double(v)) => Some(*v),
            Some(DescValue::UnitFloat { value, .. }) => Some(*value),
            Some(DescValue::Long(v)) => Some(f64::from(*v)),
            Some(DescValue::LargeInt(v)) => Some(*v as f64),
            _ => None,
        }
    }

    pub fn get_text(&self, key: &str) -> Option<&str> {
        match self.items.get(key) {
            Some(DescValue::Text(s)) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn get_enum(&self, key: &str) -> Option<&str> {
        match self.items.get(key) {
            Some(DescValue::Enum { value, .. }) => Some(value.as_str()),
            _ => None,
        }
    }

    pub fn get_object(&self, key: &str) -> Option<&PsdDescriptor> {
        match self.items.get(key) {
            Some(DescValue::Object(o)) => Some(o),
            _ => None,
        }
    }

    pub fn get_list(&self, key: &str) -> Option<&[DescValue]> {
        match self.items.get(key) {
            Some(DescValue::List(v)) => Some(v.as_slice()),
            _ => None,
        }
    }

    pub fn get_raw_data(&self, key: &str) -> Option<&[u8]> {
        match self.items.get(key) {
            Some(DescValue::RawData(b)) => Some(b.as_slice()),
            _ => None,
        }
    }
}

fn read_u32(buf: &[u8], off: &mut usize) -> Option<u32> {
    let slice: [u8; 4] = buf.get(*off..*off + 4)?.try_into().ok()?;
    *off += 4;
    Some(u32::from_be_bytes(slice))
}

fn read_i32(buf: &[u8], off: &mut usize) -> Option<i32> {
    let slice: [u8; 4] = buf.get(*off..*off + 4)?.try_into().ok()?;
    *off += 4;
    Some(i32::from_be_bytes(slice))
}

fn read_i64(buf: &[u8], off: &mut usize) -> Option<i64> {
    let slice: [u8; 8] = buf.get(*off..*off + 8)?.try_into().ok()?;
    *off += 8;
    Some(i64::from_be_bytes(slice))
}

fn read_f64(buf: &[u8], off: &mut usize) -> Option<f64> {
    let slice: [u8; 8] = buf.get(*off..*off + 8)?.try_into().ok()?;
    *off += 8;
    Some(f64::from_be_bytes(slice))
}

fn read_fourcc(buf: &[u8], off: &mut usize) -> Option<String> {
    let slice = buf.get(*off..*off + 4)?;
    *off += 4;
    Some(String::from_utf8_lossy(slice).into_owned())
}

pub fn read_unicode_string(buf: &[u8], off: &mut usize) -> Option<String> {
    let count = read_u32(buf, off)? as usize;
    let byte_len = count.checked_mul(2)?;
    let slice = buf.get(*off..*off + byte_len)?;
    *off += byte_len;
    let (chunks, _) = slice.as_chunks::<2>();
    let units: Vec<u16> = chunks.iter().map(|c| u16::from_be_bytes(*c)).collect();
    let s = String::from_utf16_lossy(&units);
    Some(s.trim_end_matches('\0').to_string())
}

pub fn read_key(buf: &[u8], off: &mut usize) -> Option<String> {
    let len = read_u32(buf, off)? as usize;
    let actual = if len == 0 { 4 } else { len };
    let slice = buf.get(*off..*off + actual)?;
    *off += actual;
    Some(String::from_utf8_lossy(slice).into_owned())
}

fn parse_value(buf: &[u8], off: &mut usize, depth: usize) -> Option<DescValue> {
    if depth > 16 {
        return None;
    }
    let ostype = read_fourcc(buf, off)?;
    match ostype.as_str() {
        "Objc" | "GlbO" => Some(DescValue::Object(parse_descriptor_at(buf, off, depth + 1)?)),
        "VlLs" => {
            let count = read_u32(buf, off)? as usize;
            if count > 4096 {
                return None;
            }
            let mut list = Vec::with_capacity(count.min(64));
            for _ in 0..count {
                list.push(parse_value(buf, off, depth + 1)?);
            }
            Some(DescValue::List(list))
        }
        "doub" => Some(DescValue::Double(read_f64(buf, off)?)),
        "UntF" => {
            let unit = read_fourcc(buf, off)?;
            let value = read_f64(buf, off)?;
            Some(DescValue::UnitFloat { unit, value })
        }
        "long" => Some(DescValue::Long(read_i32(buf, off)?)),
        "comp" => Some(DescValue::LargeInt(read_i64(buf, off)?)),
        "bool" => {
            let b = *buf.get(*off)?;
            *off += 1;
            Some(DescValue::Bool(b != 0))
        }
        "enum" => {
            let type_id = read_key(buf, off)?;
            let value = read_key(buf, off)?;
            Some(DescValue::Enum { type_id, value })
        }
        "TEXT" => Some(DescValue::Text(read_unicode_string(buf, off)?)),
        "tdta" => {
            let len = read_u32(buf, off)? as usize;
            let data = buf.get(*off..*off + len)?.to_vec();
            *off += len;
            Some(DescValue::RawData(data))
        }
        "type" | "GlbC" => {
            let name = read_unicode_string(buf, off)?;
            let class_id = read_key(buf, off)?;
            Some(DescValue::Class { name, class_id })
        }
        "alis" => {
            let len = read_u32(buf, off)? as usize;
            let data = buf.get(*off..*off + len)?.to_vec();
            *off += len;
            Some(DescValue::RawData(data))
        }
        _ => None,
    }
}

/// Parses an unversioned Photoshop Descriptor starting at `*off`, advancing `*off`.
pub fn parse_descriptor_at(buf: &[u8], off: &mut usize, depth: usize) -> Option<PsdDescriptor> {
    if depth > 16 {
        return None;
    }
    let class_name = read_unicode_string(buf, off)?;
    let class_id = read_key(buf, off)?;
    let count = read_u32(buf, off)? as usize;
    if count > 4096 {
        return None;
    }
    let mut items = HashMap::with_capacity(count.min(32));
    for _ in 0..count {
        let key = read_key(buf, off)?;
        let val = parse_value(buf, off, depth + 1)?;
        items.insert(key, val);
    }
    Some(PsdDescriptor {
        class_name,
        class_id,
        items,
    })
}

/// Parses a versioned Photoshop Descriptor (`u32 version == 16`, then descriptor body).
pub fn parse_versioned_descriptor(buf: &[u8]) -> Option<PsdDescriptor> {
    let mut off = 0usize;
    let ver = read_u32(buf, &mut off)?;
    if ver != 16 {
        return None;
    }
    parse_descriptor_at(buf, &mut off, 0)
}

/// Extracts normalized `[r, g, b]` in `0.0..=1.0` from a Photoshop color descriptor
/// (`RGBC`, `CMYC`, `Grsc`, or `HSBC`).
pub fn extract_rgb01(color_desc: &PsdDescriptor) -> Option<[f64; 3]> {
    if let (Some(r), Some(g), Some(b)) = (
        color_desc.get_f64("Rd  "),
        color_desc.get_f64("Grn "),
        color_desc.get_f64("Bl  "),
    ) {
        return Some([
            (r / 255.0).clamp(0.0, 1.0),
            (g / 255.0).clamp(0.0, 1.0),
            (b / 255.0).clamp(0.0, 1.0),
        ]);
    }
    if let (Some(c), Some(m), Some(y), Some(k)) = (
        color_desc.get_f64("Cyn "),
        color_desc.get_f64("Mgnt"),
        color_desc.get_f64("Ylw "),
        color_desc.get_f64("Blck"),
    ) {
        let cf = (c / 100.0).clamp(0.0, 1.0);
        let mf = (m / 100.0).clamp(0.0, 1.0);
        let yf = (y / 100.0).clamp(0.0, 1.0);
        let kf = (k / 100.0).clamp(0.0, 1.0);
        return Some([
            (1.0 - cf) * (1.0 - kf),
            (1.0 - mf) * (1.0 - kf),
            (1.0 - yf) * (1.0 - kf),
        ]);
    }
    if let Some(gray) = color_desc.get_f64("Gry ") {
        let v = (1.0 - gray / 100.0).clamp(0.0, 1.0);
        return Some([v, v, v]);
    }
    None
}
