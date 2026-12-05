//! Content rules applied to a caller: the set of files hidden from it.

use std::sync::Arc;

use roaring::RoaringBitmap;

use crate::auth::Caller;
use crate::{ApiError, SharedState, blocking};

/// The files this caller must not see, or None when no rule applies.
pub async fn hidden(state: &SharedState, caller: &Caller) -> Result<Option<Arc<RoaringBitmap>>, ApiError> {
    let lib = Arc::clone(&state.library);
    let role = caller.role;
    let prefix = caller.key_prefix.clone();
    Ok(blocking(move || lib.hidden_for(role, prefix.as_deref())).await?.map(Arc::new))
}

pub fn is_hidden(hidden: &Option<Arc<RoaringBitmap>>, id: u32) -> bool {
    hidden.as_ref().is_some_and(|h| h.contains(id))
}
