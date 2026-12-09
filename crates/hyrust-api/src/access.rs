//! Who may open which booru page, and which experiments are on
//! (`hyrust_library::access`): the rules over HTTP, and the gate that
//! keeps them for the routes behind a page.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Extension, State};
use hyrust_api_types::{AccessInfo, AccessRules};
use hyrust_library::access::Rules;

use crate::{ApiError, ApiResult, Caller, SharedState, blocking};

/// `GET /api/access`: the rules and what they mean for the caller.
pub async fn get(State(state): State<SharedState>, Extension(caller): Extension<Caller>) -> ApiResult<Json<AccessInfo>> {
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.access_for_pages(caller.role, caller.pages.as_deref())).await?))
}

/// `PUT /api/access`: change them (the owner; admins while let).
pub async fn put(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Json(rules): Json<AccessRules>) -> ApiResult<Json<AccessInfo>> {
    let lib = Arc::clone(&state.library);
    let actor = crate::accounts::actor(&caller);
    let (role, pages) = (caller.role, caller.pages.clone());
    Ok(Json(
        blocking(move || {
            lib.set_access_rules(&actor, rules)?;
            lib.access_for_pages(role, pages.as_deref())
        })
        .await?,
    ))
}

/// The page (and experiment) a booru route belongs to. `path` as either
/// sign-in check sees it: `/api/...` on the booru, `/hybooru/api/...`
/// inside the management API.
fn behind(path: &str) -> Option<(&'static str, Option<&'static str>)> {
    let p = path.strip_prefix("/hybooru").unwrap_or(path);
    if p.starts_with("/api/collections") {
        Some(("collections", None))
    } else if p.starts_with("/api/post/") && p.ends_with("/favourite") {
        Some(("favourites", None))
    } else if p == "/api/presence" || p == "/api/me/presence" {
        Some(("experiments", Some("presence")))
    } else if p.starts_with("/api/messages") {
        Some(("experiments", Some("messages")))
    } else {
        None
    }
}

/// Refuse a route behind a page the caller may not open, or behind an
/// experiment that is off. Whatever the app shows, the server keeps this.
pub async fn gate(state: &SharedState, caller: &Caller, path: &str) -> Result<(), ApiError> {
    let Some((page, feature)) = behind(path) else { return Ok(()) };
    let lib = Arc::clone(&state.library);
    let rules = blocking(move || lib.access_rules()).await?;
    // a role of the library's own making names its pages itself
    let may = caller.pages.as_ref().map_or(rules.may_open(caller.role, page), |own| own.iter().any(|p| p == page));
    if !may {
        return Err(ApiError::forbidden(format!("{page} is not open to a {} here", caller.role.name())));
    }
    if let Some(f) = feature
        && !rules.feature_on(f)
    {
        return Err(ApiError::forbidden(format!("the {f} experiment is turned off here")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::behind;

    #[test]
    fn routes_belong_to_their_pages() {
        assert_eq!(behind("/api/collections/3/files"), Some(("collections", None)));
        assert_eq!(behind("/hybooru/api/collections"), Some(("collections", None)));
        assert_eq!(behind("/api/post/12/favourite"), Some(("favourites", None)));
        assert_eq!(behind("/api/messages/2"), Some(("experiments", Some("messages"))));
        assert_eq!(behind("/api/me/presence"), Some(("experiments", Some("presence"))));
        assert_eq!(behind("/api/post"), None);
        assert_eq!(behind("/api/access"), None);
    }
}
