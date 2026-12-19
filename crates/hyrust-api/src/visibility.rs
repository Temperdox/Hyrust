//! Content rules applied to a caller: the set of files hidden from it.

use std::sync::Arc;

use roaring::RoaringBitmap;

use crate::auth::Caller;
use crate::{ApiError, SharedState, blocking};

/// The files this caller must not see, or None when no rule applies: what
/// the content rules hide from its role. This is the library as the app,
/// the API and the Hydrus API show it.
pub async fn hidden(state: &SharedState, caller: &Caller) -> Result<Option<Arc<RoaringBitmap>>, ApiError> {
    let lib = Arc::clone(&state.library);
    let view = caller.view.clone();
    let prefix = caller.key_prefix.clone();
    Ok(blocking(move || lib.hidden_seen(&view, prefix.as_deref())).await?)
}

/// The same for the booru, which hides more from one account alone: the
/// posts blocked for it, the posts it has reported, and every post with a
/// tag blocked for it. None of that reaches the app.
pub async fn hidden_booru(state: &SharedState, caller: &Caller) -> Result<Option<Arc<RoaringBitmap>>, ApiError> {
    let lib = Arc::clone(&state.library);
    let view = caller.view.clone();
    let prefix = caller.key_prefix.clone();
    // What the content rules hide from the caller's role, and what was
    // hidden from this one account after it reported it.
    let user = crate::social::keeper(caller);
    Ok(blocking(move || {
        let rules = lib.hidden_seen(&view, prefix.as_deref())?;
        // the games and stories the content rules' tags hide
        let rule_tags = lib.hidden_tags_seen(&view, prefix.as_deref())?;
        let items = lib.booru_items_hidden_by(&rule_tags)?;
        let own = match user {
            Some(u) => {
                // The posts hidden from this account, those it has reported
                // (gone for it at once, whatever the staff decide later; a
                // dismissed report brings the post back), and every post
                // with a tag blocked for it.
                let mut own = lib.user_hidden(u)?;
                own.extend(lib.my_reports(u)?);
                let tags = lib.user_blocked_tags(u)?;
                if !tags.is_empty() {
                    own |= &*lib.hidden_files_cached(&tags)?;
                    own |= lib.booru_items_hidden_by(&tags)?;
                }
                own
            }
            None => RoaringBitmap::new(),
        };
        let own = own | items;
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
