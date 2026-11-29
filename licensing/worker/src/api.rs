//! api.filescape.app: what the app calls, and the Paddle webhook.
//!
//! Errors the app should show are `{"error": "<rejection>"}` with a 4xx status (the app turns the
//! rejection into its own message).

use crate::store::Fail;
use crate::{Ctx, Db, Net, Req, Resp};
use filescape_licence::model::{ActivationRequest, OFFLINE_REQUEST_FORMAT, OfflineRequest, Rejection};
use filescape_licence::sign::Purpose;
use serde::Deserialize;

#[derive(Deserialize)]
struct ByActivation {
    activation_id: String,
    device_hash: String,
}

fn rejected(r: Rejection) -> Resp {
    let status = match r {
        Rejection::BadSerial => 400,
        Rejection::UnknownSerial | Rejection::NotFound => 404,
        Rejection::ActivationIdConflict => 409,
        _ => 403,
    };
    Resp::json(status, &serde_json::json!({ "error": r, "message": r.message() }))
}

fn answer<T: serde::Serialize>(r: Result<T, Fail>) -> Result<Resp, String> {
    match r {
        Ok(v) => Ok(Resp::json(200, &v)),
        Err(Fail::No(r)) => Ok(rejected(r)),
        Err(Fail::Signed(r, env)) => {
            let mut resp = rejected(r);
            resp.body = serde_json::to_string(&serde_json::json!({ "error": r, "message": r.message(), "status": env })).unwrap();
            Ok(resp)
        }
        Err(Fail::Err(e)) => Err(e),
    }
}

fn body<T: serde::de::DeserializeOwned>(req: &Req) -> Result<T, Resp> {
    if req.body.len() > 16 * 1024 {
        return Err(Resp::text(413, "Too large."));
    }
    serde_json::from_slice(&req.body).map_err(|_| rejected(Rejection::BadSerial))
}

/// An offline request file (as the app saves it), or a bare request.
pub fn parse_offline(text: &str) -> Option<ActivationRequest> {
    if let Ok(f) = serde_json::from_str::<OfflineRequest>(text) {
        return (f.format == OFFLINE_REQUEST_FORMAT).then_some(f.request);
    }
    serde_json::from_str::<ActivationRequest>(text).ok()
}

pub async fn route<D: Db, N: Net>(cx: &Ctx<'_, D, N>, req: &Req, path: &str) -> Result<Resp, String> {
    match (req.method.as_str(), path) {
        ("GET", "/" | "/v1" | "/v1/health") => Ok(Resp::json(200, &serde_json::json!({ "ok": true, "service": "filescape-licence", "time": cx.now, "key_id": cx.cfg.signer.key_id(), "public_key": filescape_licence::sign::b64(&cx.cfg.signer.public_key()) }))),
        ("POST", "/v1/activate") => match body::<ActivationRequest>(req) {
            Ok(r) => answer(cx.activate(&r).await),
            Err(resp) => Ok(resp),
        },
        ("POST", "/v1/offline") => match parse_offline(&req.text()) {
            Some(r) => answer(cx.activate(&r).await),
            None => Ok(rejected(Rejection::BadSerial)),
        },
        ("POST", "/v1/validate") => match body::<ByActivation>(req) {
            Ok(b) => answer(cx.validate(&b.activation_id, &b.device_hash).await),
            Err(resp) => Ok(resp),
        },
        ("POST", "/v1/deactivate") => match body::<ByActivation>(req) {
            Ok(b) => answer(cx.deactivate(&b.activation_id, &b.device_hash).await.map(|()| serde_json::json!({ "ok": true }))),
            Err(resp) => Ok(resp),
        },
        ("POST", "/v1/paddle") => crate::paddle::webhook(cx, req).await,
        // Extend maintenance from the app: its live activation on this computer proves which
        // licence, and the answer is a checkout link for that licence only.
        ("POST", "/v1/renew") => match body::<ByActivation>(req) {
            Ok(b) => renew_link(cx, &b).await,
            Err(resp) => Ok(resp),
        },
        // The contact form on filescape.app.
        (_, "/v1/contact") => crate::contact::route(cx, req).await,
        // The app's update check at launch. A plain GET: nothing about the user or the computer
        // is sent, and the answer is the same for everyone, so caches may keep it a few minutes.
        ("GET", "/v1/release") => {
            let mut resp = match cx.latest_release().await? {
                Some(mut m) => {
                    // Copies of Filescape from before dl.filescape.app fall back to the R2 links
                    // themselves; giving them the counted links means their updates are counted too.
                    let d = &mut m.downloads;
                    for (slot, os) in [(&mut d.windows, "windows"), (&mut d.macos, "macos")] {
                        if slot.is_none() {
                            *slot = Some(filescape_licence::release::tagged(&filescape_licence::release::default_download(os), "app"));
                        }
                    }
                    Resp::json(200, &serde_json::json!({ "release": cx.cfg.signer.sign(Purpose::Release, &m) }))
                }
                None => Resp::json(404, &serde_json::json!({ "error": "no_release" })),
            };
            resp.headers.retain(|(k, _)| k != "cache-control");
            resp.headers.push(("cache-control".into(), "public, max-age=300".into()));
            Ok(resp)
        }
        ("POST", "/v1/admin/release") => publish_release(cx, req).await,
        (_, "/v1/activate" | "/v1/offline" | "/v1/validate" | "/v1/deactivate" | "/v1/paddle" | "/v1/release" | "/v1/renew" | "/v1/admin/release") => Ok(Resp::text(405, "Method not allowed.")),
        _ => Ok(Resp::text(404, "Not found.")),
    }
}

async fn renew_link<D: Db, N: Net>(cx: &Ctx<'_, D, N>, b: &ByActivation) -> Result<Resp, String> {
    let Some(a) = cx.activation(&b.activation_id).await? else { return Ok(rejected(Rejection::NotFound)) };
    if a.a.device_hash != b.device_hash {
        return Ok(rejected(Rejection::ActivationIdConflict));
    }
    if !a.a.is_live() {
        return Ok(rejected(Rejection::Deactivated));
    }
    match cx.start_renewal(&a.a.licence_id, "app", Some(&a.a.activation_id)).await? {
        Ok(t) => {
            let url = if cx.cfg.dev { format!("http://localhost:8787/account/renew?t={t}") } else { format!("https://{}/renew?t={t}", cx.cfg.hosts.account) };
            Ok(Resp::json(200, &serde_json::json!({ "url": url })))
        }
        Err(e) => Ok(Resp::json(403, &serde_json::json!({ "error": "renewal_unavailable", "message": e.message() }))),
    }
}

/// `POST /v1/admin/release`: the release workflow announces a release, as the admin site's
/// Releases form does (same fields, form-encoded: version, released_at, summary, notes_url, and
/// `list_only=1` to add it to the download lists without announcing it). Needs
/// `Authorization: Bearer <RELEASE_TOKEN>`; without that secret set the endpoint doesn't exist.
async fn publish_release<D: Db, N: Net>(cx: &Ctx<'_, D, N>, req: &Req) -> Result<Resp, String> {
    let Some(token) = cx.cfg.release_token.as_deref() else { return Ok(Resp::text(404, "Not found.")) };
    let given = req.header("authorization").and_then(|h| h.strip_prefix("Bearer ").map(|t| t.trim().to_string())).unwrap_or_default();
    if !same(given.as_bytes(), token.as_bytes()) {
        return Ok(Resp::json(401, &serde_json::json!({ "error": "unauthorized" })));
    }
    if req.body.len() > 16 * 1024 {
        return Ok(Resp::text(413, "Too large."));
    }
    let form = crate::web::Form::parse(&String::from_utf8_lossy(&req.body));
    let m = match crate::admin::release_from_form(&form, cx.now) {
        Ok(m) => m,
        Err(e) => return Ok(Resp::json(400, &serde_json::json!({ "error": "bad_release", "message": e }))),
    };
    let announced = !form.has("list_only");
    if announced {
        cx.set_latest_release(Some(&m), "release workflow").await?;
    } else {
        cx.add_release(&m, "release workflow").await?;
    }
    Ok(Resp::json(200, &serde_json::json!({ "ok": true, "version": m.version, "released_at": m.released_at, "announced": announced })))
}

/// Compares in time that doesn't depend on where the bytes first differ.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}
