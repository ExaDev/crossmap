//! `codec`: named bidirectional value transformation hooks supplied by the host application.
//!
//! Each `codec` rule names a codec in [`CodecRegistry`] and optionally carries a static `params`
//! JSON object. On encode the registry looks up the codec and transforms the matched `from` value
//! into the value written at `to`; on decode it invokes the inverse direction on the value matched
//! at `to` and writes to `from`.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use json_shape::Value;

/// A bidirectional value transformation invoked by `op: "codec"` crosswalk rules.
pub trait ValueCodec: Send + Sync {
    /// The unique codec name referenced by a rule's `codec` field.
    fn name(&self) -> &str;

    /// Transforms a matched `from` value into its encoded `to` representation.
    ///
    /// # Errors
    ///
    /// Returns a human-readable diagnostic if `value` or `params` cannot be encoded.
    fn encode(&self, value: &Value, params: Option<&Value>) -> Result<Value, String>;

    /// Transforms a matched `to` value back into its decoded `from` representation.
    ///
    /// # Errors
    ///
    /// Returns a human-readable diagnostic if `value` or `params` cannot be decoded.
    fn decode(&self, value: &Value, params: Option<&Value>) -> Result<Value, String>;
}

/// A registry of named [`ValueCodec`] implementations used during `op: "codec"` execution.
#[derive(Clone, Default)]
pub struct CodecRegistry {
    codecs: BTreeMap<String, Arc<dyn ValueCodec>>,
}

impl CodecRegistry {
    /// Creates an empty codec registry.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a [`ValueCodec`] under its [`ValueCodec::name`], replacing any prior entry with
    /// the same name.
    pub fn register<C: ValueCodec + 'static>(&mut self, codec: C) -> &mut Self {
        self.codecs.insert(codec.name().to_owned(), Arc::new(codec));
        self
    }

    /// Registers a [`ValueCodec`] and returns the updated registry for chained construction.
    #[must_use]
    pub fn with_codec<C: ValueCodec + 'static>(mut self, codec: C) -> Self {
        self.register(codec);
        self
    }

    /// Looks up a registered codec by name.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&dyn ValueCodec> {
        self.codecs.get(name).map(Arc::as_ref)
    }

    /// Returns whether a codec with `name` is registered.
    #[must_use]
    pub fn contains(&self, name: &str) -> bool {
        self.codecs.contains_key(name)
    }

    /// Iterates over registered codec names in deterministic order.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.codecs.keys().map(String::as_str)
    }
}

impl fmt::Debug for CodecRegistry {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CodecRegistry")
            .field("codecs", &self.codecs.keys().collect::<Vec<_>>())
            .finish()
    }
}
