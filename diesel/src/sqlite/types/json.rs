//! Support for JSON and JSONB values under SQLite.

use crate::deserialize::{self, FromSql};
use crate::serialize::{self, IsNull, Output, ToSql};
use crate::sql_types;
use crate::sqlite::{Sqlite, SqliteValue};
use alloc::boxed::Box;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

#[cfg(all(feature = "__sqlite-shared", feature = "serde_json"))]
impl FromSql<sql_types::Json, Sqlite> for serde_json::Value {
    fn from_sql(mut value: SqliteValue<'_, '_, '_>) -> deserialize::Result<Self> {
        serde_json::from_str(value.read_text()).map_err(|_| "Invalid Json".into())
    }
}

#[cfg(all(feature = "__sqlite-shared", feature = "serde_json"))]
impl ToSql<sql_types::Json, Sqlite> for serde_json::Value {
    fn to_sql<'b>(&'b self, out: &mut Output<'b, '_, Sqlite>) -> serialize::Result {
        out.set_value(serde_json::to_string(self)?);
        Ok(IsNull::No)
    }
}

#[cfg(all(feature = "__sqlite-shared", feature = "serde_json"))]
impl FromSql<sql_types::Jsonb, Sqlite> for serde_json::Value {
    fn from_sql(mut value: SqliteValue<'_, '_, '_>) -> deserialize::Result<Self> {
        use self::jsonb::*;

        let bytes = value.read_blob();

        if bytes.is_empty() {
            return Err("Empty blob cannot be decoded as JSONB".into());
        }

        // Read the JSONB value from the byte stream
        let (jsonb, size) = read_jsonb_value(bytes)?;
        if size == bytes.len() {
            Ok(jsonb)
        } else {
            Err("Payload contained more bytes than the encoded JSONB".into())
        }
    }
}

#[cfg(all(feature = "__sqlite-shared", feature = "serde_json"))]
impl ToSql<sql_types::Jsonb, Sqlite> for serde_json::Value {
    fn to_sql<'b>(&'b self, out: &mut Output<'b, '_, Sqlite>) -> serialize::Result {
        use self::jsonb::*;

        // Create a buffer to hold the binary JSONB encoding
        let mut buffer = Vec::new();

        // Write the JSON value into the buffer in JSONB format
        write_jsonb_value(self, &mut buffer)?;

        // Set the serialized binary data to the output
        out.set_value(buffer);

        Ok(IsNull::No)
    }
}

#[cfg(all(feature = "__sqlite-shared", feature = "serde_json"))]
mod jsonb {
    extern crate serde_json;

    use core::error::Error;

    use super::*;

    pub(super) const JSONB_NULL: u8 = 0x00;
    pub(super) const JSONB_TRUE: u8 = 0x01;
    pub(super) const JSONB_FALSE: u8 = 0x02;
    pub(super) const JSONB_INT: u8 = 0x03;
    pub(super) const JSONB_INT5: u8 = 0x04;
    pub(super) const JSONB_FLOAT: u8 = 0x05;
    pub(super) const JSONB_FLOAT5: u8 = 0x06;
    pub(super) const JSONB_TEXT: u8 = 0x07;
    pub(super) const JSONB_TEXTJ: u8 = 0x08;
    pub(super) const JSONB_TEXT5: u8 = 0x09;
    pub(super) const JSONB_TEXTRAW: u8 = 0x0A;
    pub(super) const JSONB_ARRAY: u8 = 0x0B;
    pub(super) const JSONB_OBJECT: u8 = 0x0C;

    #[derive(Debug)]
    struct JsonbHeader {
        element_type: u8,
        payload_size: usize,
        header_size: usize,
        total_size: usize,
    }

    // Helper function to read a JSONB value from the byte stream
    #[allow(unsafe_code)]
    pub(super) fn read_jsonb_value(
        bytes: &[u8],
    ) -> deserialize::Result<(serde_json::Value, usize)> {
        if bytes.is_empty() {
            return Err("Empty JSONB data".into());
        }
        let (global_header, mut global_value) = read_header_and_value(bytes)?;

        if global_value.is_array() || global_value.is_object() {
            // we need to use pointers here, as the borrow checker does not understand
            // that we only modify the last value in this stack. Given that we cannot
            // invalidate any pointer that's up in the stack
            let mut stack = vec![(
                &mut global_value as *mut serde_json::Value,
                global_header.payload_size,
            )];
            let mut payload = &bytes[global_header.header_size..];
            let mut total_read = 0;
            // we must use a loop based decoding approach here instead of the much simpler recursive implementation
            // as we otherwise run into stack overflows for deeply nested objects/arrays

            while total_read < global_header.payload_size {
                let Some((value, _size)) = stack.last().copied() else {
                    break;
                };
                let value = unsafe {
                    // SAFETY: The pointer was initialized before
                    // We we cannot invalidate the underlying object
                    &mut *value
                };

                if let serde_json::Value::Array(array) = value {
                    let (header, value) = read_header_and_value(payload)?;

                    array.push(value);
                    let last_ref = array.last_mut().expect("Pushed above");
                    let payload_size = if last_ref.is_object() || last_ref.is_array() {
                        stack.push((last_ref as *mut _, total_read + header.total_size));
                        header.header_size
                    } else {
                        header.total_size
                    };
                    total_read += payload_size;
                    if payload.len() > payload_size {
                        payload = &payload[payload_size..];
                    } else {
                        for (_, v) in stack {
                            if v != total_read {
                                return Err("Invalid size of payload declared".into());
                            }
                        }
                        break;
                    }
                } else if let serde_json::Value::Object(object) = value {
                    //       while total_read < payload_size {
                    let (key_header, key) = read_header_and_value(payload)?;
                    total_read += key_header.total_size;
                    let serde_json::Value::String(key) = key else {
                        return Err("Expected a string as object key".into());
                    };
                    if payload.len() > key_header.total_size {
                        payload = &payload[key_header.total_size..];
                    } else {
                        return Err("No value found for object".into());
                    }
                    let (value_header, value) = read_header_and_value(payload)?;
                    object.insert(key.clone(), value);
                    let last_ref = object.get_mut(&key).expect("We inserted it above");
                    let payload_size = if last_ref.is_object() || last_ref.is_array() {
                        stack.push((last_ref as *mut _, total_read + value_header.total_size));
                        value_header.header_size
                    } else {
                        value_header.total_size
                    };
                    total_read += payload_size;
                    if payload.len() > payload_size {
                        payload = &payload[payload_size..];
                    } else {
                        for (_, v) in stack {
                            if v != total_read {
                                return Err("Invalid size of payload declared".into());
                            }
                        }
                        break;
                    }
                } else {
                    unreachable!()
                }

                while let Some(v) = stack.last().map(|(_, v)| *v) {
                    if v > total_read {
                        break;
                    } else if v == total_read {
                        stack.pop();
                    } else {
                        return Err("Invalid size of payload declared".into());
                    }
                }
            }
        }
        Ok((global_value, global_header.total_size))
    }

    // This function decodes the jsonb header
    // and the value for non-composite values. For composite values like array and object
    // we only decode the "value header" and leave decoding
    // the actual child values to future calls
    fn read_header_and_value(
        bytes: &[u8],
    ) -> deserialize::Result<(JsonbHeader, serde_json::Value)> {
        let header = read_jsonb_value_header(bytes)?;
        let payload_bytes = &bytes[header.header_size..header.total_size];
        let value = match header.element_type {
            // sqlite writes a constant as a bare one byte header and refuses any other spelling
            JSONB_NULL | JSONB_TRUE | JSONB_FALSE if header.total_size != 1 => {
                Err("Invalid JSONB data: a constant must be a single byte".into())
            }
            JSONB_NULL => Ok(serde_json::Value::Null),
            JSONB_TRUE => Ok(serde_json::Value::Bool(true)),
            JSONB_FALSE => Ok(serde_json::Value::Bool(false)),
            JSONB_INT => read_jsonb_int(payload_bytes, header.payload_size),
            JSONB_INT5 => Err("INT5 is not supported".into()),
            JSONB_FLOAT => read_jsonb_float(payload_bytes, header.payload_size),
            JSONB_FLOAT5 => Err("FLOAT5 is not supported".into()),
            JSONB_TEXT => read_jsonb_text(payload_bytes, header.payload_size),
            JSONB_TEXTJ => read_jsonb_textj(payload_bytes, header.payload_size),
            JSONB_TEXTRAW => read_jsonb_text(payload_bytes, header.payload_size),
            JSONB_TEXT5 => Err("TEXT5 is not supported".into()),
            JSONB_ARRAY => Ok(serde_json::Value::Array(alloc::vec::Vec::new())),
            JSONB_OBJECT => Ok(serde_json::Value::Object(serde_json::Map::new())),
            _ => Err(alloc::format!(
                "Unsupported or reserved JSONB type: {}",
                header.element_type
            )
            .into()),
        }?;
        Ok((header, value))
    }

    fn read_jsonb_value_header(bytes: &[u8]) -> deserialize::Result<JsonbHeader> {
        let first_byte = bytes[0];
        let element_type = first_byte & 0x0F;
        let size_hint = (first_byte & 0xF0) >> 4;
        let (payload_size, header_size): (usize, usize) = match size_hint {
            0x00..=0x0B => (size_hint as usize, 1), // Payload size is directly in the upper nibble
            0x0C => {
                if bytes.len() < 2 {
                    return Err("Invalid JSONB data: insufficient bytes for payload size".into());
                }
                (bytes[1] as usize, 2) // 1 additional byte for payload size
            }
            0x0D => {
                if bytes.len() < 3 {
                    return Err("Invalid JSONB data: insufficient bytes for payload size".into());
                }
                (u16::from_be_bytes([bytes[1], bytes[2]]) as usize, 3) // 2 additional bytes
            }
            0x0E => {
                if bytes.len() < 5 {
                    return Err("Invalid JSONB data: insufficient bytes for payload size".into());
                }
                (
                    u32::from_be_bytes([bytes[1], bytes[2], bytes[3], bytes[4]]) as usize,
                    5,
                ) // 4 additional bytes
            }
            0x0F => {
                if bytes.len() < 9 {
                    return Err("Invalid JSONB data: insufficient bytes for payload size".into());
                }
                (
                    usize::try_from(u64::from_be_bytes([
                        bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
                        bytes[8],
                    ]))
                    .map_err(Box::new)?,
                    9,
                ) // 8 additional bytes
            }
            _ => return Err("Invalid payload size hint".into()),
        };
        let total_size = header_size
            .checked_add(payload_size)
            .ok_or("The provided payload size overflows usize")?;
        if bytes.len() < total_size {
            return Err(alloc::format!(
                "Invalid JSONB data: insufficient bytes for value of type {}, expected {} bytes, got {}",
                element_type,
                total_size,
                bytes.len()
            )
            .into());
        }

        Ok(JsonbHeader {
            element_type,
            payload_size,
            header_size,
            total_size,
        })
    }

    // Read a JSON integer in canonical format (INT)
    pub(super) fn read_jsonb_int(
        bytes: &[u8],
        payload_size: usize,
    ) -> deserialize::Result<serde_json::Value> {
        // Ensure the bytes are at least as large as the payload size
        if bytes.len() < payload_size {
            return Err(alloc::format!(
                "Expected payload of size {}, but got {}",
                payload_size,
                bytes.len()
            )
            .into());
        }

        // Read only the number of bytes specified by the payload size
        let int_str = core::str::from_utf8(bytes).map_err(|_| "Invalid ASCII in JSONB integer")?;
        // An INT payload is integer text, so fractional and exponent forms are malformed.
        // `serde_json` reports a non-finite `1e999` as neither float nor integer.
        if int_str.contains(['.', 'e', 'E']) {
            return Err("Failed to parse JSONB integer".into());
        }
        // `-0` is the one integer text `serde_json` turns into a float, and a signed
        // zero only carries meaning for floats, so decode the integer it denotes.
        if int_str == "-0" {
            return Ok(serde_json::Value::Number(serde_json::Number::from(0)));
        }
        let int_value = serde_json::from_str(int_str)
            .map_err(|_| "Failed to parse JSONB")
            .and_then(|v: serde_json::Value| {
                // Without `arbitrary_precision` an integer wider than 64 bits parses as
                // a lossy float, which must not pass as the stored value.
                (v.is_number() && !v.is_f64())
                    .then_some(v)
                    .ok_or("Failed to parse JSONB integer")
            })?;

        Ok(int_value)
    }

    // Read a JSON float in canonical format (FLOAT)
    pub(super) fn read_jsonb_float(
        bytes: &[u8],
        payload_size: usize,
    ) -> deserialize::Result<serde_json::Value> {
        if bytes.len() < payload_size {
            return Err(alloc::format!(
                "Expected payload of size {}, but got {}",
                payload_size,
                bytes.len()
            )
            .into());
        }

        let float_str = core::str::from_utf8(bytes).map_err(|_| "Invalid UTF-8 in JSONB float")?;
        let float_value = serde_json::from_str(float_str)
            .map_err(|_| "Failed to parse JSONB")
            .and_then(|v: serde_json::Value| {
                v.is_f64()
                    .then_some(v)
                    .ok_or("Failed to parse JSONB number")
            })?;

        Ok(float_value)
    }

    // Read a JSON string
    pub(super) fn read_jsonb_text(
        bytes: &[u8],
        payload_size: usize,
    ) -> deserialize::Result<serde_json::Value> {
        if bytes.len() < payload_size {
            return Err(alloc::format!(
                "Expected payload of size {}, but got {}",
                payload_size,
                bytes.len()
            )
            .into());
        }

        let text = core::str::from_utf8(bytes).map_err(|_| "Invalid UTF-8 in JSONB string")?;
        Ok(serde_json::Value::String(text.to_string()))
    }

    pub(super) fn read_jsonb_textj(
        bytes: &[u8],
        payload_size: usize,
    ) -> deserialize::Result<serde_json::Value> {
        if bytes.len() < payload_size {
            return Err(alloc::format!(
                "Expected payload of size {}, but got {}",
                payload_size,
                bytes.len()
            )
            .into());
        }

        let text = core::str::from_utf8(bytes).map_err(|_| "Invalid UTF-8 in JSONB string")?;

        // Unescape JSON escape sequences (e.g., "\n", "\u0020")
        let unescaped_text = serde_json::from_str(&alloc::format!("\"{text}\""))
            .map_err(|_| "Failed to parse JSON-escaped text in TEXTJ")?;

        Ok(unescaped_text)
    }

    pub(super) fn write_jsonb_header(
        buffer: &mut Vec<u8>,
        element_type: u8,
        payload_size: usize,
    ) -> serialize::Result {
        // Check if payload size exceeds the maximum allowed size
        if payload_size > 2_147_483_647 {
            return Err("Payload size exceeds the maximum allowed size of 2GB".into());
        }

        if payload_size <= 0x0B {
            // Small payloads, 0 additional byte for size
            buffer.push(
                ((u8::try_from(payload_size).map_err(|e| e.to_string())?) << 4) | element_type,
            );
        } else if payload_size <= 0xFF {
            // Medium payloads, 1 additional byte for size
            buffer.extend_from_slice(&[
                (0x0C << 4) | element_type,
                u8::try_from(payload_size).map_err(|e| e.to_string())?,
            ]);
        } else if payload_size <= 0xFFFF {
            // Larger payloads, 2 additional bytes for size
            buffer.push((0x0D << 4) | element_type);
            buffer.extend_from_slice(
                &(u16::try_from(payload_size).map_err(|e| e.to_string())?).to_be_bytes(),
            );
        } else {
            // Very large payloads, 4 additional bytes for size (up to 2 GiB)
            buffer.push((0x0E << 4) | element_type);
            buffer.extend_from_slice(
                &(u32::try_from(payload_size).map_err(|e| e.to_string())?).to_be_bytes(),
            );
        };

        Ok(IsNull::No)
    }

    fn jsonb_header_size(payload_size: usize) -> Result<usize, Box<dyn Error + Send + Sync>> {
        if payload_size > 2_147_483_647 {
            return Err("Payload size exceeds the maximum allowed size of 2GB".into());
        }
        if payload_size <= 0x0B {
            Ok(1)
        } else if payload_size <= 0xFF {
            Ok(2)
        } else if payload_size <= 0xFFFF {
            Ok(3)
        } else {
            Ok(5)
        }
    }

    /// Serialise a JSON number to its text representation (the payload written to the JSONB buffer).
    /// Returned by value so callers can reuse it for both size calculation and the write pass,
    /// avoiding double formatting.
    fn number_to_text(n: &serde_json::Value) -> alloc::string::String {
        n.to_string()
    }

    fn jsonb_number_size(n: &serde_json::Value) -> Result<usize, Box<dyn Error + Send + Sync>> {
        let n_str = number_to_text(n);
        Ok(jsonb_header_size(n_str.len())? + n_str.len())
    }

    /// Returns `true` if the string must be emitted as TEXTJ (JSON-escaped).
    /// The scan matches what SQLite's own `jsonb()` requires: bytes below 0x20
    /// (ASCII controls), `"`, and `\` need escaping; nothing above 0x1F is
    /// escaped by JSON, so `char::is_control` would be incorrect here.
    fn needs_textj(s: &str) -> bool {
        s.bytes().any(|b| b < 0x20 || b == b'"' || b == b'\\')
    }

    fn jsonb_string_size(s: &str) -> Result<usize, Box<dyn Error + Send + Sync>> {
        let payload_size = if needs_textj(s) {
            let escaped_string =
                serde_json::to_string(&s).map_err(|_| "Failed to serialize string for TEXTJ")?;
            escaped_string.len() - 2 // strip surrounding quotes
        } else {
            s.len()
        };
        Ok(jsonb_header_size(payload_size)? + payload_size)
    }

    fn primitive_jsonb_size(
        value: &serde_json::Value,
    ) -> Result<usize, Box<dyn Error + Send + Sync>> {
        if value.is_null() || value.is_boolean() {
            Ok(1)
        } else if value.is_number() {
            jsonb_number_size(value)
        } else if let Some(s) = value.as_str() {
            jsonb_string_size(s)
        } else {
            Err("Unsupported JSONB value type".into())
        }
    }

    fn write_primitive_jsonb_value(
        buffer: &mut Vec<u8>,
        value: &serde_json::Value,
    ) -> serialize::Result {
        if value.is_null() {
            write_jsonb_null(buffer)?;
        } else if let Some(b) = value.as_bool() {
            write_jsonb_bool(b, buffer)?;
        } else if value.is_number() {
            write_jsonb_number(value, buffer)?;
        } else if let Some(s) = value.as_str() {
            write_jsonb_string(s, buffer)?;
        } else {
            return Err("Unsupported JSONB value type".into());
        }
        Ok(IsNull::No)
    }

    enum SizeCalcFrame<'a> {
        Array {
            container_idx: usize,
            values: &'a [serde_json::Value],
            payload_size: usize,
        },
        Object {
            container_idx: usize,
            object: &'a serde_json::value::Map<String, serde_json::Value>,
            keys: serde_json::map::Keys<'a>,
            payload_size: usize,
        },
    }

    enum WriteFrame<'a> {
        Array(&'a [serde_json::Value]),
        Object {
            object: &'a serde_json::value::Map<String, serde_json::Value>,
            keys: serde_json::map::Keys<'a>,
        },
    }

    // Helper function to write a JSON value into a JSONB binary format

    /// Called when a container (array or object) has been fully processed in the size-calc pass.
    /// Records the container's payload size in `sizes`, computes its total encoded size, and
    /// bubbles that total up to the parent frame's `payload_size` accumulator.
    fn finalize_container_size(
        container_idx: usize,
        payload_size: usize,
        sizes: &mut [usize],
        parent_stack: &mut Vec<SizeCalcFrame<'_>>,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        sizes[container_idx] = payload_size;
        let total_size = jsonb_header_size(payload_size)? + payload_size;
        if let Some(parent) = parent_stack.last_mut() {
            match parent {
                SizeCalcFrame::Array {
                    payload_size: parent_size,
                    ..
                }
                | SizeCalcFrame::Object {
                    payload_size: parent_size,
                    ..
                } => {
                    *parent_size += total_size;
                }
            }
        }
        Ok(())
    }

    /// Called in the write pass when a child value is a nested container.
    /// Writes the container's JSONB header (using the pre-computed payload size from `sizes`)
    /// and pushes the appropriate `WriteFrame` onto `write_stack` so its children are processed.
    fn push_container_write_frame<'a>(
        child_val: &'a serde_json::Value,
        buffer: &mut Vec<u8>,
        sizes: &[usize],
        container_idx: &mut usize,
        write_stack: &mut Vec<WriteFrame<'a>>,
    ) -> serialize::Result {
        if let Some(arr) = child_val.as_array() {
            let payload_size = sizes[*container_idx];
            *container_idx += 1;
            write_jsonb_header(buffer, JSONB_ARRAY, payload_size)?;
            write_stack.push(WriteFrame::Array(arr.as_slice()));
        } else if let Some(obj) = child_val.as_object() {
            let payload_size = sizes[*container_idx];
            *container_idx += 1;
            write_jsonb_header(buffer, JSONB_OBJECT, payload_size)?;
            write_stack.push(WriteFrame::Object {
                object: obj,
                keys: obj.keys(),
            });
        } else {
            write_primitive_jsonb_value(buffer, child_val)?;
        }
        Ok(IsNull::No)
    }

    pub(super) fn write_jsonb_value(
        value: &serde_json::Value,
        buffer: &mut Vec<u8>,
    ) -> serialize::Result {
        if !value.is_array() && !value.is_object() {
            write_primitive_jsonb_value(buffer, value)?;
            return Ok(IsNull::No);
        }

        // Pass 1: iteratively calculate the encoded size of each nested array/object
        let mut container_payload_sizes = Vec::new();
        let mut size_stack = Vec::new();

        if let Some(arr) = value.as_array() {
            container_payload_sizes.push(0);
            size_stack.push(SizeCalcFrame::Array {
                container_idx: 0,
                values: arr.as_slice(),
                payload_size: 0,
            });
        } else if let Some(obj) = value.as_object() {
            container_payload_sizes.push(0);
            size_stack.push(SizeCalcFrame::Object {
                container_idx: 0,
                object: obj,
                keys: obj.keys(),
                payload_size: 0,
            });
        }

        while let Some(frame) = size_stack.pop() {
            match frame {
                SizeCalcFrame::Array {
                    container_idx,
                    values,
                    mut payload_size,
                } => {
                    if let Some((first, rest)) = values.split_first() {
                        if let Some(arr) = first.as_array() {
                            size_stack.push(SizeCalcFrame::Array {
                                container_idx,
                                values: rest,
                                payload_size,
                            });
                            let child_idx = container_payload_sizes.len();
                            container_payload_sizes.push(0);
                            size_stack.push(SizeCalcFrame::Array {
                                container_idx: child_idx,
                                values: arr.as_slice(),
                                payload_size: 0,
                            });
                        } else if let Some(obj) = first.as_object() {
                            size_stack.push(SizeCalcFrame::Array {
                                container_idx,
                                values: rest,
                                payload_size,
                            });
                            let child_idx = container_payload_sizes.len();
                            container_payload_sizes.push(0);
                            size_stack.push(SizeCalcFrame::Object {
                                container_idx: child_idx,
                                object: obj,
                                keys: obj.keys(),
                                payload_size: 0,
                            });
                        } else {
                            let elem_size = primitive_jsonb_size(first)?;
                            payload_size += elem_size;
                            size_stack.push(SizeCalcFrame::Array {
                                container_idx,
                                values: rest,
                                payload_size,
                            });
                        }
                    } else {
                        finalize_container_size(
                            container_idx,
                            payload_size,
                            &mut container_payload_sizes,
                            &mut size_stack,
                        )?;
                    }
                }
                SizeCalcFrame::Object {
                    container_idx,
                    object,
                    mut keys,
                    mut payload_size,
                } => {
                    if let Some(key) = keys.next() {
                        let child_val = object
                            .get(key)
                            .ok_or_else(|| format!("Missing value for object key: `{key}`"))?;
                        let key_size = jsonb_string_size(key)?;
                        payload_size += key_size;

                        if let Some(arr) = child_val.as_array() {
                            size_stack.push(SizeCalcFrame::Object {
                                container_idx,
                                object,
                                keys,
                                payload_size,
                            });
                            let child_idx = container_payload_sizes.len();
                            container_payload_sizes.push(0);
                            size_stack.push(SizeCalcFrame::Array {
                                container_idx: child_idx,
                                values: arr.as_slice(),
                                payload_size: 0,
                            });
                        } else if let Some(obj) = child_val.as_object() {
                            size_stack.push(SizeCalcFrame::Object {
                                container_idx,
                                object,
                                keys,
                                payload_size,
                            });
                            let child_idx = container_payload_sizes.len();
                            container_payload_sizes.push(0);
                            size_stack.push(SizeCalcFrame::Object {
                                container_idx: child_idx,
                                object: obj,
                                keys: obj.keys(),
                                payload_size: 0,
                            });
                        } else {
                            let val_size = primitive_jsonb_size(child_val)?;
                            payload_size += val_size;
                            size_stack.push(SizeCalcFrame::Object {
                                container_idx,
                                object,
                                keys,
                                payload_size,
                            });
                        }
                    } else {
                        finalize_container_size(
                            container_idx,
                            payload_size,
                            &mut container_payload_sizes,
                            &mut size_stack,
                        )?;
                    }
                }
            }
        }

        // Pre-reserve capacity in destination buffer based on computed root total size
        let root_payload_size = container_payload_sizes[0];
        let root_total_size = jsonb_header_size(root_payload_size)? + root_payload_size;
        buffer.reserve(root_total_size);

        // Pass 2: write headers and values in one go to the output buffer
        let mut container_idx = 0;
        let mut write_stack = Vec::new();

        if let Some(arr) = value.as_array() {
            let payload_size = container_payload_sizes[container_idx];
            container_idx += 1;
            write_jsonb_header(buffer, JSONB_ARRAY, payload_size)?;
            write_stack.push(WriteFrame::Array(arr.as_slice()));
        } else if let Some(obj) = value.as_object() {
            let payload_size = container_payload_sizes[container_idx];
            container_idx += 1;
            write_jsonb_header(buffer, JSONB_OBJECT, payload_size)?;
            write_stack.push(WriteFrame::Object {
                object: obj,
                keys: obj.keys(),
            });
        }

        while let Some(frame) = write_stack.pop() {
            match frame {
                WriteFrame::Array(values) => {
                    if let Some((first, rest)) = values.split_first() {
                        write_stack.push(WriteFrame::Array(rest));
                        push_container_write_frame(
                            first,
                            buffer,
                            &container_payload_sizes,
                            &mut container_idx,
                            &mut write_stack,
                        )?;
                    }
                }
                WriteFrame::Object { object, mut keys } => {
                    if let Some(key) = keys.next() {
                        let child_val = object
                            .get(key)
                            .ok_or_else(|| format!("Missing value for object key: `{key}`"))?;
                        write_jsonb_string(key, buffer)?;
                        write_stack.push(WriteFrame::Object { object, keys });
                        push_container_write_frame(
                            child_val,
                            buffer,
                            &container_payload_sizes,
                            &mut container_idx,
                            &mut write_stack,
                        )?;
                    }
                }
            }
        }

        Ok(IsNull::No)
    }

    // Write a JSON null
    pub(super) fn write_jsonb_null(buffer: &mut Vec<u8>) -> serialize::Result {
        write_jsonb_header(buffer, JSONB_NULL, 0x0)?;
        Ok(IsNull::No)
    }

    // Write a JSON boolean
    pub(super) fn write_jsonb_bool(b: bool, buffer: &mut Vec<u8>) -> serialize::Result {
        // Use the constants for true and false
        write_jsonb_header(buffer, if b { JSONB_TRUE } else { JSONB_FALSE }, 0x0)?;
        Ok(IsNull::No)
    }

    // Write a JSON number (integers and floats)
    pub(super) fn write_jsonb_number(
        n: &serde_json::Value,
        buffer: &mut Vec<u8>,
    ) -> serialize::Result {
        let n = number_to_text(n);
        let tpe = if n
            .char_indices()
            .any(|(idx, c)| !(c.is_ascii_digit() || (idx == 0 && (c == '-' || c == '+'))))
        {
            JSONB_FLOAT
        } else {
            JSONB_INT
        };
        write_jsonb_header(buffer, tpe, n.len())?;

        // Write the ASCII text representation of the integer/float as the payload
        buffer.extend_from_slice(n.as_bytes());

        Ok(IsNull::No)
    }

    pub(super) fn write_jsonb_string(s: &str, buffer: &mut Vec<u8>) -> serialize::Result {
        if needs_textj(s) {
            write_jsonb_textj(s, buffer)
        } else {
            write_jsonb_header(buffer, JSONB_TEXT, s.len())?;
            buffer.extend_from_slice(s.as_bytes());
            Ok(IsNull::No)
        }
    }

    pub(super) fn write_jsonb_textj(s: &str, buffer: &mut Vec<u8>) -> serialize::Result {
        // Escape the string for JSON (e.g., \\n, \\uXXXX); &s coerces to &str
        let escaped_string =
            serde_json::to_string(&s).map_err(|_| "Failed to serialize string for TEXTJ")?;

        let escaped_string = &escaped_string[1..escaped_string.len() - 1];

        write_jsonb_header(buffer, JSONB_TEXTJ, escaped_string.len())?;

        buffer.extend_from_slice(escaped_string.as_bytes());

        Ok(IsNull::No)
    }
}

#[cfg(test)]
#[cfg(all(feature = "__sqlite-shared", feature = "serde_json"))]
mod tests {
    use super::jsonb::*;
    use super::*;
    #[cfg(not(miri))] // ffi call
    use crate::ExpressionMethods;
    #[cfg(not(miri))] // ffi call
    use crate::dsl::json_valid_with_flags;
    #[cfg(not(miri))] // ffi call
    use crate::query_dsl::RunQueryDsl;
    #[cfg(not(miri))] // ffi call
    use crate::sqlite::JsonValidFlag;
    #[cfg(not(miri))] // ffi call
    use crate::test_helpers::connection;
    use crate::util::format_error;
    #[cfg(not(miri))] // ffi call
    use crate::{IntoSql, dsl::sql};
    use serde_json::{Value, json};
    use sql_types::{Json, Jsonb};

    // Helper function to create the correct JsonbHeader based on the payload size
    pub(super) fn create_jsonb_header(
        element_type: u8,
        payload_size: usize,
    ) -> Result<Vec<u8>, Box<dyn core::error::Error + Send + Sync>> {
        let mut buffer = Vec::new();
        jsonb::write_jsonb_header(&mut buffer, element_type, payload_size)?;
        Ok(buffer)
    }

    fn value_with_payload(element_type: u8, payload: &[u8]) -> Vec<u8> {
        let mut buffer = create_jsonb_header(element_type, payload.len()).unwrap();
        buffer.extend_from_slice(payload);
        buffer
    }

    #[diesel_test_helper::test]
    fn regression_a_constant_reads_its_declared_size() {
        let blobs: Vec<Vec<u8>> = vec![
            value_with_payload(JSONB_NULL, &[0x0D, 0x00, 0xF3]), // null, inline size 3
            value_with_payload(JSONB_TRUE, b"1.5"),              // true, inline size 3
            value_with_payload(JSONB_NULL, &[0x00]),             // null, inline size 1
            value_with_payload(JSONB_TRUE, &[0x08]),             // true, inline size 1
            value_with_payload(JSONB_FALSE, &[0xFF]),            // false, inline size 1
            // not buildable with create_jsonb_header because the writer takes the narrowest size spelling
            vec![0xC0, 0x00], // null, two byte header
            vec![0xC1, 0x00], // true, two byte header
            {
                // array holding a two byte true
                let mut blob = create_jsonb_header(JSONB_ARRAY, 2).unwrap();
                blob.extend_from_slice(&[0xC1, 0x00]);
                blob
            },
            {
                // object holding one
                let mut blob = create_jsonb_header(JSONB_OBJECT, 4).unwrap();
                blob.extend(create_jsonb_header(JSONB_TEXT, 1).unwrap());
                blob.extend_from_slice(b"a");
                blob.extend_from_slice(&[0xC1, 0x00]);
                blob
            },
        ];
        for blob in blobs {
            let blob: &[u8] = &blob;
            assert!(
                read_jsonb_value(blob).is_err(),
                "{blob:02X?} decoded to {:?}",
                read_jsonb_value(blob).map(|value| value.0)
            );
        }

        // the one byte spelling sqlite writes
        let mut blob = create_jsonb_header(JSONB_ARRAY, 2).unwrap();
        blob.extend(create_jsonb_header(JSONB_TRUE, 0).unwrap());
        blob.extend(create_jsonb_header(JSONB_NULL, 0).unwrap());
        assert_eq!(read_jsonb_value(&blob).unwrap().0, json!([true, null]));
    }

    #[diesel_test_helper::test]
    #[cfg(not(miri))] // ffi call
    fn regression_json_text_float_survives_a_round_trip() {
        let conn = &mut connection();
        for float in [
            8.829872855928286e-308f64,
            -0.20221894534048165,
            1.7383394626966921e-307,
            6.178787134922198e305,
        ] {
            let value = json!(float);
            let text = diesel::select(sql::<sql_types::Text>("").bind::<sql_types::Json, _>(value))
                .get_result::<String>(conn)
                .unwrap();
            let back = diesel::select(sql::<sql_types::Json>("").bind::<sql_types::Text, _>(text))
                .get_result::<Value>(conn)
                .unwrap();
            assert_eq!(back.as_f64().map(f64::to_bits), Some(float.to_bits()));
        }
    }

    #[diesel_test_helper::test]
    #[cfg(not(miri))] // ffi call
    fn regression_float_keeps_its_bits_through_the_writers_text() {
        let conn = &mut connection();
        let mut assert_roundtrip = |value: Value| {
            let expected = value.as_f64().unwrap();
            let blob = diesel::select(sql::<sql_types::Binary>("").bind::<Jsonb, _>(value))
                .get_result::<Vec<u8>>(conn)
                .unwrap();
            let back = diesel::select(sql::<Jsonb>("").bind::<sql_types::Binary, _>(blob))
                .get_result::<Value>(conn)
                .unwrap();
            assert_eq!(
                back.as_f64().unwrap().to_bits(),
                expected.to_bits(),
                "{expected:?} came back as {back}"
            );
        };

        // parsed from text, so `serde_json` chose the double
        assert_roundtrip(serde_json::from_str("-922333372720360.5975808").unwrap());

        for f in [
            // these drift without `float_roundtrip`
            -0.20221894534048165,
            6.178787134922198e305,
            -5.276099561814224e214,
            3.587959730897931e-246,
            9.136353238902674e-45,
            2.4261860608815182e-160,
            -2.5496151068102186e-175,
            5.0513463356317975e-231,
            // exact already, must stay exact
            0.1,
            1e-7,
            5e-324,
            -0.0,
            f64::MAX,
            f64::MIN_POSITIVE,
        ] {
            assert_roundtrip(json!(f));
        }
    }

    #[diesel_test_helper::test]
    fn regression_every_float_text_reads_back_as_the_same_double() {
        let mut drifted = Vec::new();
        let mut check = |bits: u64| {
            let f = f64::from_bits(bits);
            if !f.is_finite() {
                return;
            }
            let mut buffer = Vec::new();
            write_jsonb_number(&json!(f), &mut buffer).unwrap();
            let back = read_jsonb_value(&buffer).unwrap().0;
            if back.as_f64().map(f64::to_bits) != Some(bits) {
                drifted.push(alloc::format!("{bits:#018x} {f:?} -> {back}"));
            }
        };

        for exponent in [0, 1, 2, 512, 1021, 1022, 1023, 1024, 1075, 2045, 2046] {
            for mantissa in [0, 1, 2, 1 << 26, 1 << 51, (1 << 52) - 2, (1 << 52) - 1] {
                for sign in [0, 1u64 << 63] {
                    check(sign | (exponent << 52) | mantissa);
                }
            }
        }

        // the doubles either side of the text-parsed witness
        let witness = serde_json::from_str::<Value>("-922333372720360.5975808")
            .unwrap()
            .as_f64()
            .unwrap()
            .to_bits();
        for bits in witness - 2..=witness + 2 {
            check(bits);
        }

        // deterministic bit-pattern sweep
        let mut state: u64 = 0x2545F4914F6CDD1D;
        for _ in 0..256 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            check(state);
        }

        assert!(
            drifted.is_empty(),
            "{} floats drifted, first {:?}",
            drifted.len(),
            &drifted[..drifted.len().min(4)]
        );
    }

    #[diesel_test_helper::test]
    #[cfg(not(miri))] // ffi call
    fn every_jsonb_number_is_written_valid_and_round_trips() {
        let conn = &mut connection();

        // `1 << 63` is `i64::MAX + 1`, `1e21` is where Rust switches to exponent
        // notation, and an exponent without a fraction digit carries no `.`.
        let numbers = [
            (json!(0), JSONB_INT),
            (json!(1), JSONB_INT),
            (json!(-1), JSONB_INT),
            (json!(-5), JSONB_INT),
            (json!(u64::from(u32::MAX)), JSONB_INT),
            (json!(i64::MAX), JSONB_INT),
            (json!(i64::MIN), JSONB_INT),
            (json!(1u64 << 63), JSONB_INT),
            (json!(u64::MAX), JSONB_INT),
            (json!(3.0), JSONB_FLOAT),
            (json!(-0.0), JSONB_FLOAT),
            (json!(-2.5), JSONB_FLOAT),
            (json!(1e-7), JSONB_FLOAT),
            (json!(1e300), JSONB_FLOAT),
            (json!(-1e300), JSONB_FLOAT),
            (json!(1.5e300), JSONB_FLOAT),
            (json!(1e21), JSONB_FLOAT),
            (json!(f64::MIN), JSONB_FLOAT),
            (json!(f64::MAX), JSONB_FLOAT),
            (json!(f64::MIN_POSITIVE), JSONB_FLOAT),
        ];

        for (value, element_type) in numbers {
            let blob = diesel::select(sql::<sql_types::Binary>("").bind::<Jsonb, _>(value.clone()))
                .get_result::<Vec<u8>>(conn)
                .unwrap();
            assert_eq!(
                blob[0] & 0x0F,
                element_type,
                "{value} was written with the wrong element type: {blob:02X?}"
            );
            let valid = diesel::select(json_valid_with_flags::<sql_types::Binary, _, _>(
                blob.as_slice(),
                JsonValidFlag::JsonbStrict,
            ))
            .get_result::<bool>(conn)
            .unwrap();
            assert!(
                valid,
                "sqlite rejects the blob written for {value}: {blob:02X?}"
            );
            let back = diesel::select(sql::<Jsonb>("").bind::<sql_types::Binary, _>(blob.clone()))
                .get_result::<Value>(conn)
                .unwrap_or_else(|error| panic!("{value} does not read back: {error}"));
            assert_eq!(back, value, "{blob:02X?}");
        }
    }

    // asserts a written blob is well formed to sqlite and reads back unchanged
    #[cfg(not(miri))] // ffi call
    fn jsonb_survives(conn: &mut crate::SqliteConnection, value: &Value) -> Result<(), String> {
        let blob = diesel::select(sql::<sql_types::Binary>("").bind::<Jsonb, _>(value.clone()))
            .get_result::<Vec<u8>>(conn)
            .unwrap();
        let valid = diesel::select(json_valid_with_flags::<sql_types::Binary, _, _>(
            blob.as_slice(),
            JsonValidFlag::JsonbStrict,
        ))
        .get_result::<bool>(conn)
        .unwrap();
        let back = diesel::select(sql::<Jsonb>("").bind::<sql_types::Binary, _>(blob.clone()))
            .get_result::<Value>(conn);
        if !valid {
            return Err(alloc::format!(
                "sqlite calls {value} malformed as {blob:02X?}"
            ));
        }
        match back {
            Ok(ref back) if back == value => Ok(()),
            Ok(back) => Err(alloc::format!("{value} came back as {back}")),
            Err(e) => Err(alloc::format!("{value} came back as {e}")),
        }
    }

    #[diesel_test_helper::test]
    #[cfg(not(miri))] // ffi call
    fn regression_string_needing_an_escape_is_written_valid() {
        let conn = &mut connection();
        for value in [
            json!(r#"a"b"#),
            json!(r#"a\b"#),
            json!(r#"a"\b"#),
            json!(r#"""#),
            json!(r#"\"#),
            json!(r#"\""#),
            json!(r#""leading"#),
            json!(r#"trailing""#),
            json!(r#"aaaaaaaaaaaa"bbbbbbbbbbbb"#),
            json!({ "k": r#"a"b"# }),
            json!([r#"a\b"#]),
            json!({ r#"a"b"#: 1 }),
            json!(""),
            json!("abc"),
            json!("a\nb"),
            json!("a\"\nb"),
        ] {
            jsonb_survives(conn, &value).unwrap_or_else(|e| panic!("{e}"));
        }
    }

    #[diesel_test_helper::test]
    fn test_write_jsonb_number_classifies_by_integer_text() {
        // `serde_json` writes an exponent with a sign, so the payload is `1e+300`.
        for (value, element_type, payload) in [
            (json!(0), JSONB_INT, "0"),
            (json!(-1), JSONB_INT, "-1"),
            (json!(i64::MIN), JSONB_INT, "-9223372036854775808"),
            (json!(u64::MAX), JSONB_INT, "18446744073709551615"),
            (json!(3.0), JSONB_FLOAT, "3.0"),
            (json!(-0.0), JSONB_FLOAT, "-0.0"),
            (json!(-2.5), JSONB_FLOAT, "-2.5"),
            (json!(1e-7), JSONB_FLOAT, "1e-7"),
            (json!(1e300), JSONB_FLOAT, "1e+300"),
        ] {
            let mut buffer = Vec::new();
            write_jsonb_value(&value, &mut buffer).unwrap();

            let mut expected = create_jsonb_header(element_type, payload.len()).unwrap();
            expected.extend_from_slice(payload.as_bytes());

            assert_eq!(buffer, expected, "{value} was not written as {payload}");
        }
    }

    #[diesel_test_helper::test]
    #[cfg(not(miri))] // ffi call
    fn numbers_nested_in_containers_are_written_valid() {
        let conn = &mut connection();
        let value = json!({"a": -1, "b": [-2, -2.5, 1e-7, 0, u64::MAX], "c": {"d": i64::MIN}});

        let blob = diesel::select(sql::<sql_types::Binary>("").bind::<Jsonb, _>(value.clone()))
            .get_result::<Vec<u8>>(conn)
            .unwrap();
        let valid = diesel::select(
            sql::<sql_types::Integer>("json_valid(")
                .bind::<sql_types::Binary, _>(blob.clone())
                .sql(", 8)"),
        )
        .get_result::<i32>(conn)
        .unwrap();
        assert_eq!(valid, 1, "sqlite rejects {blob:02X?}");

        let back = diesel::select(sql::<Jsonb>("").bind::<sql_types::Binary, _>(blob))
            .get_result::<Value>(conn)
            .unwrap();
        assert_eq!(back, value);
    }

    #[diesel_test_helper::test]
    fn test_read_jsonb_int_decodes_the_whole_representable_range() {
        for (payload, expected) in [
            (&b"0"[..], json!(0)),
            (&b"1"[..], json!(1)),
            (&b"-1"[..], json!(-1)),
            // sqlite stores `-0` as an integer and `json_extract` reads it as one
            (&b"-0"[..], json!(0)),
            (&b"9223372036854775807"[..], json!(i64::MAX)),
            (&b"-9223372036854775808"[..], json!(i64::MIN)),
            (&b"9223372036854775808"[..], json!(1u64 << 63)),
            (&b"18446744073709551615"[..], json!(u64::MAX)),
        ] {
            let mut data = create_jsonb_header(JSONB_INT, payload.len()).unwrap();
            data.extend_from_slice(payload);

            let payload = core::str::from_utf8(payload).unwrap();
            assert_eq!(
                read_jsonb_value(&data).unwrap().0,
                expected,
                "{payload} did not decode to itself"
            );
        }
    }

    #[diesel_test_helper::test]
    #[cfg(not(miri))] // ffi call
    fn regression_every_char_is_written_valid() {
        let conn = &mut connection();
        let mut offenders = Vec::new();
        // batch scalars into arrays so one query covers a chunk, then walk only a failing chunk
        let mut chunk = Vec::new();
        for code in 0u32..=0x10FFFF {
            if let Some(c) = char::from_u32(code) {
                let mut s = alloc::string::String::from('a');
                s.push(c);
                s.push('b');
                chunk.push(json!(s));
            }
            if chunk.len() < 2048 && code != 0x10FFFF {
                continue;
            }
            let batch = Value::Array(core::mem::take(&mut chunk));
            if let Err(batch_error) = jsonb_survives(conn, &batch) {
                let Value::Array(values) = batch else {
                    unreachable!()
                };
                let known = offenders.len();
                for value in values {
                    if let Err(e) = jsonb_survives(conn, &value) {
                        offenders.push(e);
                    }
                }
                // a batch no element explains means the array header itself is wrong, so keep it
                if offenders.len() == known {
                    offenders.push(batch_error);
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "{} values broke the blob, first {:?}",
            offenders.len(),
            &offenders[..offenders.len().min(4)]
        );
    }

    #[diesel_test_helper::test]
    fn test_read_jsonb_int_rejects_non_integer_payloads() {
        for payload in [
            // fractions and exponents belong to a FLOAT element
            &b"1.5"[..],
            &b"1e5"[..],
            // parses as neither an integer nor a finite float
            &b"1e999"[..],
            // not canonical JSON integer text
            &b"+1"[..],
            &b"01"[..],
            &b""[..],
            &b"-"[..],
            &b"0x10"[..],
            &b"nan"[..],
            &b"Infinity"[..],
        ] {
            let mut data = create_jsonb_header(JSONB_INT, payload.len()).unwrap();
            data.extend_from_slice(payload);

            let payload = core::str::from_utf8(payload).unwrap();
            assert!(
                read_jsonb_value(&data).is_err(),
                "{payload} is not a JSONB integer"
            );
        }
    }

    #[diesel_test_helper::test]
    fn test_read_jsonb_int_decodes_a_wide_integer_exactly_or_not_at_all() {
        // `Number::from_u128` succeeds only when `serde_json` can hold the value
        // exactly, which depends on its `arbitrary_precision` feature, and any
        // dependency can enable that.
        for payload in [
            &b"18446744073709551616"[..],
            &b"123456789012345678901234567890"[..],
        ] {
            let mut data = create_jsonb_header(JSONB_INT, payload.len()).unwrap();
            data.extend_from_slice(payload);

            let payload = core::str::from_utf8(payload).unwrap();
            let exact = serde_json::Number::from_u128(payload.parse().unwrap()).map(Value::Number);
            let decoded = read_jsonb_value(&data);

            match exact {
                Some(expected) => assert_eq!(
                    decoded.unwrap().0,
                    expected,
                    "{payload} is representable and must decode"
                ),
                None => assert!(decoded.is_err(), "{payload} would decode rounded"),
            }
        }
    }

    #[diesel_test_helper::test]
    fn test_read_jsonb_int_above_i64_max_inside_containers() {
        let mut element = create_jsonb_header(JSONB_INT, 20).unwrap();
        element.extend_from_slice(b"18446744073709551615");

        let mut array = create_jsonb_header(JSONB_ARRAY, element.len()).unwrap();
        array.extend_from_slice(&element);
        assert_eq!(read_jsonb_value(&array).unwrap().0, json!([u64::MAX]));

        let mut key = create_jsonb_header(JSONB_TEXT, 1).unwrap();
        key.extend_from_slice(b"a");
        let mut object = create_jsonb_header(JSONB_OBJECT, key.len() + element.len()).unwrap();
        object.extend_from_slice(&key);
        object.extend_from_slice(&element);
        assert_eq!(read_jsonb_value(&object).unwrap().0, json!({"a": u64::MAX}));
    }

    #[diesel_test_helper::test]
    #[cfg(not(miri))] // ffi call
    fn regression_unsigned_above_i64_reads_a_blob_sqlite_wrote() {
        let conn = &mut connection();

        let back = diesel::select(sql::<Jsonb>("jsonb('18446744073709551615')"))
            .get_result::<Value>(conn)
            .unwrap();

        assert_eq!(back, json!(u64::MAX));
    }

    #[diesel_test_helper::test]
    #[cfg(not(miri))] // ffi call
    fn regression_negative_zero_reads_a_blob_sqlite_wrote() {
        let conn = &mut connection();

        let back = diesel::select(sql::<Jsonb>("jsonb('-0')"))
            .get_result::<Value>(conn)
            .unwrap();

        assert_eq!(back, json!(0));
    }

    #[diesel_test_helper::test]
    #[cfg(not(miri))] // ffi call
    fn json_to_sql() {
        let conn = &mut connection();
        let res = diesel::select(json!(true).into_sql::<Json>().eq(&sql("json('true')")))
            .get_result::<bool>(conn)
            .unwrap();
        assert!(res);
    }

    #[diesel_test_helper::test]
    fn test_read_jsonb_null() {
        let data = vec![JSONB_NULL];
        let result = read_jsonb_value(&data).unwrap().0;
        assert_eq!(result, Value::Null);
    }

    #[diesel_test_helper::test]
    fn test_read_jsonb_true() {
        let data = vec![JSONB_TRUE];
        let result = read_jsonb_value(&data).unwrap().0;
        assert_eq!(result, Value::Bool(true));
    }

    #[diesel_test_helper::test]
    fn test_read_jsonb_false() {
        let data = vec![JSONB_FALSE];
        let result = read_jsonb_value(&data).unwrap().0;
        assert_eq!(result, Value::Bool(false));
    }

    #[diesel_test_helper::test]
    fn test_read_jsonb_int() {
        // JSONB_INT with payload "1"
        let mut data = Vec::new();
        data.extend(create_jsonb_header(JSONB_INT, 0x01).unwrap());
        data.push(b'1'); // Add the payload (integer "1")

        let result = read_jsonb_value(&data).unwrap().0;
        assert_eq!(result, json!(1));
    }

    #[diesel_test_helper::test]
    fn test_read_jsonb_float() {
        // JSONB_FLOAT with payload "1.5"
        let mut data = Vec::new();
        data.extend(create_jsonb_header(JSONB_FLOAT, 0x03).unwrap());
        data.extend_from_slice(b"1.5"); // Add the payload (float "1.5")

        let result = read_jsonb_value(&data).unwrap().0;
        assert_eq!(result, json!(1.5));
    }

    #[diesel_test_helper::test]
    fn test_read_jsonb_text() {
        // JSONB_TEXT with payload "foo"
        let mut data = Vec::new();
        data.extend(create_jsonb_header(JSONB_TEXT, 0x03).unwrap());
        data.extend_from_slice(b"foo"); // Add the payload (text "foo")

        let result = read_jsonb_value(&data).unwrap().0;
        assert_eq!(result, json!("foo"));
    }

    #[diesel_test_helper::test]
    fn test_read_jsonb_textraw() {
        // JSONB_TEXTRAW with payload "foo"
        let mut data = Vec::new();
        data.extend(create_jsonb_header(JSONB_TEXTRAW, 0x03).unwrap());
        data.extend_from_slice(b"foo");

        let result = read_jsonb_value(&data).unwrap().0;
        assert_eq!(result, json!("foo"));
    }

    #[diesel_test_helper::test]
    fn test_read_jsonb_object_with_textraw_key() {
        // JSONB_OBJECT with a TEXTRAW key and value
        let mut data = Vec::new();
        data.extend(create_jsonb_header(JSONB_OBJECT, 0x06).unwrap());
        data.extend(create_jsonb_header(JSONB_TEXTRAW, 0x01).unwrap());
        data.extend_from_slice(b"a");
        data.extend(create_jsonb_header(JSONB_TEXTRAW, 0x03).unwrap());
        data.extend_from_slice(b"bar");

        let result = read_jsonb_value(&data).unwrap().0;
        assert_eq!(result, json!({"a": "bar"}));
    }

    #[diesel_test_helper::test]
    fn test_read_jsonb_array() {
        // JSONB_ARRAY with two elements: 1 and true
        let mut data = Vec::new();
        data.extend(create_jsonb_header(JSONB_ARRAY, 0x03).unwrap()); // Array header

        // Element 1: integer "1"
        data.extend(create_jsonb_header(JSONB_INT, 0x01).unwrap());
        data.push(b'1');

        // Element 2: true
        data.extend(create_jsonb_header(JSONB_TRUE, 0x00).unwrap());

        let result = read_jsonb_value(&data).unwrap().0;
        assert_eq!(result, json!([1, true]));
    }

    #[diesel_test_helper::test]
    fn test_read_jsonb_object() {
        // JSONB_OBJECT with one key-value pair: "key": 42
        let mut data = Vec::new();
        data.extend(create_jsonb_header(JSONB_OBJECT, 0x07).unwrap()); // Object header

        // Key: "key"
        data.extend(create_jsonb_header(JSONB_TEXT, 0x03).unwrap());
        data.extend_from_slice(b"key"); // Add the key payload

        // Value: 42 (integer)
        data.extend(create_jsonb_header(JSONB_INT, 0x02).unwrap());
        data.extend_from_slice(b"42"); // Add the integer payload

        let result = read_jsonb_value(&data).unwrap().0;
        assert_eq!(result, json!({"key": 42}));
    }

    #[diesel_test_helper::test]
    fn test_read_jsonb_nested_object() {
        let mut data = Vec::new();

        data.extend(create_jsonb_header(JSONB_OBJECT, 42).unwrap());

        data.extend(create_jsonb_header(JSONB_TEXT, 9).unwrap());
        data.extend_from_slice(b"outer_key");

        data.extend(create_jsonb_header(JSONB_OBJECT, 13).unwrap());

        data.extend(create_jsonb_header(JSONB_TEXT, 9).unwrap());
        data.extend_from_slice(b"inner_key");

        data.extend(create_jsonb_header(JSONB_INT, 2).unwrap());
        data.extend_from_slice(b"42");

        data.extend(create_jsonb_header(JSONB_TEXT, 14).unwrap());
        data.extend_from_slice(b"additional_key");

        data.extend(create_jsonb_header(JSONB_TRUE, 0).unwrap());

        let result = read_jsonb_value(&data).unwrap().0;
        assert_eq!(
            result,
            json!({
                "additional_key": true,
                "outer_key": {
                    "inner_key": 42
                },
            })
        );
    }

    #[diesel_test_helper::test]
    fn test_write_jsonb_null() {
        let value = serde_json::Value::Null;
        let mut buffer = Vec::new();
        write_jsonb_value(&value, &mut buffer).unwrap();
        assert_eq!(buffer, vec![JSONB_NULL]);
    }

    #[diesel_test_helper::test]
    fn test_write_jsonb_true() {
        let value = serde_json::Value::Bool(true);
        let mut buffer = Vec::new();
        write_jsonb_value(&value, &mut buffer).unwrap();
        assert_eq!(buffer, vec![JSONB_TRUE]);
    }

    #[diesel_test_helper::test]
    fn test_write_jsonb_false() {
        let value = serde_json::Value::Bool(false);
        let mut buffer = Vec::new();
        write_jsonb_value(&value, &mut buffer).unwrap();
        assert_eq!(buffer, vec![JSONB_FALSE]);
    }

    #[diesel_test_helper::test]
    fn test_write_jsonb_int() {
        let value = serde_json::Value::Number(serde_json::Number::from(1));
        let mut buffer = Vec::new();
        write_jsonb_value(&value, &mut buffer).unwrap();

        let mut expected_buffer = Vec::new();
        expected_buffer.extend(create_jsonb_header(JSONB_INT, 0x01).unwrap());
        expected_buffer.push(b'1'); // Payload: integer "1"

        assert_eq!(buffer, expected_buffer);
    }

    #[diesel_test_helper::test]
    fn test_write_jsonb_float() {
        let value = serde_json::Value::Number(serde_json::Number::from_f64(1.5).unwrap());
        let mut buffer = Vec::new();
        write_jsonb_value(&value, &mut buffer).unwrap();

        let mut expected_buffer = Vec::new();
        expected_buffer.extend(create_jsonb_header(JSONB_FLOAT, 0x03).unwrap());
        expected_buffer.extend_from_slice(b"1.5"); // Payload: float "1.5"

        assert_eq!(buffer, expected_buffer);
    }

    #[diesel_test_helper::test]
    fn test_write_jsonb_text() {
        let mut buffer = Vec::new();
        let input_string = "hello";
        write_jsonb_string(input_string, &mut buffer).unwrap();

        let mut expected_buffer = Vec::new();
        expected_buffer.extend(create_jsonb_header(JSONB_TEXT, 0x05).unwrap());
        expected_buffer.extend_from_slice(b"hello");

        assert_eq!(buffer, expected_buffer);
    }

    #[diesel_test_helper::test]
    fn test_write_jsonb_textj() {
        let mut buffer = Vec::new();
        let input_string = "hello\nworld"; // Contains a newline, requires escaping
        write_jsonb_string(input_string, &mut buffer).unwrap();

        let mut expected_buffer = Vec::new();
        expected_buffer.extend(create_jsonb_header(JSONB_TEXTJ, 12).unwrap());
        expected_buffer.extend_from_slice(b"hello\\nworld");

        assert_eq!(buffer, expected_buffer);
    }

    #[diesel_test_helper::test]
    fn test_write_jsonb_textj_quote_and_backslash() {
        let mut buffer = Vec::new();
        let input_string = r#"a"b\c"#;
        write_jsonb_string(input_string, &mut buffer).unwrap();

        let mut expected_buffer = Vec::new();
        expected_buffer.extend(create_jsonb_header(JSONB_TEXTJ, 7).unwrap());
        expected_buffer.extend_from_slice(br#"a\"b\\c"#);

        assert_eq!(buffer, expected_buffer);
    }

    #[diesel_test_helper::test]
    fn test_write_jsonb_text_keeps_high_control_free_text() {
        // U+007F is a control character json never escapes, so it stays plain TEXT
        let mut buffer = Vec::new();
        write_jsonb_string("a\u{7f}b", &mut buffer).unwrap();

        let mut expected_buffer = Vec::new();
        expected_buffer.extend(create_jsonb_header(JSONB_TEXT, 3).unwrap());
        expected_buffer.extend_from_slice("a\u{7f}b".as_bytes());

        assert_eq!(buffer, expected_buffer);
    }

    #[diesel_test_helper::test]
    fn test_write_jsonb_array() {
        let value = json!([1, true]);
        let mut buffer = Vec::new();
        write_jsonb_value(&value, &mut buffer).unwrap();

        let mut expected_buffer = Vec::new();
        expected_buffer.extend(create_jsonb_header(JSONB_ARRAY, 0x03).unwrap()); // Array header
        expected_buffer.extend(create_jsonb_header(JSONB_INT, 0x01).unwrap()); // Integer header
        expected_buffer.push(b'1'); // Integer payload "1"
        expected_buffer.extend(create_jsonb_header(JSONB_TRUE, 0x00).unwrap()); // Boolean header for "true"

        assert_eq!(buffer, expected_buffer);
    }

    #[diesel_test_helper::test]
    fn test_write_jsonb_object() {
        let value = json!({"key": 42});
        let mut buffer = Vec::new();
        write_jsonb_value(&value, &mut buffer).unwrap();

        let mut expected = Vec::new();
        expected.extend(create_jsonb_header(JSONB_OBJECT, 7).unwrap());
        expected.extend(create_jsonb_header(JSONB_TEXT, 3).unwrap());
        expected.extend_from_slice(b"key");
        expected.extend(create_jsonb_header(JSONB_INT, 2).unwrap());
        expected.extend_from_slice(b"42");

        assert_eq!(buffer, expected,);
    }

    #[diesel_test_helper::test]
    #[cfg(not(miri))] // ffi call
    fn jsonb_to_sql_bool() {
        let conn = &mut connection();
        let res = diesel::select(json!(true).into_sql::<Jsonb>().eq(&sql("jsonb('true')")))
            .get_result::<bool>(conn)
            .unwrap();
        assert!(res);
    }

    #[diesel_test_helper::test]
    #[cfg(not(miri))] // ffi call
    fn jsonb_to_sql_null() {
        let conn = &mut connection();
        let res = diesel::select(json!(null).into_sql::<Jsonb>().eq(&sql("jsonb('null')")))
            .get_result::<bool>(conn)
            .unwrap();
        assert!(res);
    }

    #[diesel_test_helper::test]
    #[cfg(not(miri))] // ffi call
    fn jsonb_to_sql_integer() {
        let conn = &mut connection();
        let res = diesel::select(json!(42).into_sql::<Jsonb>().eq(&sql("jsonb('42')")))
            .get_result::<bool>(conn)
            .unwrap();
        assert!(res);
    }

    #[diesel_test_helper::test]
    #[cfg(not(miri))] // ffi call
    fn jsonb_to_sql_float() {
        let conn = &mut connection();
        let res = diesel::select(json!(42.23).into_sql::<Jsonb>().eq(&sql("jsonb('42.23')")))
            .get_result::<bool>(conn)
            .unwrap();
        assert!(res);
    }

    #[diesel_test_helper::test]
    #[cfg(not(miri))] // ffi call
    fn jsonb_to_sql_text() {
        let conn = &mut connection();

        // Test for TEXT (simple string)
        let res = diesel::select(
            json!("hello")
                .into_sql::<Jsonb>()
                .eq(&sql(r#"jsonb('"hello"')"#)),
        )
        .get_result::<bool>(conn)
        .unwrap();

        assert!(res);
    }

    #[diesel_test_helper::test]
    #[cfg(not(miri))] // ffi call
    fn jsonb_to_sql_textj() {
        let conn = &mut connection();

        // Test for TEXTJ (JSON-escaped string, e.g., containing \n or \uXXXX)
        let res = diesel::select(
            json!("hello\nworld")
                .into_sql::<Jsonb>()
                .eq(&sql(r#"jsonb('"hello\nworld"')"#)), // The string is JSON-escaped
        )
        .get_result::<bool>(conn)
        .unwrap();

        assert!(res);
    }

    #[diesel_test_helper::test]
    #[cfg(not(miri))] // ffi call
    fn jsonb_to_sql_textj_quote_and_backslash() {
        let conn = &mut connection();

        // a quote and a backslash are the other two characters sqlite writes as TEXTJ
        let res = diesel::select(
            json!(r#"a"b\c"#)
                .into_sql::<Jsonb>()
                .eq(&sql(r#"jsonb('"a\"b\\c"')"#)),
        )
        .get_result::<bool>(conn)
        .unwrap();

        assert!(res);
    }

    #[diesel_test_helper::test]
    #[cfg(not(miri))] // ffi call
    fn jsonb_to_sql_array() {
        let conn = &mut connection();
        let res = diesel::select(
            json!([1, true, "foo"])
                .into_sql::<Jsonb>()
                .eq(&sql(r#"jsonb('[1, true, "foo"]')"#)),
        )
        .get_result::<bool>(conn)
        .unwrap();
        assert!(res);
    }

    #[diesel_test_helper::test]
    #[cfg(not(miri))] // ffi call
    fn jsonb_to_sql_object() {
        let conn = &mut connection();
        let res = diesel::select(
            json!({"key": "value"})
                .into_sql::<Jsonb>()
                .eq(&sql(r#"jsonb('{"key": "value"}')"#)),
        )
        .get_result::<bool>(conn)
        .unwrap();
        assert!(res);
    }

    #[diesel_test_helper::test]
    #[cfg(not(miri))] // ffi call
    fn jsonb_to_sql_object_in_object() {
        let conn = &mut connection();
        let json_value = json!({
            "outer_key": {
                "additional_key": true,
                "inner_key": {
                    "nested_key": 42
                },
            }
        });

        let res = diesel::select(json_value.into_sql::<Jsonb>().eq(&sql(
            r#"jsonb('{"outer_key": {"additional_key": true, "inner_key": {"nested_key": 42}}}')"#,
        )))
        .get_result::<bool>(conn)
        .unwrap();
        assert!(res);
    }

    #[diesel_test_helper::test]
    #[cfg(not(miri))] // ffi call
    fn jsonb_to_sql_array_in_object() {
        let conn = &mut connection();
        let json_value = json!({
            "is_valid": false,
            "key": [1, 2, 3],
        });
        let res = diesel::select(
            json_value
                .into_sql::<Jsonb>()
                .eq(&sql(r#"jsonb('{"is_valid": false, "key": [1, 2, 3]}')"#)),
        )
        .get_result::<bool>(conn)
        .unwrap();
        assert!(res);
    }

    #[diesel_test_helper::test]
    #[cfg(not(miri))] // ffi call
    fn jsonb_to_sql_object_in_array() {
        let conn = &mut connection();
        let json_value = json!([
            {
                "nested_key": "nested_value"
            },
            {
                "int_value": 99
            }
        ]);
        let res = diesel::select(json_value.into_sql::<Jsonb>().eq(&sql(
            r#"jsonb('[{"nested_key": "nested_value"}, {"int_value": 99}]')"#,
        )))
        .get_result::<bool>(conn)
        .unwrap();
        assert!(res);
    }

    #[diesel_test_helper::test]
    #[cfg(not(miri))] // ffi call
    fn jsonb_from_sql_null() {
        let conn = &mut connection();
        let res = diesel::select(sql::<Jsonb>("jsonb('null')"))
            .get_result::<serde_json::Value>(conn)
            .unwrap();
        assert_eq!(res, serde_json::json!(null));
    }

    #[diesel_test_helper::test]
    #[cfg(not(miri))] // ffi call
    fn jsonb_from_sql_true() {
        let conn = &mut connection();
        let res = diesel::select(sql::<Jsonb>("jsonb('true')"))
            .get_result::<serde_json::Value>(conn)
            .unwrap();
        assert_eq!(res, serde_json::json!(true));
    }

    #[diesel_test_helper::test]
    #[cfg(not(miri))] // ffi call
    fn jsonb_from_sql_false() {
        let conn = &mut connection();
        let res = diesel::select(sql::<Jsonb>("jsonb('false')"))
            .get_result::<serde_json::Value>(conn)
            .unwrap();
        assert_eq!(res, serde_json::json!(false));
    }

    #[diesel_test_helper::test]
    #[cfg(not(miri))] // ffi call
    fn jsonb_from_sql_int() {
        let conn = &mut connection();
        let res = diesel::select(sql::<Jsonb>("jsonb('42')"))
            .get_result::<serde_json::Value>(conn)
            .unwrap();
        assert_eq!(res, serde_json::json!(42));
    }

    #[diesel_test_helper::test]
    #[cfg(not(miri))] // ffi call
    fn jsonb_from_sql_float() {
        let conn = &mut connection();
        let res = diesel::select(sql::<Jsonb>("jsonb('42.23')"))
            .get_result::<serde_json::Value>(conn)
            .unwrap();
        assert_eq!(res, serde_json::json!(42.23));
    }

    #[diesel_test_helper::test]
    #[cfg(not(miri))] // ffi call
    fn jsonb_from_sql_object() {
        let conn = &mut connection();
        let res = diesel::select(sql::<Jsonb>(r#"jsonb('{"key": "value"}')"#))
            .get_result::<serde_json::Value>(conn)
            .unwrap();
        assert_eq!(res, serde_json::json!({"key": "value"}));
    }

    #[diesel_test_helper::test]
    #[cfg(not(miri))] // ffi call
    fn jsonb_from_sql_array() {
        let conn = &mut connection();
        let res = diesel::select(sql::<Jsonb>("jsonb('[1, 2, 3]')"))
            .get_result::<serde_json::Value>(conn)
            .unwrap();
        assert_eq!(res, serde_json::json!([1, 2, 3]));
    }

    #[diesel_test_helper::test]
    #[cfg(not(miri))] // ffi call
    fn jsonb_from_sql_nested_objects() {
        let conn = &mut connection();
        let res = diesel::select(sql::<Jsonb>(r#"jsonb('{"outer": {"inner": 42}}')"#))
            .get_result::<serde_json::Value>(conn)
            .unwrap();
        assert_eq!(res, serde_json::json!({"outer": {"inner": 42}}));
    }

    #[diesel_test_helper::test]
    #[cfg(not(miri))] // ffi call
    fn jsonb_from_sql_nested_arrays() {
        let conn = &mut connection();
        let res = diesel::select(sql::<Jsonb>("jsonb('[[1, 2], [3, 4]]')"))
            .get_result::<serde_json::Value>(conn)
            .unwrap();
        assert_eq!(res, serde_json::json!([[1, 2], [3, 4]]));
    }

    #[diesel_test_helper::test]
    #[cfg(not(miri))] // ffi call
    fn jsonb_from_sql_nested_arrays_in_objects() {
        let conn = &mut connection();
        let res = diesel::select(sql::<Jsonb>(r#"jsonb('{"array": [1, 2, 3]}')"#))
            .get_result::<serde_json::Value>(conn)
            .unwrap();
        assert_eq!(res, serde_json::json!({"array": [1, 2, 3]}));
    }

    #[diesel_test_helper::test]
    #[cfg(not(miri))] // ffi call
    fn jsonb_from_sql_nested_objects_in_arrays() {
        let conn = &mut connection();
        let res = diesel::select(sql::<Jsonb>(
            r#"jsonb('[{"key1": "value1"}, {"key2": "value2"}]')"#,
        ))
        .get_result::<serde_json::Value>(conn)
        .unwrap();
        assert_eq!(
            res,
            serde_json::json!([{"key1": "value1"}, {"key2": "value2"}])
        );
    }

    #[diesel_test_helper::test]
    #[cfg(not(miri))] // ffi call
    fn jsonb_from_sql_text() {
        let conn = &mut connection();
        let res = diesel::select(sql::<Jsonb>(r#"jsonb('"hello"')"#))
            .get_result::<serde_json::Value>(conn)
            .unwrap();
        assert_eq!(res, serde_json::json!("hello"));
    }

    #[diesel_test_helper::test]
    #[cfg(not(miri))] // ffi call
    fn jsonb_from_sql_textj() {
        let conn = &mut connection();
        let res = diesel::select(sql::<Jsonb>(r#"jsonb('"hello\nworld"')"#))
            .get_result::<serde_json::Value>(conn)
            .unwrap();
        assert_eq!(res, serde_json::json!("hello\nworld"));
    }

    #[diesel_test_helper::test]
    #[cfg(not(miri))] // ffi call
    fn bad_json_from_sql() {
        let conn = &mut connection();
        let res = diesel::select(json!(true).into_sql::<Json>().eq(&sql("json('boom')")))
            .get_result::<bool>(conn);
        assert_eq!(format_error(&res.unwrap_err()), "malformed JSON");
    }

    #[diesel_test_helper::test]
    #[cfg(not(miri))] // ffi call
    fn bad_jsonb_from_sql() {
        let conn = &mut connection();
        let res = diesel::select(json!(true).into_sql::<Jsonb>().eq(&sql("jsonb('boom')")))
            .get_result::<bool>(conn);
        assert_eq!(format_error(&res.unwrap_err()), "malformed JSON");
    }

    #[diesel_test_helper::test]
    fn no_json_from_sql() {
        let uuid: Result<serde_json::Value, _> = FromSql::<Json, Sqlite>::from_nullable_sql(None);
        assert_eq!(
            format_error(&*uuid.unwrap_err()),
            "Unexpected null for non-null column"
        );
    }

    #[diesel_test_helper::test]
    fn no_jsonb_from_sql() {
        let uuid: Result<serde_json::Value, _> = FromSql::<Jsonb, Sqlite>::from_nullable_sql(None);
        assert_eq!(
            format_error(&*uuid.unwrap_err()),
            "Unexpected null for non-null column"
        );
    }

    #[cfg(all(
        not(miri),
        not(all(target_family = "wasm", target_os = "unknown")),
        unix
    ))]
    const RECURSION_DEPTH: usize = 2000;

    #[cfg(all(
        not(miri),
        any(windows, all(target_family = "wasm", target_os = "unknown"))
    ))]
    const RECURSION_DEPTH: usize = 1000;

    #[cfg(any(
        miri,
        all(
            not(unix),
            not(windows),
            not(all(target_family = "wasm", target_os = "unknown"))
        )
    ))]
    const RECURSION_DEPTH: usize = 10;

    /// Drops a deeply nested value without recursion.
    ///
    /// `serde_json::Value` is dropped recursively, which overflows the default
    /// 2 MiB test thread stack for `RECURSION_DEPTH` levels in some builds
    /// (for example unoptimized builds with AddressSanitizer).
    fn drop_iteratively(value: serde_json::Value) {
        let mut stack = vec![value];
        while let Some(value) = stack.pop() {
            match value {
                serde_json::Value::Array(values) => stack.extend(values),
                serde_json::Value::Object(map) => stack.extend(map.into_iter().map(|(_, v)| v)),
                _ => {}
            }
        }
    }

    #[diesel_test_helper::test]
    fn guard_against_stackoverflow_array() {
        let mut value = serde_json::Value::Number(42.into());
        for i in 0..RECURSION_DEPTH {
            value = serde_json::Value::Array(vec![value, serde_json::Value::Number(i.into())]);
        }
        // We compare the encoded buffer for both values here
        // as serde_json otherwise runs into stackoverflows itself
        let mut expected_buffer = Vec::new();
        write_jsonb_value(&value, &mut expected_buffer).unwrap();
        let res = read_jsonb_value(&expected_buffer).unwrap().0;

        let mut buffer = Vec::new();
        write_jsonb_value(&res, &mut buffer).unwrap();
        assert_eq!(expected_buffer, buffer);

        drop_iteratively(value);
        drop_iteratively(res);
    }

    #[diesel_test_helper::test]
    fn guard_against_stackoverflow_object() {
        let mut value = serde_json::Value::Number(42.into());
        for i in 0..RECURSION_DEPTH {
            let mut map = serde_json::Map::new();
            map.insert(format!("key_{i}"), value);
            value = serde_json::Value::Object(map);
        }

        // We compare the encoded buffer for both values here
        // as serde_json otherwise runs into stackoverflows itself
        let mut expected_buffer = Vec::new();
        write_jsonb_value(&value, &mut expected_buffer).unwrap();

        let res = read_jsonb_value(&expected_buffer).unwrap().0;

        let mut buffer = Vec::new();
        write_jsonb_value(&res, &mut buffer).unwrap();
        assert_eq!(expected_buffer, buffer);

        drop_iteratively(value);
        drop_iteratively(res);
    }

    #[diesel_test_helper::test]
    fn guard_against_stackoverflow_mixed() {
        // otherwise miri is too slow
        #[cfg(not(miri))]
        const SIZE: usize = 2000;
        #[cfg(miri)]
        const SIZE: usize = 20;

        let mut value = serde_json::Value::Number(42.into());
        for i in 0_usize..SIZE {
            if i.is_multiple_of(2) {
                let mut map = serde_json::Map::new();
                map.insert(format!("key_{i}"), value);
                value = serde_json::Value::Object(map);
            } else {
                value = serde_json::Value::Array(vec![value]);
            }
        }
        // We compare the encoded buffer for both values here
        // as serde_json otherwise runs into stackoverflows itself
        let mut expected_buffer = Vec::new();
        write_jsonb_value(&value, &mut expected_buffer).unwrap();
        let res = read_jsonb_value(&expected_buffer).unwrap().0;
        let mut buffer = Vec::new();
        write_jsonb_value(&res, &mut buffer).unwrap();
        assert_eq!(expected_buffer, buffer);

        drop_iteratively(value);
        drop_iteratively(res);
    }

    #[diesel_test_helper::test]
    #[cfg(not(miri))] // ffi call
    fn dangling_bytes_result_in_error() {
        let mut value = Vec::<u8>::new();
        value.extend(create_jsonb_header(JSONB_INT, 1).unwrap());
        value.push(b'1');
        value.push(42);
        assert_eq!(value.len(), 3);
        let conn = &mut connection();
        let res = diesel::select(
            crate::dsl::sql::<sql_types::Jsonb>("jsonb(?)").bind::<sql_types::Binary, _>(value),
        )
        .get_result::<serde_json::Value>(conn);
        assert!(res.is_err(), "{:?}", res.unwrap());
    }

    #[diesel_test_helper::test]
    fn object_key_without_value_results_in_error() {
        let mut value = Vec::new();
        value.extend(create_jsonb_header(JSONB_OBJECT, 2).unwrap());
        value.extend(create_jsonb_header(JSONB_TEXT, 1).unwrap());
        value.push(b'a');
        let res = read_jsonb_value(&value);
        assert!(res.is_err(), "{:?}", res.unwrap());
    }

    #[diesel_test_helper::test]
    fn check_invalid_size_header() {
        // 9-byte JSONB blob: first byte 0xFB (size_hint nibble = 0x0F),
        // bytes 1..9 = 0xFF -> encoded payload length = u64::MAX.
        let res = read_jsonb_value(&[0xFB, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]);
        assert!(res.is_err());
    }

    #[diesel_test_helper::test]
    fn nested_container_cannot_cross_parent_boundary() {
        let res = read_jsonb_value(&[0x3B, 0x1B, 0x1B, JSONB_NULL]);
        assert!(res.is_err(), "{:?}", res.unwrap());
    }

    #[diesel_test_helper::test]
    fn check_signed_integer() {
        let mut buf = Vec::new();
        write_jsonb_value(&json!(-42), &mut buf).unwrap();
        let mut expected = create_jsonb_header(JSONB_INT, 3).unwrap();
        expected.extend(b"-42");
        assert_eq!(buf, expected);
    }
}
