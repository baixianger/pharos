//! Fixed schema; DDL executes only from sealed migration dispatcher.
pub(crate) const DDL: &str = include_str!("schema.sql");
