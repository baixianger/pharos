//! Channel main stream operations are implemented by the existing shared
//! collaboration store, so both main and child Threads use one authority.
pub use crate::collaboration::CollaborationStore as ChannelStreamStore;
