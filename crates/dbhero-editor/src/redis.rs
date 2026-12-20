//! Redis editor glue: command keys and completion on top of the parser in `dbhero-sql`.
mod actions;
mod completion;
pub use actions::{Key, RedisHost};
pub(super) use completion::suggest;
