//! Delphi `TPF0` binary stream codec.
//!
//! Only the subset needed for `fsc.db` is implemented: a single root component
//! with a flat property list and no children. The value-type table matches
//! `System.Classes.TValueType`.

use std::fmt;

pub type Props = Vec<(Vec<u8>, Value)>;

/// A `vaIdent` property value (`clLime`, `fsBold`, `alClient`, ...).
#[derive(Debug, Clone, PartialEq, Eq, Default, Hash)]
pub struct Ident(pub String);

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    List(Vec<Value>),
    Int8(i8),
    Int16(i16),
    Int32(i32),
    Extended([u8; 10]),
    /// `vaString`: a length-prefixed byte string, written as Latin-1 by Delphi.
    Str(Vec<u8>),
    Ident(Vec<u8>),
    False,
    True,
    Binary(Vec<u8>),
    Set(Vec<Vec<u8>>),
    /// `vaLString`: 32-bit length, raw bytes.
    LStr(Vec<u8>),
    Nil,
    Collection(Vec<Props>),
    Single(f32),
    Currency(i32),
    Date(f64),
    WStr(String),
    Int64(i64),
    Utf8(String),
    Double(f64),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub offset: usize,
    pub kind: ErrorKind,
}

const MAX_DEPTH: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ErrorKind {
    BadSignature,
    UnexpectedEof,
    UnknownValueType(u8),
    ChildrenNotSupported,
    TrailingBytes(usize),
    MaxDepthExceeded,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.kind {
            ErrorKind::BadSignature => write!(f, "not a TPF0 stream"),
            ErrorKind::UnexpectedEof => write!(f, "unexpected end of stream"),
            ErrorKind::UnknownValueType(t) => write!(f, "unknown value type {t}"),
            ErrorKind::ChildrenNotSupported => write!(f, "root component has children"),
            ErrorKind::TrailingBytes(n) => write!(f, "{n} trailing bytes"),
            ErrorKind::MaxDepthExceeded => write!(f, "maximum nesting depth exceeded"),
        }
    }
}

impl std::error::Error for Error {}

type R<T> = Result<T, Error>;

struct Reader<'a> {
    b: &'a [u8],
    p: usize,
}

impl<'a> Reader<'a> {
    fn err<T>(&self, kind: ErrorKind) -> R<T> {
        Err(Error {
            offset: self.p,
            kind,
        })
    }
    fn take(&mut self, n: usize) -> R<&'a [u8]> {
        let Some(end) = self.p.checked_add(n) else {
            return self.err(ErrorKind::UnexpectedEof);
        };
        let Some(s) = self.b.get(self.p..end) else {
            return self.err(ErrorKind::UnexpectedEof);
        };
        self.p = end;
        Ok(s)
    }
    fn u8(&mut self) -> R<u8> {
        Ok(self.take(1)?[0])
    }
    fn i8(&mut self) -> R<i8> {
        Ok(self.take(1)?[0] as i8)
    }
    fn u16(&mut self) -> R<u16> {
        let s = self.take(2)?;
        Ok(u16::from_le_bytes([s[0], s[1]]))
    }
    fn i16(&mut self) -> R<i16> {
        Ok(self.u16()? as i16)
    }
    fn u32(&mut self) -> R<u32> {
        let s = self.take(4)?;
        Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }
    fn i32(&mut self) -> R<i32> {
        Ok(self.u32()? as i32)
    }
    fn i64(&mut self) -> R<i64> {
        let s = self.take(8)?;
        let mut a = [0u8; 8];
        a.copy_from_slice(s);
        Ok(i64::from_le_bytes(a))
    }
    fn f32(&mut self) -> R<f32> {
        let s = self.take(4)?;
        Ok(f32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }
    fn f64(&mut self) -> R<f64> {
        let s = self.take(8)?;
        let mut a = [0u8; 8];
        a.copy_from_slice(s);
        Ok(f64::from_le_bytes(a))
    }
    fn short(&mut self) -> R<Vec<u8>> {
        let n = self.u8()? as usize;
        Ok(self.take(n)?.to_vec())
    }
}

fn read_value(r: &mut Reader, t: u8, depth: usize) -> R<Value> {
    Ok(match t {
        0 => Value::Null,
        1 => {
            if depth >= MAX_DEPTH {
                return r.err(ErrorKind::MaxDepthExceeded);
            }
            let mut a = Vec::new();
            loop {
                if r.p >= r.b.len() {
                    return r.err(ErrorKind::UnexpectedEof);
                }
                if r.b[r.p] == 0 {
                    r.p += 1;
                    break;
                }
                let t2 = r.u8()?;
                a.push(read_value(r, t2, depth + 1)?);
            }
            Value::List(a)
        }
        2 => Value::Int8(r.i8()?),
        3 => Value::Int16(r.i16()?),
        4 => Value::Int32(r.i32()?),
        5 => {
            let s = r.take(10)?;
            let mut a = [0u8; 10];
            a.copy_from_slice(s);
            Value::Extended(a)
        }
        6 => Value::Str(r.short()?),
        7 => Value::Ident(r.short()?),
        8 => Value::False,
        9 => Value::True,
        10 => {
            let n = r.u32()? as usize;
            Value::Binary(r.take(n)?.to_vec())
        }
        11 => {
            let mut a = Vec::new();
            loop {
                let s = r.short()?;
                if s.is_empty() {
                    break;
                }
                a.push(s);
            }
            Value::Set(a)
        }
        12 => {
            let n = r.u32()? as usize;
            Value::LStr(r.take(n)?.to_vec())
        }
        13 => Value::Nil,
        14 => {
            if depth >= MAX_DEPTH {
                return r.err(ErrorKind::MaxDepthExceeded);
            }
            // Each item is 0x01 followed by a property list; 0x00 ends the collection.
            let mut items = Vec::new();
            loop {
                let b = r.u8()?;
                if b == 0 {
                    break;
                }
                if b != 1 {
                    return r.err(ErrorKind::UnknownValueType(b));
                }
                items.push(read_props(r, depth + 1)?);
            }
            Value::Collection(items)
        }
        15 => Value::Single(r.f32()?),
        16 => Value::Currency(r.i32()?),
        17 => Value::Date(r.f64()?),
        18 => {
            let n = r.u32()? as usize;
            let Some(byte_len) = n.checked_mul(2) else {
                return r.err(ErrorKind::UnexpectedEof);
            };
            let s = r.take(byte_len)?;
            Value::WStr(
                String::from_utf8_lossy(&s.chunks(2).map(|c| c[0]).collect::<Vec<u8>>())
                    .into_owned(),
            )
        }
        19 => Value::Int64(r.i64()?),
        20 => {
            let n = r.u32()? as usize;
            let s = r.take(n)?;
            Value::Utf8(String::from_utf8_lossy(s).into_owned())
        }
        21 => Value::Double(r.f64()?),
        other => return r.err(ErrorKind::UnknownValueType(other)),
    })
}

fn read_props(r: &mut Reader, depth: usize) -> R<Props> {
    let mut props = Props::new();
    loop {
        let name = r.short()?;
        if name.is_empty() {
            break;
        }
        let t = r.u8()?;
        props.push((name, read_value(r, t, depth)?));
    }
    Ok(props)
}

/// A parsed root component.
#[derive(Debug, Clone, PartialEq)]
pub struct Root {
    pub class: Vec<u8>,
    pub name: Vec<u8>,
    pub props: Props,
}

pub fn parse(bytes: &[u8]) -> R<Root> {
    let mut r = Reader { b: bytes, p: 0 };
    let sig = r.take(4)?;
    if sig != b"TPF0" {
        return r.err(ErrorKind::BadSignature);
    }
    let class = r.short()?;
    let name = r.short()?;
    let props = read_props(&mut r, 0)?;
    // The child list is a single 0x00 when the root has no children.
    if r.p >= bytes.len() {
        return r.err(ErrorKind::UnexpectedEof);
    }
    if bytes[r.p] != 0 {
        return r.err(ErrorKind::ChildrenNotSupported);
    }
    r.p += 1;
    if r.p != bytes.len() {
        return r.err(ErrorKind::TrailingBytes(bytes.len() - r.p));
    }
    Ok(Root { class, name, props })
}

fn write_short(out: &mut Vec<u8>, s: &[u8]) {
    out.push(s.len() as u8);
    out.extend_from_slice(s);
}

fn write_value(out: &mut Vec<u8>, v: &Value) {
    match v {
        Value::Null => out.push(0),
        Value::List(items) => {
            out.push(1);
            for it in items {
                write_value_tagged(out, it);
            }
            out.push(0);
        }
        Value::Int8(n) => {
            out.push(2);
            out.push(*n as u8);
        }
        Value::Int16(n) => {
            out.push(3);
            out.extend_from_slice(&n.to_le_bytes());
        }
        Value::Int32(n) => {
            out.push(4);
            out.extend_from_slice(&n.to_le_bytes());
        }
        Value::Extended(b) => {
            out.push(5);
            out.extend_from_slice(b);
        }
        Value::Str(s) => {
            out.push(6);
            write_short(out, s);
        }
        Value::Ident(s) => {
            out.push(7);
            write_short(out, s);
        }
        Value::False => out.push(8),
        Value::True => out.push(9),
        Value::Binary(b) => {
            out.push(10);
            out.extend_from_slice(&(b.len() as u32).to_le_bytes());
            out.extend_from_slice(b);
        }
        Value::Set(items) => {
            out.push(11);
            for s in items {
                write_short(out, s);
            }
            out.push(0);
        }
        Value::LStr(s) => {
            out.push(12);
            out.extend_from_slice(&(s.len() as u32).to_le_bytes());
            out.extend_from_slice(s);
        }
        Value::Nil => out.push(13),
        Value::Collection(items) => {
            out.push(14);
            for props in items {
                out.push(1);
                write_props(out, props);
            }
            out.push(0);
        }
        Value::Single(f) => {
            out.push(15);
            out.extend_from_slice(&f.to_le_bytes());
        }
        Value::Currency(n) => {
            out.push(16);
            out.extend_from_slice(&n.to_le_bytes());
        }
        Value::Date(f) => {
            out.push(17);
            out.extend_from_slice(&f.to_le_bytes());
        }
        Value::WStr(s) => {
            out.push(18);
            let units: Vec<u16> = s.encode_utf16().collect();
            out.extend_from_slice(&(units.len() as u32).to_le_bytes());
            for u in units {
                out.extend_from_slice(&u.to_le_bytes());
            }
        }
        Value::Int64(n) => {
            out.push(19);
            out.extend_from_slice(&n.to_le_bytes());
        }
        Value::Utf8(s) => {
            out.push(20);
            out.extend_from_slice(&(s.len() as u32).to_le_bytes());
            out.extend_from_slice(s.as_bytes());
        }
        Value::Double(f) => {
            out.push(21);
            out.extend_from_slice(&f.to_le_bytes());
        }
    }
}

fn write_value_tagged(out: &mut Vec<u8>, v: &Value) {
    write_value(out, v);
}

fn write_props(out: &mut Vec<u8>, props: &Props) {
    for (name, v) in props {
        write_short(out, name);
        write_value(out, v);
    }
    out.push(0);
}

pub fn encode(root: &Root) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"TPF0");
    write_short(&mut out, &root.class);
    write_short(&mut out, &root.name);
    write_props(&mut out, &root.props);
    out.push(0);
    out
}

fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|b| *b as char).collect()
}

pub fn as_i8(v: &Value) -> Option<i8> {
    match v {
        Value::Int8(n) => Some(*n),
        _ => None,
    }
}

pub fn as_i16(v: &Value) -> Option<i16> {
    match v {
        Value::Int16(n) => Some(*n),
        _ => None,
    }
}

pub fn as_i32(v: &Value) -> Option<i32> {
    match v {
        Value::Int32(n) => Some(*n),
        _ => None,
    }
}

pub fn as_bool(v: &Value) -> Option<bool> {
    match v {
        Value::True => Some(true),
        Value::False => Some(false),
        _ => None,
    }
}

pub fn as_string(v: &Value) -> Option<String> {
    match v {
        Value::Str(s) | Value::LStr(s) => Some(latin1(s)),
        Value::Utf8(s) => Some(s.clone()),
        Value::WStr(s) => Some(s.clone()),
        _ => None,
    }
}

pub fn as_ident(v: &Value) -> Option<Ident> {
    match v {
        Value::Ident(s) => Some(Ident(latin1(s))),
        _ => None,
    }
}

pub fn as_set(v: &Value) -> Option<Vec<String>> {
    match v {
        Value::Set(items) => Some(items.iter().map(|s| latin1(s)).collect()),
        _ => None,
    }
}

/// Picks the narrowest `vaString`/`vaLString`/`vaUTF8String` encoding that can
/// hold `s`, which is what Delphi's writer does.
pub fn encode_string(s: &String) -> Value {
    if s.chars().any(|c| c as u32 > 0xFF) {
        return Value::Utf8(s.clone());
    }
    let bytes: Vec<u8> = s.chars().map(|c| c as u8).collect();
    if bytes.len() <= 255 {
        Value::Str(bytes)
    } else {
        Value::LStr(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_a_flat_root() {
        let root = Root {
            class: b"TProgramSettings".to_vec(),
            name: Vec::new(),
            props: vec![
                (b"DelayBeforeCapture".to_vec(), Value::Int8(0)),
                (b"PreviewInEditor".to_vec(), Value::True),
                (b"SkinCutomColor".to_vec(), Value::Ident(b"clLime".to_vec())),
                (
                    b"CaptionFontStyle".to_vec(),
                    Value::Set(vec![b"fsBold".to_vec()]),
                ),
                (
                    b"TemplateListW".to_vec(),
                    encode_string(&"a\r\nb".to_string()),
                ),
            ],
        };
        let bytes = encode(&root);
        assert_eq!(parse(&bytes).unwrap(), root);
    }

    #[test]
    fn rejects_streams_with_children() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"TPF0");
        write_short(&mut bytes, b"TForm");
        write_short(&mut bytes, b"Form1");
        write_props(&mut bytes, &Props::new());
        write_short(&mut bytes, b"TPanel");
        write_short(&mut bytes, b"Panel1");
        write_props(&mut bytes, &Props::new());
        bytes.push(0);
        bytes.push(0);
        assert_eq!(
            parse(&bytes).unwrap_err().kind,
            ErrorKind::ChildrenNotSupported
        );
    }

    fn build_nested_lists(depth: usize) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(b"TPF0");
        write_short(&mut b, b"TProgramSettings");
        write_short(&mut b, b"");
        write_short(&mut b, b"P");
        b.resize(b.len() + depth, 1);
        b.resize(b.len() + depth, 0);
        b.push(0); // end props
        b.push(0); // empty children
        b
    }

    fn build_nested_collections(depth: usize) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(b"TPF0");
        write_short(&mut b, b"TProgramSettings");
        write_short(&mut b, b"");
        for _ in 0..depth {
            write_short(&mut b, b"C");
            b.push(14); // Value::Collection
            b.push(1); // item start
        }
        for _ in 0..depth {
            b.push(0); // end item props
            b.push(0); // end collection
        }
        b.push(0); // end root props
        b.push(0); // empty children
        b
    }

    #[test]
    fn rejects_deeply_nested_lists() {
        let bytes = build_nested_lists(256);
        assert_eq!(parse(&bytes).unwrap_err().kind, ErrorKind::MaxDepthExceeded);
    }

    #[test]
    fn rejects_deeply_nested_collections() {
        let bytes = build_nested_collections(256);
        assert_eq!(parse(&bytes).unwrap_err().kind, ErrorKind::MaxDepthExceeded);
    }

    #[test]
    fn enforces_exact_max_depth_boundary() {
        assert!(parse(&build_nested_lists(MAX_DEPTH)).is_ok());
        assert_eq!(
            parse(&build_nested_lists(MAX_DEPTH + 1)).unwrap_err().kind,
            ErrorKind::MaxDepthExceeded
        );

        assert!(parse(&build_nested_collections(MAX_DEPTH)).is_ok());
        assert_eq!(
            parse(&build_nested_collections(MAX_DEPTH + 1))
                .unwrap_err()
                .kind,
            ErrorKind::MaxDepthExceeded
        );
    }

    #[test]
    fn rejects_wstr_u32_max_length() {
        let mut b = Vec::new();
        b.extend_from_slice(b"TPF0");
        write_short(&mut b, b"TProgramSettings");
        write_short(&mut b, b"");
        write_short(&mut b, b"W");
        b.push(18); // Value::WStr
        b.extend_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(parse(&b).unwrap_err().kind, ErrorKind::UnexpectedEof);
    }

    #[test]
    fn reader_take_overflow_returns_unexpected_eof() {
        let mut r = Reader {
            b: &[1, 2, 3],
            p: 1,
        };
        assert_eq!(
            r.take(usize::MAX).unwrap_err().kind,
            ErrorKind::UnexpectedEof
        );
    }
}
