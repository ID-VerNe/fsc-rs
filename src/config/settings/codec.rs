use crate::config::tpf0::{
    as_bool, as_i16, as_i32, as_i8, as_ident, as_set, as_string, as_u32, encode_string, encode_u32,
    Ident, Value,
};

/// Bidirectional property codec for a typed `ProgramSettings` field.
pub trait PropCodec: Sized {
    fn decode_prop(v: &Value) -> Option<Self>;
    fn encode_prop(&self) -> Value;
}

impl PropCodec for String {
    fn decode_prop(v: &Value) -> Option<Self> {
        as_string(v)
    }

    fn encode_prop(&self) -> Value {
        encode_string(self)
    }
}

impl PropCodec for i8 {
    fn decode_prop(v: &Value) -> Option<Self> {
        as_i8(v)
    }

    fn encode_prop(&self) -> Value {
        Value::Int8(*self)
    }
}

impl PropCodec for i16 {
    fn decode_prop(v: &Value) -> Option<Self> {
        as_i16(v)
    }

    fn encode_prop(&self) -> Value {
        Value::Int16(*self)
    }
}

impl PropCodec for i32 {
    fn decode_prop(v: &Value) -> Option<Self> {
        as_i32(v)
    }

    fn encode_prop(&self) -> Value {
        Value::Int32(*self)
    }
}

impl PropCodec for u32 {
    fn decode_prop(v: &Value) -> Option<Self> {
        as_u32(v)
    }

    fn encode_prop(&self) -> Value {
        encode_u32(*self)
    }
}

impl PropCodec for bool {
    fn decode_prop(v: &Value) -> Option<Self> {
        as_bool(v)
    }

    fn encode_prop(&self) -> Value {
        if *self {
            Value::True
        } else {
            Value::False
        }
    }
}

impl PropCodec for Ident {
    fn decode_prop(v: &Value) -> Option<Self> {
        as_ident(v)
    }

    fn encode_prop(&self) -> Value {
        Value::Ident(self.0.as_bytes().to_vec())
    }
}

impl PropCodec for Vec<String> {
    fn decode_prop(v: &Value) -> Option<Self> {
        as_set(v)
    }

    fn encode_prop(&self) -> Value {
        Value::Set(self.iter().map(|s| s.as_bytes().to_vec()).collect())
    }
}
