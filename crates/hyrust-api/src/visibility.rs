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
    // What the content rules hide from the caller's role, and what was
    // hidden from this one account after it reported it.
    let user = crate::social::keeper(caller);
    Ok(blocking(move || {
        let rules = lib.hidden_for(role, prefix.as_deref())?;
        let own = match user {
            Some(u) => {
                // The posts hidden from this account, and every post with a
                // tag blocked for it.
                let mut own = lib.user_hidden(u)?;
                let tags = lib.user_blocked_tags(u)?;
                if !tags.is_empty() {
                    own |= &*lib.hidden_files_cached(&tags)?;
                }
                own
            }
            None => RoaringBitmap::new(),
        };
        if own.is_empty() {
            return Ok(rules);
        }
        Ok(Some(Arc::new(match rules {
            Some(r) => &*r | &own,
            None => own,
        })))
    })
    .await?)
}

pub fn is_hidden(hidden: &Option<Arc<RoaringBitmap>>, id: u32) -> bool {
    hidden.as_ref().is_some_and(|h| h.contains(id))
}
