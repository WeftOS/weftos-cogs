//! What the ring stores per message: the body the protected cog reads, unchanged, and the
//! time it carried.

use serde_json::{Value, json};

/// Largest body accepted, in bytes of JSON. The broker's frame limit is 64 KiB of body plus
/// header room; a body past this could not be republished.
pub const MAX_BODY: usize = 60 * 1024;

/// One stored message.
#[derive(Debug, Clone, PartialEq)]
pub struct Stored {
    /// The message time, as published (nanoseconds since the epoch).
    pub t_ns: u64,
    /// The body, passed through untouched.
    pub body: Value,
}

impl Stored {
    /// The record bytes: `{"t":..,"b":..}`.
    ///
    /// # Errors
    /// When the body is larger than [`MAX_BODY`].
    pub fn encode(&self) -> Result<Vec<u8>, String> {
        let b = serde_json::to_vec(&json!({"t": self.t_ns, "b": self.body}))
            .map_err(|e| e.to_string())?;
        if b.len() > MAX_BODY + 64 {
            return Err(format!("body of {} bytes is over {MAX_BODY}", b.len()));
        }
        Ok(b)
    }

    /// Reads record bytes back.
    ///
    /// # Errors
    /// When the bytes are not a stored message (the ring's hash already checked them, so
    /// this means a different writer).
    pub fn decode(b: &[u8]) -> Result<Self, String> {
        let v: Value = serde_json::from_slice(b).map_err(|e| format!("stored record: {e}"))?;
        let t_ns = v["t"].as_u64().ok_or("stored record without a time")?;
        let body = v.get("b").cloned().ok_or("stored record without a body")?;
        Ok(Self { t_ns, body })
    }
}

/// The source id for an intake line: the string at `key_field`, else `fallback`.
///
/// # Errors
/// When the field is missing, not a string, or not a valid source id and there is no
/// fallback.
pub fn source_of<'a>(
    body: &'a Value,
    key_field: Option<&str>,
    fallback: Option<&'a str>,
) -> Result<&'a str, String> {
    if let Some(f) = key_field
        && let Some(s) = body.get(f).and_then(Value::as_str)
    {
        crate::config::check_source(s)?;
        return Ok(s);
    }
    fallback.ok_or_else(|| {
        format!(
            "no source: the line has no string field {:?}",
            key_field.unwrap_or_default()
        )
    })
}
