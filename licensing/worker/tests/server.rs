//! The licence server against SQLite (which D1 is) and a fake network, through the same
//! `handle` the Worker calls.

use filescape_licence::model::*;
use filescape_licence::sign::{Purpose, Signer, Verifier};
use filescape_licence::{DAY, device_hash};
use filescape_licence_server::db::{Row, Stmt, V};
use filescape_licence_server::{AccessConfig, Config, ContactConfig, Ctx, Db, Hosts, MailConfig, Net, PaddleConfig, Req, Resp, handle, paddle};
use std::cell::{Cell, RefCell};
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};

const T0: i64 = 1_795_392_000; // 23 Nov 2026
const SCHEMA: &[&str] = &[include_str!("../migrations/0001_init.sql"), include_str!("../migrations/0002_seats_and_account.sql"), include_str!("../migrations/0003_contact_messages.sql"), include_str!("../migrations/0004_maintenance.sql"), include_str!("../migrations/0005_renewals.sql"), include_str!("../migrations/0006_account_dashboard.sql"), include_str!("../migrations/0007_release_catalogue.sql"), include_str!("../migrations/0008_reminders.sql")];

const DL_SCHEMA: &str = concat!(
    include_str!("../../downloads/migrations/0001_downloads.sql"),
    include_str!("../../downloads/migrations/0002_where_from.sql"),
    include_str!("../../downloads/migrations/0003_switch.sql")
);

/// Gives way once, so two requests run with `join` interleave like concurrent Workers.
struct YieldOnce(bool);
impl Future for YieldOnce {
    type Output = ();
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if self.0 {
            Poll::Ready(())
        } else {
            self.0 = true;
            cx.waker().wake_by_ref();
            Poll::Pending
        }
    }
}

struct Sqlite(rusqlite::Connection);

fn params(args: &[V]) -> Vec<rusqlite::types::Value> {
    args.iter()
        .map(|v| match v {
            V::Null => rusqlite::types::Value::Null,
            V::Int(i) => rusqlite::types::Value::Integer(*i),
            V::Text(s) => rusqlite::types::Value::Text(s.clone()),
        })
        .collect()
}

impl Db for Sqlite {
    async fn all(&self, sql: &str, args: Vec<V>) -> Result<Vec<Row>, String> {
        YieldOnce(false).await;
        let mut st = self.0.prepare(sql).map_err(|e| e.to_string())?;
        let names: Vec<String> = st.column_names().iter().map(|s| s.to_string()).collect();
        let rows = st
            .query_map(rusqlite::params_from_iter(params(&args)), |r| {
                let mut m = Row::new();
                for (i, n) in names.iter().enumerate() {
                    let v = match r.get_ref(i)? {
                        rusqlite::types::ValueRef::Null => serde_json::Value::Null,
                        rusqlite::types::ValueRef::Integer(x) => x.into(),
                        rusqlite::types::ValueRef::Real(x) => x.into(),
                        rusqlite::types::ValueRef::Text(t) => String::from_utf8_lossy(t).into_owned().into(),
                        rusqlite::types::ValueRef::Blob(_) => serde_json::Value::Null,
                    };
                    m.insert(n.clone(), v);
                }
                Ok(m)
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
    }

    async fn batch(&self, stmts: Vec<Stmt>) -> Result<Vec<usize>, String> {
        YieldOnce(false).await;
        self.0.execute_batch("BEGIN").map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for (sql, args) in &stmts {
            match self.0.execute(sql, rusqlite::params_from_iter(params(args))) {
                Ok(n) => out.push(n),
                Err(e) => {
                    self.0.execute_batch("ROLLBACK").ok();
                    return Err(e.to_string());
                }
            }
        }
        self.0.execute_batch("COMMIT").map_err(|e| e.to_string())?;
        Ok(out)
    }
}

/// Records what was sent; answers Paddle's customer lookups, Resend and Access keys.
#[derive(Default)]
struct FakeNet {
    sent: RefCell<Vec<(String, String, Option<String>)>>,
    resend_fails: Cell<bool>,
    lookup_fails: Cell<bool>,
    access_keys: RefCell<String>,
}

impl Net for FakeNet {
    async fn send(&self, method: &str, url: &str, _headers: &[(&str, String)], body: Option<String>) -> Result<(u16, String), String> {
        self.sent.borrow_mut().push((method.into(), url.into(), body.clone()));
        if url.starts_with("https://api.resend.com") {
            return Ok(if self.resend_fails.get() { (500, "down".into()) } else { (200, "{\"id\":\"m1\"}".into()) });
        }
        if url.contains("/customers/") {
            if self.lookup_fails.get() {
                return Ok((401, "expired key".into()));
            }
            return Ok((200, r#"{"data":{"id":"ctm_1","name":"Ada Buyer","email":"Ada@Example.com"}}"#.into()));
        }
        if url.ends_with("/invoice") {
            return Ok((200, r#"{"data":{"url":"https://invoices.paddle.example/inv_1.pdf"}}"#.into()));
        }
        if url == "https://api.cloudflare.com/client/v4/graphql" {
            return Ok((200, r#"{"data":{"viewer":{"accounts":[{"r2OperationsAdaptiveGroups":[
              {"sum":{"requests":4},"dimensions":{"datetime":"2026-11-24T10:00:00Z","objectName":"latest/macos","actionType":"GetObject","responseStatusCode":200}},
              {"sum":{"requests":6},"dimensions":{"datetime":"2026-11-25T10:00:00Z","objectName":"latest/windows","actionType":"GetObject","responseStatusCode":200}},
              {"sum":{"requests":9},"dimensions":{"datetime":"2026-11-25T10:00:00Z","objectName":"latest/windows","actionType":"GetObject","responseStatusCode":206}}]}]}},"errors":null}"#.into()));
        }
        if url.ends_with("/cdn-cgi/access/certs") {
            return Ok((200, self.access_keys.borrow().clone()));
        }
        Ok((404, String::new()))
    }
}

impl FakeNet {
    fn emails(&self) -> Vec<String> {
        self.sent.borrow().iter().filter(|(_, u, _)| u.contains("resend")).map(|(_, _, b)| b.clone().unwrap_or_default()).collect()
    }
}

struct World {
    db: Sqlite,
    /// The download statistics database (licensing/downloads/migrations), or none.
    dl: Option<Sqlite>,
    net: FakeNet,
    cfg: Config,
    now: Cell<i64>,
}

const WEBHOOK_SECRET: &str = "pdl_ntfset_test_secret";

fn world() -> World {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    for m in SCHEMA {
        conn.execute_batch(m).unwrap();
    }
    let pkcs8 = Signer::generate_pkcs8(&ring::rand::SystemRandom::new());
    let dl = rusqlite::Connection::open_in_memory().unwrap();
    dl.execute_batch(DL_SCHEMA).unwrap();
    World {
        db: Sqlite(conn),
        dl: Some(Sqlite(dl)),
        net: FakeNet::default(),
        cfg: Config {
            signer: Signer::from_pkcs8(&pkcs8).unwrap(),
            serial_key: [9u8; 32],
            paddle: Some(PaddleConfig {
                webhook_secret: WEBHOOK_SECRET.into(),
                api_key: Some("pdl_test_key".into()),
                api_base: "https://sandbox-api.paddle.com".into(),
                price_ids: vec!["pri_filescape".into()],
                update_months: 12,
                client_token: Some("test_client_token".into()),
                sandbox: true,
            }),
            mail: Some(MailConfig { resend_key: "re_test".into(), from: "Filescape <licences@filescape.app>".into(), reply_to: None }),
            access: None,
            dev: true,
            hosts: Hosts::default(),
            contact: ContactConfig { notify_to: Some("owner@example.net".into()), turnstile_secret: None },
            admin_owners: Vec::new(),
            analytics: None,
            release_token: None,
        },
        now: Cell::new(T0),
    }
}

impl World {
    fn cx(&self) -> Ctx<'_, Sqlite, FakeNet> {
        Ctx::new(&self.db, &self.net, &self.cfg, self.now.get()).with_downloads(self.dl.as_ref())
    }

    fn call(&self, method: &str, host: &str, path: &str, headers: &[(&str, &str)], body: &str) -> Resp {
        let (path, query) = path.split_once('?').unwrap_or((path, ""));
        let req = Req {
            method: method.into(),
            host: host.into(),
            path: path.into(),
            query: query.into(),
            headers: headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            body: body.as_bytes().to_vec(),
        };
        pollster::block_on(handle(&self.cx(), &req))
    }

    fn api(&self, path: &str, body: &serde_json::Value) -> Resp {
        self.call("POST", "api.filescape.app", path, &[("content-type", "application/json")], &body.to_string())
    }

    fn admin(&self, path: &str, form: &str) -> Resp {
        self.call("POST", "localhost", &format!("/admin{path}"), &[("origin", "http://localhost:8787")], form)
    }

    fn temp_serial(&self, days: u32, max: u32) -> String {
        let r = self.admin("/issue", &format!("mode=days&days={days}&max={max}&count=1&owner=Test+Owner"));
        assert_eq!(r.status, 200, "{}", r.body);
        let i = r.body.find("FST-").expect("serial shown");
        r.body[i..i + 27].to_string()
    }

    fn activate(&self, serial: &str, machine: &str, act: &str) -> Resp {
        self.api("/v1/activate", &serde_json::json!({ "serial": serial, "activation_id": act, "device_hash": device_hash(machine), "app_version": "2.3.0" }))
    }

    fn webhook(&self, body: &serde_json::Value) -> Resp {
        let b = body.to_string();
        let sig = paddle::sign(WEBHOOK_SECRET, b.as_bytes(), self.now.get());
        self.call("POST", "api.filescape.app", "/v1/paddle", &[("paddle-signature", &sig)], &b)
    }

    fn verifier(&self) -> Verifier {
        Verifier::new(&[self.cfg.signer.public_key()])
    }
}

fn ok(r: &Resp) -> ActivationResponse {
    assert_eq!(r.status, 200, "{}", r.body);
    serde_json::from_str(&r.body).unwrap()
}

fn rejection(r: &Resp) -> Rejection {
    assert!(r.status >= 400, "expected a refusal, got {}: {}", r.status, r.body);
    #[derive(serde::Deserialize)]
    struct E {
        error: Rejection,
    }
    serde_json::from_str::<E>(&r.body).unwrap().error
}

#[test]
fn activation_follows_the_three_use_rule_and_signs_for_the_app() {
    let w = world();
    let serial = w.temp_serial(30, 3);
    // Computer A: one use, signed certificate the app accepts.
    let a = ok(&w.activate(&serial, "machine-a", "act-a-000001"));
    assert!(a.consumed_use);
    let cert: ActivationCert = w.verifier().verify(&a.activation, Purpose::Activation).unwrap();
    assert_eq!((cert.activations_used, cert.max_activations), (1, 3));
    assert_eq!(cert.device_hash, device_hash("machine-a"));
    assert_eq!(cert.expires_at, Some(T0 + 30 * DAY));
    // Relaunch / retry with the same ID, or a new ID from the same machine: nothing consumed.
    assert!(!ok(&w.activate(&serial, "machine-a", "act-a-000001")).consumed_use);
    assert!(!ok(&w.activate(&serial.to_lowercase().replace('-', " "), "machine-a", "act-a-000002")).consumed_use);
    // Deactivate A: the use isn't given back.
    w.now.set(T0 + DAY);
    let r = w.api("/v1/deactivate", &serde_json::json!({ "activation_id": "act-a-000001", "device_hash": device_hash("machine-a") }));
    assert_eq!(r.status, 200, "{}", r.body);
    let b = ok(&w.activate(&serial, "machine-b", "act-b-000001"));
    let cb: ActivationCert = w.verifier().verify(&b.activation, Purpose::Activation).unwrap();
    assert_eq!(cb.activations_used, 2);
    // Expiry was fixed by the first activation.
    assert_eq!(cb.expires_at, Some(T0 + 30 * DAY));
    ok(&w.activate(&serial, "machine-c", "act-c-000001"));
    assert_eq!(rejection(&w.activate(&serial, "machine-d", "act-d-000001")), Rejection::ActivationLimitReached);
    // A's old activation is gone; activating A again would be a new (refused) use.
    assert_eq!(rejection(&w.activate(&serial, "machine-a", "act-a-000003")), Rejection::ActivationLimitReached);
    // Mistakes never reach the database.
    assert_eq!(rejection(&w.activate("FST-AAAAA-AAAAA-AAAAA-AAAAA", "machine-e", "act-e-000001")), Rejection::BadSerial);
    let rows = pollster::block_on(w.cx().licence_by_serial(&filescape_licence::serial::normalize(&serial).unwrap().1)).unwrap().unwrap();
    assert_eq!(rows.lic.activations_used, 3);
}

#[test]
fn weekly_check_and_expiry() {
    let w = world();
    let serial = w.temp_serial(30, 3);
    ok(&w.activate(&serial, "m1", "act-m1-00001"));
    let check = |id: &str, m: &str| w.api("/v1/validate", &serde_json::json!({ "activation_id": id, "device_hash": device_hash(m) }));
    w.now.set(T0 + 7 * DAY);
    let v = ok(&check("act-m1-00001", "m1"));
    assert!(!v.consumed_use);
    let c: ActivationCert = w.verifier().verify(&v.activation, Purpose::Activation).unwrap();
    assert_eq!(c.signed_at, T0 + 7 * DAY, "the check also gives the app a trusted time");
    assert_eq!(rejection(&check("act-m1-00001", "someone-else")), Rejection::ActivationIdConflict);
    assert_eq!(rejection(&check("act-nope-0001", "m1")), Rejection::NotFound);
    w.now.set(T0 + 30 * DAY);
    assert_eq!(rejection(&check("act-m1-00001", "m1")), Rejection::Expired);
    assert_eq!(rejection(&w.activate(&serial, "m2", "act-m2-00001")), Rejection::Expired);
}

#[test]
fn two_computers_racing_for_the_last_use_get_one_between_them() {
    let w = world();
    let serial = w.temp_serial(30, 2);
    ok(&w.activate(&serial, "m1", "act-m1-00001"));
    let req = |m: &str, id: &str| ActivationRequest { serial: serial.clone(), activation_id: id.into(), device_hash: device_hash(m), app_version: "2.3.0".into(), os: Some("macOS".into()) };
    let (r1, r2) = (req("m2", "act-m2-00001"), req("m3", "act-m3-00001"));
    let cx = w.cx();
    let (a, b) = pollster::block_on(futures::future::join(cx.activate(&r1), cx.activate(&r2)));
    let wins = [a.is_ok(), b.is_ok()].iter().filter(|x| **x).count();
    assert_eq!(wins, 1, "exactly one gets the last use");
    let lost = if a.is_ok() { b } else { a };
    assert!(matches!(lost, Err(filescape_licence_server::store::Fail::No(Rejection::ActivationLimitReached))), "{lost:?}");
    let lic = pollster::block_on(cx.licence_by_serial(&filescape_licence::serial::normalize(&serial).unwrap().1)).unwrap().unwrap();
    assert_eq!(lic.lic.activations_used, 2);
    assert_eq!(pollster::block_on(cx.activations_of(&lic.lic.id)).unwrap().len(), 2);
}

#[test]
fn fixed_date_licences_end_on_their_date_whenever_activated() {
    let w = world();
    let r = w.admin("/issue", "mode=fixed&until=2026-12-01&max=3&count=2&purpose=trade+show");
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.body.matches("FST-").count(), 2, "both serials shown");
    let i = r.body.find("FST-").unwrap();
    let serial = &r.body[i..i + 27];
    w.now.set(T0 + 3 * DAY);
    let a = ok(&w.activate(serial, "m1", "act-m1-00001"));
    let c: ActivationCert = w.verifier().verify(&a.activation, Purpose::Activation).unwrap();
    assert_eq!(c.expires_at, Some(1_796_083_200)); // 1 Dec 2026, midnight UTC
    // A date in the past is refused.
    let r = w.admin("/issue", "mode=fixed&until=2026-01-01&max=3&count=1");
    assert!(r.body.contains("must be in the future"), "{}", r.body);
}

#[test]
fn admin_reset_void_revoke_and_limits() {
    let w = world();
    let serial = w.temp_serial(30, 3);
    for (m, id) in [("m1", "act-m1-00001"), ("m2", "act-m2-00001"), ("m3", "act-m3-00001")] {
        ok(&w.activate(&serial, m, id));
    }
    let cx = w.cx();
    let id = pollster::block_on(cx.licence_by_serial(&filescape_licence::serial::normalize(&serial).unwrap().1)).unwrap().unwrap().lic.id;
    // Reset needs a reason, then gives every use back; machines keep working.
    let r = w.admin(&format!("/licence/{id}/reset"), "reason=");
    assert!(r.header("location").unwrap().contains("Give%20a%20reason"));
    w.admin(&format!("/licence/{id}/reset"), "reason=new+computers");
    ok(&w.activate(&serial, "m4", "act-m4-00001"));
    ok(&w.api("/v1/validate", &serde_json::json!({ "activation_id": "act-m1-00001", "device_hash": device_hash("m1") })));
    // Void with the use given back.
    w.admin(&format!("/licence/{id}/void"), "activation=act-m4-00001&reason=mistake&give_back=1");
    let l = pollster::block_on(cx.licence(&id)).unwrap().unwrap();
    assert_eq!(l.lic.activations_used, 0);
    assert_eq!(rejection(&w.api("/v1/validate", &serde_json::json!({ "activation_id": "act-m4-00001", "device_hash": device_hash("m4") }))), Rejection::Deactivated);
    // A temporary licence's limit can't be changed.
    let r = w.admin(&format!("/licence/{id}/limit"), "max=20&reason=x");
    assert!(r.header("location").unwrap().contains("Only%20perpetual"));
    // Revoke stops the weekly check; reinstate brings it back.
    w.admin(&format!("/licence/{id}/revoke"), "reason=shared+online");
    assert_eq!(rejection(&w.api("/v1/validate", &serde_json::json!({ "activation_id": "act-m1-00001", "device_hash": device_hash("m1") }))), Rejection::Revoked);
    w.admin(&format!("/licence/{id}/reinstate"), "reason=mistake");
    ok(&w.api("/v1/validate", &serde_json::json!({ "activation_id": "act-m1-00001", "device_hash": device_hash("m1") })));
    // The page shows it all, with who did it.
    let page = w.call("GET", "localhost", &format!("/admin/licence/{id}"), &[], "");
    for s in ["reset", "voided", "revoked", "reinstated", "new computers", "dev"] {
        assert!(page.body.contains(s), "history shows {s}");
    }
    // Show serial is recorded.
    let r = w.admin(&format!("/licence/{id}/reveal"), "reason=support");
    assert!(r.body.contains(&serial));
    assert!(w.call("GET", "localhost", &format!("/admin/licence/{id}"), &[], "").body.contains("serial shown"));
}

fn purchase(txn: &str, qty: u32) -> serde_json::Value {
    serde_json::json!({
        "event_id": format!("evt_{txn}"),
        "event_type": "transaction.completed",
        "occurred_at": "2026-11-23T10:00:00Z",
        "data": { "id": txn, "status": "completed", "customer_id": "ctm_1",
                  "items": [ { "price": { "id": "pri_filescape" }, "quantity": qty }, { "price": { "id": "pri_other" }, "quantity": 1 } ] }
    })
}

#[test]
fn paddle_purchase_issues_one_emailed_perpetual_licence() {
    let w = world();
    let r = w.webhook(&purchase("txn_01", 1));
    assert_eq!(r.status, 200, "{}", r.body);
    let mails = w.net.emails();
    assert_eq!(mails.len(), 1);
    let m: serde_json::Value = serde_json::from_str(&mails[0]).unwrap();
    assert_eq!(m["to"][0], "ada@example.com");
    let text = m["text"].as_str().unwrap();
    let i = text.find("FSP-").unwrap();
    let serial = &text[i..i + 27];
    assert!(text.contains("active on up to 3 computers at once"), "{text}");
    // A resent notification (same event, or same transaction in a new event) changes nothing.
    assert_eq!(w.webhook(&purchase("txn_01", 1)).status, 200);
    let mut again = purchase("txn_01", 1);
    again["event_id"] = "evt_other".into();
    assert_eq!(w.webhook(&again).status, 200);
    assert_eq!(w.net.emails().len(), 1, "not emailed twice");
    let cx = w.cx();
    assert_eq!(pollster::block_on(cx.list("", Default::default(), 100)).unwrap().len(), 1);
    // The serial works, on 3 computers at once.
    let a = ok(&w.activate(serial, "m1", "act-m1-00001"));
    let c: ActivationCert = w.verifier().verify(&a.activation, Purpose::Activation).unwrap();
    assert_eq!((c.kind, c.max_activations, c.owner.as_deref()), (LicenceKind::Perpetual, 3, Some("Ada Buyer")));
    assert_eq!(c.expires_at, None);
}

#[test]
fn paddle_signature_quantity_and_email_retry() {
    let w = world();
    // Wrong secret, or stale: refused.
    let b = purchase("txn_02", 2).to_string();
    let bad = paddle::sign("wrong", b.as_bytes(), T0);
    assert_eq!(w.call("POST", "api.filescape.app", "/v1/paddle", &[("paddle-signature", &bad)], &b).status, 401);
    let old = paddle::sign(WEBHOOK_SECRET, b.as_bytes(), T0 - 3600);
    assert_eq!(w.call("POST", "api.filescape.app", "/v1/paddle", &[("paddle-signature", &old)], &b).status, 401);
    // Email down: licences are made, Paddle is asked to retry.
    w.net.resend_fails.set(true);
    assert_eq!(w.webhook(&purchase("txn_02", 2)).status, 500);
    let cx = w.cx();
    assert_eq!(pollster::block_on(cx.list("", filescape_licence_server::store::ListFilter::NotEmailed, 100)).unwrap().len(), 2);
    // The retry emails the same two licences.
    w.net.resend_fails.set(false);
    assert_eq!(w.webhook(&purchase("txn_02", 2)).status, 200);
    assert_eq!(pollster::block_on(cx.list("", Default::default(), 100)).unwrap().len(), 2, "two units, two licences, none extra");
    assert_eq!(pollster::block_on(cx.list("", filescape_licence_server::store::ListFilter::NotEmailed, 100)).unwrap().len(), 0);
    // Other products sold through the same account don't issue anything (and are logged).
    let mut other = purchase("txn_03", 1);
    other["data"]["items"] = serde_json::json!([{ "price": { "id": "pri_other" }, "quantity": 1 }]);
    let r = w.webhook(&other);
    assert_eq!(r.status, 200);
    assert!(r.body.contains("not a Filescape purchase"), "{}", r.body);
    assert_eq!(pollster::block_on(cx.list("", Default::default(), 100)).unwrap().len(), 2);
    assert!(pollster::block_on(cx.db.first("SELECT outcome FROM webhooks WHERE event_id = 'evt_txn_03'", vec![])).unwrap().is_some(), "logged");
}

#[test]
fn refunds_are_flagged_for_the_admin() {
    let w = world();
    w.webhook(&purchase("txn_04", 1));
    let r = w.webhook(&serde_json::json!({ "event_id": "evt_adj", "event_type": "adjustment.created",
        "data": { "id": "adj_1", "action": "refund", "status": "pending_approval", "transaction_id": "txn_04" } }));
    assert!(r.body.contains("flagged 1"), "{}", r.body);
    let cx = w.cx();
    let rows = pollster::block_on(cx.list("", filescape_licence_server::store::ListFilter::Refunds, 100)).unwrap();
    assert_eq!(rows[0].refund_flag.as_deref(), Some("refund pending approval"));
    // A refund of the other product on the same Paddle account is logged and ignored.
    let r = w.webhook(&serde_json::json!({ "event_id": "evt_adj2", "event_type": "adjustment.created",
        "data": { "id": "adj_2", "action": "refund", "status": "approved", "transaction_id": "txn_other_product" } }));
    assert_eq!(r.status, 200);
    assert!(r.body.contains("not a Filescape purchase"), "{}", r.body);
    assert!(pollster::block_on(cx.db.first("SELECT outcome FROM webhooks WHERE event_id = 'evt_adj2'", vec![])).unwrap().is_some(), "logged");
    // Searching by transaction finds it.
    assert_eq!(pollster::block_on(cx.list("TXN_04", Default::default(), 100)).unwrap().len(), 1);
}

#[test]
fn perpetual_default_and_per_licence_limits_from_the_admin() {
    let w = world();
    w.admin("/settings", "perpetual_limit=25");
    w.webhook(&purchase("txn_05", 1));
    let cx = w.cx();
    let l = pollster::block_on(cx.licence_by_order("txn_05")).unwrap().unwrap();
    assert_eq!(l.lic.max_activations, 25);
    w.admin(&format!("/licence/{}/limit", l.lic.id), "max=40&reason=studio+licence");
    assert_eq!(pollster::block_on(cx.licence(&l.lic.id)).unwrap().unwrap().lic.max_activations, 40);
    assert!(w.admin("/settings", "perpetual_limit=0").header("location").unwrap().contains("between%201"));
}

#[test]
fn activations_page_flags_possible_sharing() {
    let w = world();
    w.webhook(&purchase("txn_06", 1));
    let text = serde_json::from_str::<serde_json::Value>(&w.net.emails()[0]).unwrap()["text"].as_str().unwrap().to_string();
    let i = text.find("FSP-").unwrap();
    let serial = text[i..i + 27].to_string();
    let id = pollster::block_on(w.cx().licence_by_serial(&filescape_licence::serial::normalize(&serial).unwrap().1)).unwrap().unwrap().lic.id;
    w.admin(&format!("/licence/{id}/limit"), "max=10&reason=office");
    for n in 0..6 {
        ok(&w.activate(&serial, &format!("pc-{n}"), &format!("act-pc-{n:05}")));
    }
    let page = w.call("GET", "localhost", "/admin/activations", &[], "");
    assert!(page.body.contains("possibly shared"), "{}", page.body);
}

#[test]
fn customers_get_serials_again_by_email_at_most_every_ten_minutes() {
    let w = world();
    w.webhook(&purchase("txn_07", 1));
    let before = w.net.emails().len();
    let ask = || w.call("POST", "account.filescape.app", "/find", &[], "email=ADA%40example.com");
    assert!(ask().body.contains("on their way"));
    assert_eq!(w.net.emails().len(), before + 1);
    assert!(w.net.emails().last().unwrap().contains("FSP-"));
    ask();
    assert_eq!(w.net.emails().len(), before + 1, "rate limited");
    // An unknown address gets the same answer and no email.
    assert!(w.call("POST", "account.filescape.app", "/find", &[], "email=nobody%40example.com").body.contains("on their way"));
    assert_eq!(w.net.emails().len(), before + 1);
}

#[test]
fn offline_activation_page_returns_a_response_file() {
    let w = world();
    let serial = w.temp_serial(30, 3);
    let file = serde_json::json!({ "format": OFFLINE_REQUEST_FORMAT, "request": { "serial": serial, "activation_id": "act-off-00001", "device_hash": device_hash("offline-pc"), "app_version": "2.3.0" } });
    let body = format!("request={}", filescape_licence_server::web::encode(&file.to_string()));
    let r = w.call("POST", "account.filescape.app", "/activate", &[], &body);
    assert!(r.header("content-disposition").unwrap().contains("filescape-activation-response.json"));
    let resp: ActivationResponse = serde_json::from_str(&r.body).unwrap();
    assert!(resp.consumed_use);
    let r = w.call("POST", "account.filescape.app", "/activate", &[], "request=nonsense");
    assert!(r.body.contains("a Filescape activation request file"));
}

#[test]
fn admin_needs_cloudflare_access_and_same_site_posts() {
    let mut w = world();
    // Posts from elsewhere are refused even in development.
    let r = w.call("POST", "localhost", "/admin/settings", &[("origin", "https://evil.example")], "perpetual_limit=1");
    assert_eq!(r.status, 403);
    let r = w.call("POST", "localhost", "/admin/settings", &[("origin", "http://localhost:8787"), ("sec-fetch-site", "cross-site")], "perpetual_limit=1");
    assert_eq!(r.status, 403);
    let r = w.call("POST", "localhost", "/admin/settings", &[("origin", "null")], "perpetual_limit=1");
    assert_eq!(r.status, 403);
    let r = w.call("POST", "localhost", "/admin/settings", &[("origin", "null"), ("sec-fetch-site", "same-origin")], "perpetual_limit=1");
    assert_ne!(r.status, 403, "{}", r.body);
    // Production: no token, no entry.
    w.cfg.dev = false;
    assert_eq!(w.call("GET", "admin.filescape.app", "/", &[], "").status, 403);
    w.cfg.access = Some(AccessConfig { team_domain: "filescape.cloudflareaccess.com".into(), audience: "aud123".into() });
    assert_eq!(w.call("GET", "admin.filescape.app", "/", &[], "").status, 403);
    // A real RS256 token from the team's key gets in.
    let kp = ring::signature::RsaKeyPair::from_der(include_bytes!("access-test-key.der")).unwrap();
    let pubk = ring::rsa::PublicKeyComponents::<Vec<u8>>::from(kp.public());
    let enc = |b: &[u8]| data_encoding::BASE64URL_NOPAD.encode(b);
    *w.net.access_keys.borrow_mut() = serde_json::json!({ "keys": [ { "kid": "k1", "kty": "RSA", "alg": "RS256", "n": enc(&pubk.n), "e": enc(&pubk.e) } ] }).to_string();
    let token = |aud: &str, exp: i64| {
        let h = enc(br#"{"alg":"RS256","kid":"k1","typ":"JWT"}"#);
        let p = enc(serde_json::json!({ "aud": [aud], "email": "rich@filescape.app", "exp": exp, "iss": "https://filescape.cloudflareaccess.com" }).to_string().as_bytes());
        let msg = format!("{h}.{p}");
        let mut sig = vec![0; kp.public().modulus_len()];
        kp.sign(&ring::signature::RSA_PKCS1_SHA256, &ring::rand::SystemRandom::new(), msg.as_bytes(), &mut sig).unwrap();
        format!("{msg}.{}", enc(&sig))
    };
    let good = token("aud123", T0 + 3600);
    let r = w.call("GET", "admin.filescape.app", "/", &[("cf-access-jwt-assertion", &good)], "");
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(r.body.contains("rich@filescape.app"));
    for bad in [token("other-app", T0 + 3600), token("aud123", T0 - 1), format!("{}x", &good[..good.len() - 2])] {
        assert_eq!(w.call("GET", "admin.filescape.app", "/", &[("cf-access-jwt-assertion", &bad)], "").status, 403);
    }
    // The dev path prefixes don't exist in production.
    assert_ne!(w.call("GET", "api.filescape.app", "/admin/", &[], "").status, 200);
}

#[test]
fn health_and_unknown_routes() {
    let w = world();
    let r = w.call("GET", "api.filescape.app", "/v1/health", &[], "");
    assert!(r.body.contains(w.cfg.signer.key_id()));
    assert_eq!(w.call("GET", "api.filescape.app", "/v1/activate", &[], "").status, 405);
    assert_eq!(w.call("GET", "api.filescape.app", "/nope", &[], "").status, 404);
    assert_eq!(w.call("GET", "account.filescape.app", "/thanks", &[], "").status, 200);
    assert_eq!(rejection(&w.call("POST", "api.filescape.app", "/v1/activate", &[], "not json")), Rejection::BadSerial);
}

/// The signed status statement in an error reply, if any.
fn status_of(w: &World, r: &Resp) -> Option<filescape_licence::model::StatusStatement> {
    let v: serde_json::Value = serde_json::from_str(&r.body).ok()?;
    let env: filescape_licence::sign::Envelope = serde_json::from_value(v.get("status")?.clone()).ok()?;
    w.verifier().verify(&env, Purpose::Status).ok()
}

#[test]
fn only_revoked_and_deactivated_come_with_a_signed_statement() {
    let w = world();
    let serial = w.temp_serial(30, 3);
    ok(&w.activate(&serial, "m1", "act-m1-00001"));
    ok(&w.activate(&serial, "m2", "act-m2-00001"));
    let check = |id: &str, m: &str| w.api("/v1/validate", &serde_json::json!({ "activation_id": id, "device_hash": device_hash(m) }));
    // Unknown activations and other devices get a bare error, which the app ignores.
    assert!(status_of(&w, &check("act-nope-0001", "m1")).is_none());
    assert!(status_of(&w, &check("act-m1-00001", "someone-else")).is_none());
    // Deactivated: signed, for that activation and device.
    w.api("/v1/deactivate", &serde_json::json!({ "activation_id": "act-m2-00001", "device_hash": device_hash("m2") }));
    let st = status_of(&w, &check("act-m2-00001", "m2")).expect("signed");
    assert_eq!((st.status, st.activation_id.as_str(), st.device_hash), (Rejection::Deactivated, "act-m2-00001", device_hash("m2")));
    // Revoked: signed too.
    let cx = w.cx();
    let id = pollster::block_on(cx.licence_by_serial(&filescape_licence::serial::normalize(&serial).unwrap().1)).unwrap().unwrap().lic.id;
    w.admin(&format!("/licence/{id}/revoke"), "reason=refund");
    let st = status_of(&w, &check("act-m1-00001", "m1")).expect("signed");
    assert_eq!((st.status, st.licence_id), (Rejection::Revoked, id));
    // Expiry isn't a reason to take anything away: no statement.
    w.now.set(T0 + 31 * DAY);
    w.admin(&format!("/licence/{}/reinstate", st_licence(&w, &serial)), "reason=x");
    assert!(status_of(&w, &check("act-m1-00001", "m1")).is_none());
}

fn st_licence(w: &World, serial: &str) -> String {
    pollster::block_on(w.cx().licence_by_serial(&filescape_licence::serial::normalize(serial).unwrap().1)).unwrap().unwrap().lic.id
}

#[test]
fn a_failed_buyer_lookup_still_issues_the_licence_and_a_retry_emails_it() {
    let w = world();
    w.net.lookup_fails.set(true);
    let r = w.webhook(&purchase("txn_lookup", 1));
    assert_eq!(r.status, 500, "Paddle should retry: {}", r.body);
    let cx = w.cx();
    let row = pollster::block_on(cx.licence_by_order("txn_lookup")).unwrap().expect("issued before the lookup");
    assert!(row.lic.email.is_none() && row.emailed_at.is_none());
    assert_eq!(pollster::block_on(cx.list("", filescape_licence_server::store::ListFilter::NotEmailed, 100)).unwrap().len(), 1);
    // Paddle's retry: same licence, now with the buyer, emailed once.
    w.net.lookup_fails.set(false);
    let r = w.webhook(&purchase("txn_lookup", 1));
    assert_eq!(r.status, 200, "{}", r.body);
    let again = pollster::block_on(cx.licence_by_order("txn_lookup")).unwrap().unwrap();
    assert_eq!(again.lic.id, row.lic.id);
    assert_eq!(again.lic.email.as_deref(), Some("ada@example.com"));
    assert_eq!(again.lic.owner.as_deref(), Some("Ada Buyer"));
    assert!(again.emailed_at.is_some());
    assert_eq!(w.net.emails().len(), 1);
}

#[test]
fn approved_refunds_and_chargebacks_revoke_and_a_reversal_reinstates() {
    let w = world();
    let adj = |evt: &str, action: &str, status: &str, txn: &str, kind: &str| {
        w.webhook(&serde_json::json!({ "event_id": evt, "event_type": "adjustment.updated",
            "data": { "id": format!("adj_{evt}"), "action": action, "status": status, "type": kind, "transaction_id": txn } }))
    };
    let cx = w.cx();
    let revoked = |txn: &str| pollster::block_on(cx.licence_by_order(txn)).unwrap().unwrap().lic.revoked_at.is_some();
    w.webhook(&purchase("txn_r1", 1));
    assert!(adj("e1", "refund", "pending_approval", "txn_r1", "full").body.contains("flagged"));
    assert!(!revoked("txn_r1"));
    assert!(adj("e2", "refund", "approved", "txn_r1", "partial").body.contains("flagged"));
    assert!(!revoked("txn_r1"), "a partial refund only flags");
    assert!(adj("e3", "refund", "approved", "txn_r1", "full").body.contains("revoked"));
    assert!(revoked("txn_r1"));
    // A chargeback, then its reversal.
    w.webhook(&purchase("txn_r2", 1));
    assert!(adj("e4", "chargeback_warning", "approved", "txn_r2", "full").body.contains("flagged"));
    assert!(!revoked("txn_r2"));
    adj("e5", "chargeback", "approved", "txn_r2", "full");
    assert!(revoked("txn_r2"));
    assert!(adj("e6", "chargeback_reverse", "approved", "txn_r2", "full").body.contains("reinstated"));
    assert!(!revoked("txn_r2"));
    // A reversal never undoes a revoke made for another reason.
    adj("e7", "chargeback_reverse", "approved", "txn_r1", "full");
    assert!(revoked("txn_r1"));
}

#[test]
fn perpetual_seats_free_up_when_a_computer_is_released() {
    let w = world();
    w.webhook(&purchase("txn_10", 1));
    let text = serde_json::from_str::<serde_json::Value>(&w.net.emails()[0]).unwrap()["text"].as_str().unwrap().to_string();
    let i = text.find("FSP-").unwrap();
    let serial = text[i..i + 27].to_string();
    for n in 1..=3 {
        let a = ok(&w.activate(&serial, &format!("pc-{n}"), &format!("act-pc-{n:05}")));
        let c: ActivationCert = w.verifier().verify(&a.activation, Purpose::Activation).unwrap();
        assert_eq!((c.activations_used, c.max_activations), (n, 3));
    }
    assert_eq!(rejection(&w.activate(&serial, "pc-4", "act-pc-00004")), Rejection::ActivationLimitReached);
    // Deactivating in the app frees the seat.
    w.now.set(T0 + DAY);
    let r = w.api("/v1/deactivate", &serde_json::json!({ "activation_id": "act-pc-00001", "device_hash": device_hash("pc-1") }));
    assert_eq!(r.status, 200, "{}", r.body);
    ok(&w.activate(&serial, "pc-4", "act-pc-00004"));
    // A second release the same week keeps the seat for 7 days.
    let r = w.api("/v1/deactivate", &serde_json::json!({ "activation_id": "act-pc-00002", "device_hash": device_hash("pc-2") }));
    assert_eq!(r.status, 200);
    assert_eq!(rejection(&w.activate(&serial, "pc-5", "act-pc-00005")), Rejection::ActivationLimitReached);
    w.now.set(T0 + 8 * DAY + 1);
    let a = ok(&w.activate(&serial, "pc-5", "act-pc-00005"));
    let c: ActivationCert = w.verifier().verify(&a.activation, Purpose::Activation).unwrap();
    assert_eq!(c.activations_used, 3);
    // Two racing for the last seat after a release: one wins.
    let r = w.api("/v1/deactivate", &serde_json::json!({ "activation_id": "act-pc-00003", "device_hash": device_hash("pc-3") }));
    assert_eq!(r.status, 200);
    let req = |m: &str, id: &str| ActivationRequest { serial: serial.clone(), activation_id: id.into(), device_hash: device_hash(m), app_version: "2.3.0".into(), os: None };
    let cx = w.cx();
    let (a, b) = pollster::block_on(futures::future::join(cx.activate(&req("pc-6", "act-pc-00006")), cx.activate(&req("pc-7", "act-pc-00007"))));
    assert_eq!([a.is_ok(), b.is_ok()].iter().filter(|x| **x).count(), 1);
}

fn session_cookie(r: &Resp) -> String {
    let c = r.header("set-cookie").expect("cookie set");
    assert!(c.contains("HttpOnly") && c.contains("SameSite=Lax"), "{c}");
    c.split(';').next().unwrap().to_string()
}

#[test]
fn customers_sign_in_with_an_emailed_link_and_release_computers() {
    let w = world();
    w.webhook(&purchase("txn_11", 1));
    let text = serde_json::from_str::<serde_json::Value>(&w.net.emails()[0]).unwrap()["text"].as_str().unwrap().to_string();
    let i = text.find("FSP-").unwrap();
    let serial = text[i..i + 27].to_string();
    let act = |m: &str, id: &str, os: &str| {
        w.api("/v1/activate", &serde_json::json!({ "serial": serial, "activation_id": id, "device_hash": device_hash(m), "app_version": "2.4.0", "os": os }))
    };
    ok(&act("mac", "act-mac-0001", "macOS"));
    ok(&act("win", "act-win-0001", "Windows"));
    ok(&act("old", "act-old-0001", "Plan 9"));
    let acc = |method: &str, path: &str, cookie: &str, body: &str| w.call(method, "account.filescape.app", path, &[("cookie", cookie), ("origin", "https://account.filescape.app")], body);
    // Unknown addresses get the same answer and no email.
    let before = w.net.emails().len();
    assert!(acc("POST", "/login", "", "email=nobody%40example.com").body.contains("sign-in link is on its way"));
    assert_eq!(w.net.emails().len(), before);
    // The buyer gets a link.
    assert!(acc("POST", "/login", "", "email=ada%40example.com").body.contains("sign-in link is on its way"));
    let mail = w.net.emails().last().unwrap().clone();
    let m: serde_json::Value = serde_json::from_str(&mail).unwrap();
    let body = m["text"].as_str().unwrap();
    let i = body.find("/signin?t=").unwrap() + "/signin?t=".len();
    let t: String = body[i..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect();
    // Opening the link doesn't spend it; pressing Sign in does, once.
    let page = acc("GET", &format!("/signin?t={t}"), "", "");
    assert!(page.body.contains("Sign in"));
    let r = acc("POST", "/signin", "", &format!("t={t}"));
    assert_eq!(r.status, 303, "{}", r.body);
    let cookie = session_cookie(&r);
    assert!(acc("POST", "/signin", "", &format!("t={t}")).body.contains("expired or was already used"));
    // Signed in: the licence, its computers, 3 of 3 active. Unknown OS names aren't shown.
    let home = acc("GET", "/", &cookie, "");
    assert!(home.body.contains("<b>3 of 3</b>") && home.body.contains("Active now"), "{}", home.body);
    assert!(home.body.contains("macOS") && home.body.contains("Windows") && !home.body.contains("Plan 9"));
    assert!(!home.body.contains(&serial), "the full serial isn't shown");
    // Another site can't post the form.
    let evil = w.call("POST", "account.filescape.app", "/release", &[("cookie", &cookie), ("origin", "https://evil.example")], "activation=act-mac-0001");
    assert_eq!(evil.status, 403);
    // Browsers that hide the origin send "null": allowed only when Sec-Fetch-Site vouches for it.
    let hidden = w.call("POST", "account.filescape.app", "/release", &[("cookie", &cookie), ("origin", "null")], "activation=act-none");
    assert_eq!(hidden.status, 403);
    let cross = w.call("POST", "account.filescape.app", "/release", &[("cookie", &cookie), ("origin", "null"), ("sec-fetch-site", "cross-site")], "activation=act-none");
    assert_eq!(cross.status, 403);
    let same = w.call("POST", "account.filescape.app", "/release", &[("cookie", &cookie), ("origin", "null"), ("sec-fetch-site", "same-origin")], "activation=act-none");
    assert_ne!(same.status, 403, "{}", same.body);
    // Release the Mac: the seat frees and the Mac's next check finds it ended.
    let r = acc("POST", "/release", &cookie, "activation=act-mac-0001");
    assert_eq!(r.status, 303);
    assert!(acc("GET", "/", &cookie, "").body.contains("<b>2 of 3</b>"));
    assert_eq!(rejection(&w.api("/v1/validate", &serde_json::json!({ "activation_id": "act-mac-0001", "device_hash": device_hash("mac") }))), Rejection::Deactivated);
    ok(&act("new", "act-new-0001", "Linux"));
    // Without the cookie (or after signing out) nothing can be released.
    assert_eq!(acc("POST", "/release", "", "activation=act-win-0001").status, 303);
    acc("POST", "/signout", &cookie, "");
    assert!(acc("GET", "/", &cookie, "").body.contains("Email me a sign-in link"));
    assert_eq!(acc("POST", "/release", &cookie, "activation=act-win-0001").status, 303);
    ok(&w.api("/v1/validate", &serde_json::json!({ "activation_id": "act-win-0001", "device_hash": device_hash("win") })));
    // Links expire after 15 minutes.
    w.now.set(T0 + 2 * DAY);
    acc("POST", "/login", "", "email=ada%40example.com");
    let m: serde_json::Value = serde_json::from_str(w.net.emails().last().unwrap()).unwrap();
    let body = m["text"].as_str().unwrap();
    let i = body.find("/signin?t=").unwrap() + "/signin?t=".len();
    let t: String = body[i..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect();
    w.now.set(T0 + 2 * DAY + 16 * 60);
    assert!(acc("POST", "/signin", "", &format!("t={t}")).body.contains("expired"));
}

#[test]
fn the_release_workflow_announces_with_its_token_only() {
    let mut w = world();
    let form = format!("version=v0.4.0&released_at={}&notes_url=https%3A%2F%2Ffilescape.app%2Fwhats-new", T0 - 600);
    let post = |w: &World, auth: Option<&str>, body: &str| {
        let h = auth.map(|a| format!("Bearer {a}"));
        let headers: Vec<(&str, &str)> = h.as_deref().map(|h| vec![("authorization", h)]).unwrap_or_default();
        w.call("POST", "api.filescape.app", "/v1/admin/release", &headers, body)
    };
    // No RELEASE_TOKEN set: the endpoint doesn't exist.
    assert_eq!(post(&w, Some("anything"), &form).status, 404);
    let token = "t".repeat(40);
    w.cfg.release_token = Some(token.clone());
    assert_eq!(post(&w, None, &form).status, 401);
    assert_eq!(post(&w, Some("wrong"), &form).status, 401);
    assert_eq!(post(&w, Some(&format!("{token}x")), &form).status, 401);
    assert_eq!(w.call("GET", "api.filescape.app", "/v1/release", &[], "").status, 404, "nothing announced by refused calls");
    // The same checks as the admin form.
    let r = post(&w, Some(&token), "version=0.4.0&released_at=2030-01-01");
    assert_eq!(r.status, 400);
    assert!(r.body.contains("future"), "{}", r.body);
    // Listing only, then announcing.
    let r = post(&w, Some(&token), &format!("{form}&list_only=1"));
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(r.body.contains("\"announced\":false"));
    assert_eq!(w.call("GET", "api.filescape.app", "/v1/release", &[], "").status, 404);
    let r = post(&w, Some(&token), &form);
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(r.body.contains("\"version\":\"0.4.0\""), "{}", r.body);
    let r = w.call("GET", "api.filescape.app", "/v1/release", &[], "");
    assert_eq!(r.status, 200);
    let env: filescape_licence::sign::Envelope = serde_json::from_value(serde_json::from_str::<serde_json::Value>(&r.body).unwrap()["release"].clone()).unwrap();
    let m: filescape_licence::release::ReleaseManifest = w.verifier().verify(&env, Purpose::Release).unwrap();
    assert_eq!((m.version.as_str(), m.released_at), ("0.4.0", T0 - 600));
    // It's recorded as the workflow's doing, like any other setting change.
    assert!(w.call("GET", "localhost", "/admin/releases", &[], "").body.contains("0.4.0"));
    assert_eq!(w.call("GET", "api.filescape.app", "/v1/admin/release", &[], "").status, 405);
}

#[test]
fn releases_are_announced_signed_and_only_with_filescape_links() {
    use filescape_licence::release::ReleaseManifest;
    let w = world();
    // Nothing announced yet: the app shows no notice.
    let r = w.call("GET", "api.filescape.app", "/v1/release", &[], "");
    assert_eq!(r.status, 404);
    // Bad input is refused with a reason.
    for (form, why) in [
        ("version=soon&released_at=2026-11-20", "look%20like"),
        ("version=0.3.0&released_at=yesterday", "release%20date"),
        ("version=0.3.0&released_at=2030-01-01", "future"),
        ("version=0.3.0&released_at=2026-11-20&notes_url=https%3A%2F%2Fevil.example%2F", "filescape.app"),
    ] {
        let r = w.admin("/releases", form);
        assert!(r.header("location").unwrap().contains(why), "{form}: {:?}", r.header("location"));
    }
    assert_eq!(w.call("GET", "api.filescape.app", "/v1/release", &[], "").status, 404);
    // Announce one.
    let r = w.admin("/releases", "version=v0.3.0&released_at=2026-11-20&summary=Faster+scans&notes_url=https%3A%2F%2Ffilescape.app%2Fwhats-new&linux=https%3A%2F%2Ffilescape.app%2F%23download");
    assert!(r.header("location").unwrap().contains("now%20announced"));
    w.now.set(T0 + DAY);
    let r = w.call("GET", "api.filescape.app", "/v1/release", &[], "");
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("public, max-age=300"));
    let env: filescape_licence::sign::Envelope = serde_json::from_value(serde_json::from_str::<serde_json::Value>(&r.body).unwrap()["release"].clone()).unwrap();
    let m: ReleaseManifest = w.verifier().verify(&env, Purpose::Release).unwrap();
    assert_eq!(m.version, "0.3.0");
    assert_eq!(m.released_at, T0 - 3 * DAY);
    assert_eq!(m.signed_at, T0 + DAY, "signed fresh for each request");
    assert_eq!(m.summary.as_deref(), Some("Faster scans"));
    assert_eq!(m.notes(), Some("https://filescape.app/whats-new"));
    assert_eq!(m.download_for("linux"), "https://filescape.app/#download");
    // Copies of Filescape from before dl.filescape.app get the counted links too.
    assert_eq!(m.download_for("windows"), "https://dl.filescape.app/windows?via=app");
    // It can't pass as anything that unlocks features.
    assert!(w.verifier().verify::<ActivationCert>(&env, Purpose::Activation).is_err());
    // The admin page shows it, and it can be withdrawn.
    assert!(w.call("GET", "localhost", "/admin/releases", &[], "").body.contains("0.3.0"));
    w.admin("/releases", "withdraw=1");
    assert_eq!(w.call("GET", "api.filescape.app", "/v1/release", &[], "").status, 404);
    // Exact Unix seconds work too.
    w.admin("/releases", &format!("version=0.3.1&released_at={}", T0 + 3600));
    let r = w.call("GET", "api.filescape.app", "/v1/release", &[], "");
    let env: filescape_licence::sign::Envelope = serde_json::from_value(serde_json::from_str::<serde_json::Value>(&r.body).unwrap()["release"].clone()).unwrap();
    assert_eq!(w.verifier().verify::<ReleaseManifest>(&env, Purpose::Release).unwrap().released_at, T0 + 3600);
    assert_eq!(w.call("POST", "api.filescape.app", "/v1/release", &[], "").status, 405);
}

// ---------- contact form ----------

impl World {
    fn contact(&self, form: &str, json: bool, ip: &str) -> Resp {
        let mut h = vec![("origin", "https://filescape.app"), ("content-type", "application/x-www-form-urlencoded"), ("cf-connecting-ip", ip)];
        if json {
            h.push(("accept", "application/json"));
        }
        self.call("POST", "api.filescape.app", "/v1/contact", &h, form)
    }

    fn message_ids(&self) -> Vec<String> {
        pollster::block_on(self.db.all("SELECT id FROM messages ORDER BY created_at", vec![])).unwrap().iter().map(|r| r["id"].as_str().unwrap().to_string()).collect()
    }
}

const MSG: &str = "name=Ada+Buyer&email=Ada%40Example.com&topic=Bug+report&message=The+map+is+blank+on+my+NAS.&elapsed=9000";

#[test]
fn contact_form_stores_notifies_and_is_answered_from_the_admin_site() {
    let w = world();
    let r = w.contact(MSG, true, "203.0.113.9");
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("access-control-allow-origin"), Some("https://filescape.app"));
    let ids = w.message_ids();
    assert_eq!(ids.len(), 1);
    let id = &ids[0];

    // The owner is told, with a link to the admin site and no Reply-To that would leak their address.
    let mails = w.net.emails();
    assert_eq!(mails.len(), 1);
    let n: serde_json::Value = serde_json::from_str(&mails[0]).unwrap();
    assert_eq!(n["to"][0], "owner@example.net");
    assert!(n.get("reply_to").is_none());
    assert!(n["text"].as_str().unwrap().contains(&format!("https://admin.filescape.app/messages/{id}")));
    assert!(n["text"].as_str().unwrap().contains("The map is blank on my NAS."));

    // The admin lists it as new, shows it, and replies.
    let list = w.call("GET", "localhost", "/admin/messages", &[], "");
    assert!(list.body.contains("ada@example.com") && list.body.contains("New"), "{}", list.body);
    assert!(w.call("GET", "localhost", "/admin/", &[], "").body.contains("1 new message"));
    let page = w.call("GET", "localhost", &format!("/admin/messages/{id}"), &[], "");
    assert!(page.body.contains("The map is blank on my NAS."));
    let r = w.admin(&format!("/messages/{id}/reply"), "reply=Thanks%2C+fixed+in+0.3.");
    assert_eq!(r.status, 303);
    let mails = w.net.emails();
    let reply: serde_json::Value = serde_json::from_str(mails.last().unwrap()).unwrap();
    assert_eq!(reply["to"][0], "ada@example.com");
    let text = reply["text"].as_str().unwrap();
    assert!(text.contains("Thanks, fixed in 0.3.") && text.contains("> The map is blank on my NAS.") && text.contains("https://filescape.app/contact"));
    assert!(!text.contains("owner@example.net"));
    let page = w.call("GET", "localhost", &format!("/admin/messages/{id}"), &[], "");
    assert!(page.body.contains("Answered") && page.body.contains("Thanks, fixed in 0.3."));

    // Close hides it from the open list; delete removes it and its replies.
    w.admin(&format!("/messages/{id}/close"), "");
    assert!(!w.call("GET", "localhost", "/admin/messages", &[], "").body.contains("ada@example.com"));
    assert!(w.call("GET", "localhost", "/admin/messages?f=all", &[], "").body.contains("ada@example.com"));
    w.admin(&format!("/messages/{id}/delete"), "");
    assert!(w.message_ids().is_empty());
    let left = pollster::block_on(w.db.all("SELECT count(*) AS n FROM message_replies", vec![])).unwrap();
    assert_eq!(left[0]["n"], 0);
}

#[test]
fn contact_form_refuses_bad_input_other_sites_and_floods() {
    let w = world();
    // Without the page's script the browser is sent back to the page with the outcome.
    let r = w.contact("email=nope&message=Hello+there+friend", false, "203.0.113.1");
    assert_eq!(r.status, 303);
    assert_eq!(r.header("location"), Some("https://filescape.app/contact?error=email"));
    let r = w.contact("email=a%40b.co&message=short", true, "203.0.113.1");
    assert_eq!(r.status, 400);
    assert!(r.body.contains("\"message\""));
    let r = w.contact("email=a%40b.co&message=A+long+enough+message.", false, "203.0.113.1");
    assert_eq!(r.header("location"), Some("https://filescape.app/contact?sent=1"));

    // Another site can't post it.
    let r = w.call("POST", "api.filescape.app", "/v1/contact", &[("origin", "https://evil.example")], MSG);
    assert_eq!(r.status, 403);

    // Honeypot and too-fast posts look sent but aren't kept.
    assert_eq!(w.contact(&format!("{MSG}&website=http%3A%2F%2Fspam"), true, "203.0.113.2").status, 200);
    assert_eq!(w.contact("email=b%40b.co&message=A+long+enough+message.&elapsed=400", true, "203.0.113.2").status, 200);
    assert_eq!(w.message_ids().len(), 1);

    // Five an hour from one address or one IP.
    for i in 0..5 {
        let r = w.contact(&format!("email=c{i}%40b.co&message=A+long+enough+message."), true, "198.51.100.7");
        assert_eq!(r.status, 200, "{i}: {}", r.body);
    }
    let r = w.contact("email=z%40b.co&message=A+long+enough+message.", true, "198.51.100.7");
    assert_eq!(r.status, 429);
    w.now.set(w.now.get() + 3601);
    assert_eq!(w.contact("email=z%40b.co&message=A+long+enough+message.", true, "198.51.100.7").status, 200);

    // Only a keyed hash of the IP is stored.
    let rows = pollster::block_on(w.db.all("SELECT ip_hash, topic FROM messages", vec![])).unwrap();
    assert!(rows.iter().all(|r| !r["ip_hash"].as_str().unwrap().contains("198.51")));
    assert!(rows.iter().all(|r| r["topic"] == "Other"));
}

#[test]
fn contact_form_checks_turnstile_when_configured() {
    let mut w = world();
    w.cfg.contact.turnstile_secret = Some("0x4AAA-secret".into());
    let r = w.contact(MSG, true, "203.0.113.9");
    assert_eq!(r.status, 400);
    assert!(r.body.contains("challenge"));
    // The fake network answers 404 to siteverify, which is an error, not a pass.
    let r = w.contact(&format!("{MSG}&cf-turnstile-response=tok"), true, "203.0.113.9");
    assert_eq!(r.status, 500);
    assert!(w.message_ids().is_empty());
}

// ---- Maintenance ----

fn bought(w: &World, txn: &str) -> (String, String) {
    assert_eq!(w.webhook(&purchase(txn, 1)).status, 200);
    let m: serde_json::Value = serde_json::from_str(w.net.emails().last().unwrap()).unwrap();
    let text = m["text"].as_str().unwrap();
    let i = text.find("FSP-").unwrap();
    let serial = text[i..i + 27].to_string();
    let id = pollster::block_on(w.cx().licence_by_order(txn)).unwrap().unwrap().lic.id;
    (serial, id)
}

fn until_of(w: &World, id: &str) -> i64 {
    let r = pollster::block_on(w.cx().licence(id)).unwrap().unwrap();
    let u = r.lic.validity.updates_until().unwrap();
    let col = w.db.0.query_row("SELECT maintenance_until FROM licences WHERE id = ?1", [id], |r| r.get::<_, i64>(0)).unwrap();
    assert_eq!(u, col, "the cached column follows the certificate date");
    u
}

fn renew(w: &World, id: &str, txn: &str) -> filescape_licence_server::maintenance::Outcome {
    use filescape_licence::maintenance::Grant;
    use filescape_licence_server::maintenance::NewGrant;
    let g = NewGrant { grant: Grant::renewal(w.now.get(), 12), txn: Some(txn), amount: Some("2.99"), currency: Some("USD"), actor: "paddle", reason: "" };
    pollster::block_on(w.cx().add_grant(id, &g, Some(730))).unwrap()
}

#[test]
fn a_purchase_records_twelve_calendar_months_of_maintenance() {
    let w = world();
    let (_, id) = bought(&w, "txn_m1");
    assert_eq!(until_of(&w, &id), filescape_licence::maintenance::add_months(T0, 12));
    let g = pollster::block_on(w.cx().grants_of(&id)).unwrap();
    assert_eq!(g.len(), 1);
    assert_eq!(g[0].grant.kind, filescape_licence::maintenance::GrantKind::Purchase);
    assert_eq!(g[0].after_until, Some(until_of(&w, &id)));
}

#[test]
fn renewals_extend_the_same_licence_and_reach_installed_apps_at_the_weekly_check() {
    use filescape_licence::maintenance::add_months;
    use filescape_licence_server::maintenance::Outcome;
    let w = world();
    let (serial, id) = bought(&w, "txn_m2");
    let first = ok(&w.activate(&serial, "m1", "act-m1-00001"));
    let c: ActivationCert = w.verifier().verify(&first.activation, Purpose::Activation).unwrap();
    let end = add_months(T0, 12);
    assert_eq!(c.updates_until, Some(end));

    // Renew before expiry: +12 months on the end date.
    w.now.set(T0 + 100 * DAY);
    assert_eq!(renew(&w, &id, "txn_r1"), Outcome::Applied { before: end, after: add_months(end, 12) });
    // The same payment again (resent, or a second delivery) changes nothing.
    assert_eq!(renew(&w, &id, "txn_r1"), Outcome::AlreadyDone);
    // Stacked while active.
    assert_eq!(renew(&w, &id, "txn_r2"), Outcome::Applied { before: add_months(end, 12), after: add_months(end, 24) });
    // More than 2 years ahead: refused.
    assert!(matches!(renew(&w, &id, "txn_r3"), Outcome::Refused(filescape_licence::maintenance::RenewRefusal::TooFarAhead)));

    // Same serial, same activation: the weekly check returns the new date.
    let v = ok(&w.api("/v1/validate", &serde_json::json!({ "activation_id": "act-m1-00001", "device_hash": device_hash("m1") })));
    let c: ActivationCert = w.verifier().verify(&v.activation, Purpose::Activation).unwrap();
    assert_eq!((c.updates_until, c.activation_id.as_str(), c.activations_used), (Some(add_months(end, 24)), "act-m1-00001", 1));
    let lic = pollster::block_on(w.cx().licence(&id)).unwrap().unwrap();
    assert_eq!(lic.lic.serial_hint, filescape_licence::serial::hint(&serial));
    assert_eq!(pollster::block_on(w.cx().activations_of(&id)).unwrap().len(), 1, "devices untouched");
}

#[test]
fn renewing_after_a_gap_starts_from_the_payment_and_on_the_last_day_still_extends() {
    use filescape_licence::maintenance::add_months;
    use filescape_licence_server::maintenance::Outcome;
    let w = world();
    let (_, id) = bought(&w, "txn_m3");
    let end = add_months(T0, 12);
    // On the expiry date, a few hours after the end time.
    w.now.set(end + 3 * 3600);
    assert_eq!(renew(&w, &id, "txn_g1"), Outcome::Applied { before: end, after: add_months(end, 12) });
    // Two years after that ended: a new period from today, nothing owed for the gap.
    let later = add_months(end, 12) + 2 * 365 * DAY;
    w.now.set(later);
    assert_eq!(renew(&w, &id, "txn_g2"), Outcome::Applied { before: add_months(end, 12), after: add_months(later, 12) });
}

#[test]
fn temporary_and_revoked_licences_cannot_be_renewed() {
    use filescape_licence::maintenance::RenewRefusal;
    use filescape_licence_server::maintenance::Outcome;
    let w = world();
    let tmp = w.temp_serial(30, 3);
    let tid = st_licence(&w, &tmp);
    assert_eq!(renew(&w, &tid, "txn_t1"), Outcome::Refused(RenewRefusal::Temporary));
    let (_, id) = bought(&w, "txn_m4");
    w.admin(&format!("/licence/{id}/revoke"), "reason=refunded");
    assert_eq!(renew(&w, &id, "txn_t2"), Outcome::Refused(RenewRefusal::Revoked));
    assert!(pollster::block_on(w.cx().grant_by_txn("txn_t2")).unwrap().is_none());
}

#[test]
fn a_refunded_renewal_comes_out_of_the_ledger_and_never_the_purchase() {
    use filescape_licence::maintenance::add_months;
    use filescape_licence_server::maintenance::Outcome;
    let w = world();
    let (_, id) = bought(&w, "txn_m5");
    let end = add_months(T0, 12);
    w.now.set(T0 + 10 * DAY);
    renew(&w, &id, "txn_a");
    renew(&w, &id, "txn_b");
    assert_eq!(until_of(&w, &id), add_months(end, 24));
    let (lid, o) = pollster::block_on(w.cx().reverse_txn("txn_a", "paddle", "refund")).unwrap().unwrap();
    assert_eq!(lid, id);
    assert_eq!(o, Outcome::Applied { before: add_months(end, 24), after: add_months(end, 12) });
    assert_eq!(pollster::block_on(w.cx().reverse_txn("txn_a", "paddle", "refund")).unwrap().unwrap().1, Outcome::AlreadyDone);
    // An admin can't reverse the purchase or a paid renewal.
    let grants = pollster::block_on(w.cx().grants_of(&id)).unwrap();
    for g in &grants {
        if g.reversed_at.is_none() {
            let r = w.admin(&format!("/licence/{id}/reverse-grant"), &format!("grant={}&reason=oops", g.id));
            assert!(r.header("location").unwrap().contains("Only%20complimentary"), "{:?}", r.header("location"));
        }
    }
    assert_eq!(until_of(&w, &id), add_months(end, 12));
}

#[test]
fn admins_add_and_reverse_complimentary_maintenance_with_a_reason() {
    use filescape_licence::maintenance::add_months;
    let w = world();
    let (_, id) = bought(&w, "txn_m6");
    let (_, id2) = bought(&w, "txn_m7");
    let end = add_months(T0, 12);
    let r = w.admin(&format!("/licence/{id}/extend"), "months=0&days=30&reason=");
    assert!(r.header("location").unwrap().contains("Give%20a%20reason"));
    let r = w.admin(&format!("/licence/{id}/extend"), "months=0&days=30&reason=support+gesture");
    assert!(r.header("location").unwrap().contains("Maintenance%20changed"), "{:?}", r.header("location"));
    assert_eq!(until_of(&w, &id), end + 30 * DAY);
    let page = w.call("GET", "localhost", &format!("/admin/licence/{id}"), &[], "");
    assert!(page.body.contains("Complimentary extension +30 days") && page.body.contains("support gesture"), "{}", page.body);
    let ev = pollster::block_on(w.cx().events_of(&id)).unwrap();
    assert!(ev.iter().any(|e| e.what == "maintenance" && e.detail.contains("→") && e.actor.as_deref() == Some("dev")));
    // Reverse it: back to the purchased date, not below.
    let g = pollster::block_on(w.cx().grants_of(&id)).unwrap().into_iter().find(|g| g.grant.admin_reversible()).unwrap();
    w.admin(&format!("/licence/{id}/reverse-grant"), &format!("grant={}&reason=wrong+licence", g.id));
    assert_eq!(until_of(&w, &id), end);
    // Bulk: each licence from its own date; temporary and unknown IDs are reported, not extended.
    let tmp = st_licence(&w, &w.temp_serial(30, 3));
    let r = w.admin("/maintenance", &format!("ids={id}%0A{id2}%0A{id2}%0A{tmp}%0Anope&months=1&days=0&reason=outage"));
    let loc = r.header("location").unwrap().to_string();
    assert!(loc.contains("Extended%202%20of%204"), "{loc}");
    assert_eq!(until_of(&w, &id), add_months(end, 1));
    assert_eq!(until_of(&w, &id2), add_months(end, 1));
}

#[test]
fn the_migration_keeps_existing_licences_dates() {
    // A database as it was before 0004, with one perpetual licence issued on the old 30.44-day rule.
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    for m in &SCHEMA[..3] {
        conn.execute_batch(m).unwrap();
    }
    let old_until = T0 + 12 * 2_629_746;
    conn.execute(
        "INSERT INTO licences (id, serial_hash, serial_hint, kind, validity, issued_at, max_activations) VALUES ('L1', 'h1', 'AAAA', 'perpetual', ?1, ?2, 3), ('L2', 'h2', 'BBBB', 'temporary', '{\"mode\":\"first_activation\",\"days\":30}', ?2, 3)",
        rusqlite::params![format!("{{\"mode\":\"perpetual\",\"updates_until\":{old_until}}}"), T0],
    )
    .unwrap();
    conn.execute_batch(SCHEMA[3]).unwrap();
    let (u, n): (i64, i64) = conn.query_row("SELECT maintenance_until, (SELECT count(*) FROM maintenance_grants) FROM licences WHERE id = 'L1'", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!((u, n), (old_until, 1));
    let g: (String, i64, i64) = conn.query_row("SELECT kind, at, until FROM maintenance_grants WHERE licence_id = 'L1'", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
    assert_eq!(g, ("purchase".to_string(), T0, old_until));
    let t: Option<i64> = conn.query_row("SELECT maintenance_until FROM licences WHERE id = 'L2'", [], |r| r.get(0)).unwrap();
    assert_eq!(t, None);
}

#[test]
fn two_deliveries_of_one_renewal_at_once_extend_once() {
    use filescape_licence::maintenance::{Grant, add_months};
    use filescape_licence_server::maintenance::NewGrant;
    let w = world();
    let (_, id) = bought(&w, "txn_m8");
    let cx = w.cx();
    let g = NewGrant { grant: Grant::renewal(T0, 12), txn: Some("txn_dup"), amount: None, currency: None, actor: "paddle", reason: "" };
    let (a, b) = pollster::block_on(futures::future::join(cx.add_grant(&id, &g, None), cx.add_grant(&id, &g, None)));
    let applied = [a.unwrap(), b.unwrap()].iter().filter(|o| matches!(o, filescape_licence_server::maintenance::Outcome::Applied { .. })).count();
    assert_eq!(applied, 1);
    assert_eq!(until_of(&w, &id), add_months(add_months(T0, 12), 12));
}

// ---- Renewals through Paddle ----

fn offer_renewals(w: &World) {
    let r = w.admin("/renewals", "enabled=1&standard_id=pri_renew&standard_label=%242.99&promo_id=&promo_label=&enterprise_id=&enterprise_label=");
    assert!(r.header("location").unwrap().contains("saved"), "{:?}", r.header("location"));
}

fn renewal_paid(txn: &str, token: &str, event: &str) -> serde_json::Value {
    serde_json::json!({
        "event_id": event, "event_type": "transaction.completed",
        "data": { "id": txn, "status": "completed", "customer_id": "ctm_1", "currency_code": "USD",
                  "custom_data": { "renewal": token },
                  "details": { "totals": { "grand_total": "299" } },
                  "items": [ { "price": { "id": "pri_renew" }, "quantity": 1 } ] }
    })
}

fn sign_in(w: &World) -> String {
    let acc = |path: &str, body: &str| w.call("POST", "account.filescape.app", path, &[("origin", "https://account.filescape.app")], body);
    acc("/login", "email=ada%40example.com");
    let m: serde_json::Value = serde_json::from_str(w.net.emails().last().unwrap()).unwrap();
    let body = m["text"].as_str().unwrap();
    let i = body.find("/signin?t=").unwrap() + "/signin?t=".len();
    let t: String = body[i..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect();
    session_cookie(&acc("/signin", &format!("t={t}")))
}

fn token_from(location: &str) -> String {
    location.split("t=").nth(1).unwrap().to_string()
}

#[test]
fn renewals_are_admin_priced_and_never_use_a_purchase_price() {
    let w = world();
    let r = w.admin("/renewals", "enabled=1&standard_id=pri_filescape&standard_label=%242.99");
    assert!(r.body.contains("Not saved") && r.body.contains("purchase price"), "{}", r.body);
    // A failed save shows the form again with what was typed.
    let r = w.admin("/renewals", "enabled=1&standard_id=pri_renew&standard_label=");
    assert!(r.body.contains("short label") && r.body.contains("value=\"pri_renew\"") && r.body.contains("Not offered"), "{}", r.body);
    let r = w.admin("/renewals", "enabled=1");
    assert!(r.body.contains("set the standard price"));
    offer_renewals(&w);
    // Switching to a promotional price keeps the old one accepted for open checkouts.
    w.admin("/renewals", "enabled=1&standard_id=pri_renew2&standard_label=%242.99&promo_id=pri_promo&promo_label=%241.99&use_promo=1");
    let s = pollster::block_on(w.cx().renewal_settings()).unwrap();
    assert_eq!(s.offered().unwrap().price_id, "pri_promo");
    assert!(s.accepted().contains(&"pri_renew".to_string()) && s.accepted().contains(&"pri_renew2".to_string()));
    let page = w.call("GET", "localhost", "/admin/renewals", &[], "");
    assert!(page.body.contains("Offered") && page.body.contains("$1.99"), "{}", page.body);
}

#[test]
fn a_customer_renews_from_the_account_page_and_paddle_extends_the_same_licence() {
    use filescape_licence::maintenance::add_months;
    let w = world();
    let (serial, id) = bought(&w, "txn_buy1");
    ok(&w.activate(&serial, "m1", "act-m1-00001"));
    let cookie = sign_in(&w);
    let acc = |method: &str, path: &str, body: &str| w.call(method, "account.filescape.app", path, &[("cookie", &cookie), ("origin", "https://account.filescape.app")], body);
    // Not offered yet: no button, and asking anyway says so.
    let home = acc("GET", "/", "");
    assert!(home.body.contains("Software maintenance") && !home.body.contains("Extend maintenance by"), "{}", home.body);
    assert!(acc("POST", "/renew", &format!("licence={id}")).header("location").unwrap().contains("aren%27t%20available"));
    offer_renewals(&w);
    assert!(acc("GET", "/", "").body.contains("Extend maintenance by 12 months · $2.99"));
    // Someone else's licence can't be renewed from this account.
    let (_, other) = bought(&w, "txn_buy2");
    pollster::block_on(w.cx().set_owner(&other, "Bob", "bob@example.com", "dev")).unwrap();
    assert!(acc("POST", "/renew", &format!("licence={other}")).header("location").unwrap().contains("isn%27t%20registered"));
    // Ada's: a checkout page with Paddle allowed on it only.
    let r = acc("POST", "/renew", &format!("licence={id}"));
    let loc = r.header("location").unwrap().to_string();
    assert!(loc.starts_with("/renew?t="), "{loc}");
    let t = token_from(&loc);
    let page = w.call("GET", "account.filescape.app", &loc, &[], "");
    assert!(page.body.contains("cdn.paddle.com/paddle/v2/paddle.js") && page.body.contains("pri_renew") && page.body.contains(&t));
    assert!(page.body.contains(&serial[serial.len() - 4..]) && page.body.contains("non-refundable"));
    assert!(page.header("content-security-policy").unwrap().contains("https://buy.paddle.com"));
    assert!(!acc("GET", "/", "").header("content-security-policy").unwrap().contains("paddle"), "other pages stay locked down");
    // Paddle confirms: 12 months on the same licence, recorded with the amount, emailed once.
    w.now.set(T0 + 20 * DAY);
    let before = w.net.emails().len();
    let r = w.webhook(&renewal_paid("txn_ren1", &t, "evt_ren1"));
    assert!(r.body.contains("renewed"), "{}", r.body);
    assert_eq!(until_of(&w, &id), add_months(add_months(T0, 12), 12));
    let g = pollster::block_on(w.cx().grant_by_txn("txn_ren1")).unwrap().unwrap().1;
    assert_eq!((g.amount.as_deref(), g.currency.as_deref()), (Some("2.99"), Some("USD")));
    assert_eq!(w.net.emails().len(), before + 1);
    assert!(w.net.emails().last().unwrap().contains("maintenance is extended"));
    // Resent as a new event: nothing changes, no second email. No new licence either.
    let r = w.webhook(&renewal_paid("txn_ren1", &t, "evt_ren1b"));
    assert!(r.body.contains("already applied"), "{}", r.body);
    assert_eq!(w.net.emails().len(), before + 1);
    assert_eq!(pollster::block_on(w.cx().list("", Default::default(), 100)).unwrap().len(), 2);
    // The same activation's weekly check now carries the new date.
    let v = ok(&w.api("/v1/validate", &serde_json::json!({ "activation_id": "act-m1-00001", "device_hash": device_hash("m1") })));
    let c: ActivationCert = w.verifier().verify(&v.activation, Purpose::Activation).unwrap();
    assert_eq!(c.updates_until, Some(add_months(add_months(T0, 12), 12)));
    // Admin sees it.
    assert!(w.call("GET", "localhost", "/admin/renewals", &[], "").body.contains("txn_ren1"));
    // The link stops opening the checkout after a day.
    w.now.set(T0 + 22 * DAY);
    assert!(w.call("GET", "account.filescape.app", &loc, &[], "").body.contains("expired"));
}

#[test]
fn the_app_gets_a_renewal_link_for_its_own_live_activation_only() {
    let w = world();
    let (serial, _) = bought(&w, "txn_buy3");
    ok(&w.activate(&serial, "m1", "act-m1-00001"));
    let link = |id: &str, m: &str| w.api("/v1/renew", &serde_json::json!({ "activation_id": id, "device_hash": device_hash(m) }));
    let r = link("act-m1-00001", "m1");
    assert_eq!(r.status, 403, "not offered yet: {}", r.body);
    offer_renewals(&w);
    let r = link("act-m1-00001", "m1");
    assert_eq!(r.status, 200, "{}", r.body);
    let url = serde_json::from_str::<serde_json::Value>(&r.body).unwrap()["url"].as_str().unwrap().to_string();
    assert!(url.starts_with("http://localhost:8787/account/renew?t="), "{url}");
    assert_eq!(rejection(&link("act-m1-00001", "someone-else")), Rejection::ActivationIdConflict);
    assert_eq!(rejection(&link("act-nope-0001", "m1")), Rejection::NotFound);
    // Temporary licences: refused.
    let tmp = w.temp_serial(30, 3);
    ok(&w.activate(&tmp, "m2", "act-m2-00001"));
    let r = link("act-m2-00001", "m2");
    assert!(r.status == 403 && r.body.contains("can't be renewed"), "{}", r.body);
    // A deactivated computer can't ask.
    w.api("/v1/deactivate", &serde_json::json!({ "activation_id": "act-m1-00001", "device_hash": device_hash("m1") }));
    assert_eq!(rejection(&link("act-m1-00001", "m1")), Rejection::Deactivated);
}

#[test]
fn a_renewal_payment_without_a_valid_token_extends_nothing_and_is_shown_to_the_admin() {
    let w = world();
    let (_, id) = bought(&w, "txn_buy4");
    offer_renewals(&w);
    let before = until_of(&w, &id);
    let r = w.webhook(&renewal_paid("txn_forged", "not-a-real-token", "evt_forged"));
    assert_eq!(r.status, 200);
    assert!(r.body.contains("renewal problem"), "{}", r.body);
    assert_eq!(until_of(&w, &id), before);
    assert_eq!(pollster::block_on(w.cx().list("", Default::default(), 100)).unwrap().len(), 1, "no licence issued for a renewal price");
    assert!(w.call("GET", "localhost", "/admin/renewals", &[], "").body.contains("txn_forged"));
    // A renewal of a licence revoked after the checkout opened: flagged for a refund.
    let t = pollster::block_on(w.cx().start_renewal(&id, "account", None)).unwrap().unwrap();
    w.admin(&format!("/licence/{id}/revoke"), "reason=refunded");
    let r = w.webhook(&renewal_paid("txn_late", &t, "evt_late"));
    assert!(r.body.contains("renewal problem") && r.body.contains("Refund it"), "{}", r.body);
    assert!(pollster::block_on(w.cx().events_of(&id)).unwrap().iter().any(|e| e.what == "renewal problem"));
}

#[test]
fn a_refunded_or_charged_back_renewal_gives_its_months_back_and_a_reversal_restores_them() {
    use filescape_licence::maintenance::add_months;
    let w = world();
    let (_, id) = bought(&w, "txn_buy5");
    offer_renewals(&w);
    let adj = |evt: &str, action: &str, status: &str, txn: &str| {
        w.webhook(&serde_json::json!({ "event_id": evt, "event_type": "adjustment.updated",
            "data": { "id": format!("adj_{evt}"), "action": action, "status": status, "type": "full", "transaction_id": txn } }))
    };
    let end = add_months(T0, 12);
    let t = pollster::block_on(w.cx().start_renewal(&id, "account", None)).unwrap().unwrap();
    w.webhook(&renewal_paid("txn_r_a", &t, "evt_a"));
    assert_eq!(until_of(&w, &id), add_months(end, 12));
    assert!(adj("ea1", "refund", "pending_approval", "txn_r_a").body.contains("flagged"));
    assert_eq!(until_of(&w, &id), add_months(end, 12));
    assert!(adj("ea2", "refund", "approved", "txn_r_a").body.contains("renewal reversed"));
    assert_eq!(until_of(&w, &id), end);
    let lic = pollster::block_on(w.cx().licence(&id)).unwrap().unwrap();
    assert!(lic.lic.revoked_at.is_none(), "the licence itself stays valid");
    // A chargeback, then its reversal.
    w.webhook(&renewal_paid("txn_r_b", &t, "evt_b"));
    adj("eb1", "chargeback", "approved", "txn_r_b");
    assert_eq!(until_of(&w, &id), end);
    assert!(adj("eb2", "chargeback_reverse", "approved", "txn_r_b").body.contains("restored"));
    assert_eq!(until_of(&w, &id), add_months(end, 12));
    // A refund of the purchase still revokes the licence, as before.
    assert!(adj("ec1", "refund", "approved", "txn_buy5").body.contains("revoked"));
}


fn link_in_last_email(w: &World, marker: &str) -> String {
    let m: serde_json::Value = serde_json::from_str(w.net.emails().last().unwrap()).unwrap();
    let body = m["text"].as_str().unwrap();
    let i = body.find(marker).unwrap_or_else(|| panic!("{marker} not in {body}")) + marker.len();
    body[i..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect()
}

#[test]
fn the_account_dashboard_shows_maintenance_history_downloads_and_receipts() {
    let w = world();
    let (_, id) = bought(&w, "txn_buy1");
    offer_renewals(&w);
    w.admin("/releases", "version=2.5.0&released_at=2026-11-23&notes_url=https%3A%2F%2Ffilescape.app%2Fnotes");
    let cookie = sign_in(&w);
    let acc = |method: &str, path: &str, body: &str| w.call(method, "account.filescape.app", path, &[("cookie", &cookie), ("origin", "https://account.filescape.app")], body);
    let home = acc("GET", "/", "");
    if let Ok(p) = std::env::var("DASHBOARD_HTML") {
        std::fs::write(p, &home.body).unwrap();
    }
    for want in ["Perpetual", "Never expires", "Software maintenance", "days left", "Filescape 2.5.0", "Included", "Purchase · perpetual licence", "Receipt", "Remind me before software maintenance ends", "Change email address"] {
        assert!(home.body.contains(want), "{want} missing: {}", home.body);
    }
    // Receipts come from Paddle, only for this customer's own transactions.
    let r = acc("GET", &format!("/receipt?licence={id}&txn=txn_buy1"), "");
    assert_eq!(r.header("location"), Some("https://invoices.paddle.example/inv_1.pdf"));
    let r = acc("GET", &format!("/receipt?licence={id}&txn=txn_someone_else"), "");
    assert!(r.header("location").unwrap().contains("isn%27t%20for"));
    assert!(w.call("GET", "account.filescape.app", &format!("/receipt?licence={id}&txn=txn_buy1"), &[], "").header("location").unwrap().contains("Sign%20in"));
    // After maintenance ends, the newest release isn't included and the licence still is valid.
    w.now.set(T0 + 400 * DAY);
    w.admin("/releases", &format!("version=2.6.0&released_at={}", T0 + 399 * DAY));
    let cookie2 = sign_in(&w);
    let home = w.call("GET", "account.filescape.app", "/", &[("cookie", &cookie2)], "");
    assert!(home.body.contains("Ended") && home.body.contains("Not included") && home.body.contains("still valid"), "{}", home.body);
    // Preferences save.
    let r = w.call("POST", "account.filescape.app", "/prefs", &[("cookie", &cookie2), ("origin", "https://account.filescape.app")], "");
    assert_eq!(r.status, 303);
    assert!(!pollster::block_on(w.cx().prefs("ada@example.com")).unwrap().reminders);
    let home = w.call("GET", "account.filescape.app", "/", &[("cookie", &cookie2)], "");
    assert!(!home.body.contains("name=\"reminders\" value=\"1\" checked"));
}

#[test]
fn customers_change_their_email_with_confirmation_and_an_undo_link() {
    let w = world();
    let (_, id) = bought(&w, "txn_buy1");
    let (_, id2) = bought(&w, "txn_buy2");
    let cookie = sign_in(&w);
    let post = |cookie: &str, path: &str, body: &str| w.call("POST", "account.filescape.app", path, &[("cookie", cookie), ("origin", "https://account.filescape.app")], body);
    let email_of = |id: &str| pollster::block_on(w.cx().licence(id)).unwrap().unwrap().lic.email.unwrap();
    // Bad and same addresses are refused.
    assert!(post(&cookie, "/email/change", "email=nope").header("location").unwrap().contains("valid%20email"));
    // A real one: a confirmation goes to the new address; nothing moves yet.
    let r = post(&cookie, "/email/change", "email=Ada.New%40Example.org");
    assert!(r.header("location").unwrap().contains("Almost%20done"), "{:?}", r.header("location"));
    assert!(w.net.emails().last().unwrap().contains("ada.new@example.org"));
    let t = link_in_last_email(&w, "/email/confirm?t=");
    assert_eq!(email_of(&id), "ada@example.com");
    // Opening the link doesn't spend it; pressing Confirm moves both licences and signs the new address in.
    assert!(w.call("GET", "account.filescape.app", &format!("/email/confirm?t={t}"), &[], "").body.contains("Confirm"));
    let r = post("", "/email/confirm", &format!("t={t}"));
    assert_eq!(r.status, 303);
    let new_cookie = session_cookie(&r);
    assert_eq!((email_of(&id), email_of(&id2)), ("ada.new@example.org".into(), "ada.new@example.org".into()));
    assert!(w.call("GET", "account.filescape.app", "/", &[("cookie", &new_cookie)], "").body.contains("ada.new@example.org"));
    // The old address is signed out and gets an undo link; the link can't be used twice.
    assert!(!w.call("GET", "account.filescape.app", "/", &[("cookie", &cookie)], "").body.contains("Signed in as"));
    assert!(w.net.emails().last().unwrap().contains("\"to\":\"ada@example.com\"") || w.net.emails().last().unwrap().contains("ada@example.com"));
    let undo = link_in_last_email(&w, "/email/confirm?t=");
    assert!(post("", "/email/confirm", &format!("t={t}")).body.contains("expired"));
    // While the undo link works, the new address can't move the licences again.
    let r = post(&new_cookie, "/email/change", "email=thief%40example.net");
    assert!(r.header("location").unwrap().contains("changed%20recently"), "{:?}", r.header("location"));
    // Undo: back to the old address, and the new address is signed out.
    w.now.set(T0 + 3 * DAY);
    let r = post("", "/email/confirm", &format!("t={undo}"));
    assert!(r.body.contains("registered to <b>ada@example.com</b> again"), "{}", r.body);
    assert_eq!((email_of(&id), email_of(&id2)), ("ada@example.com".into(), "ada@example.com".into()));
    assert!(!w.call("GET", "account.filescape.app", "/", &[("cookie", &new_cookie)], "").body.contains("Signed in as"));
    // The undo is in each licence's history.
    let ev = pollster::block_on(w.cx().events_of(&id)).unwrap();
    assert!(ev.iter().any(|e| e.detail.contains("undone")));
}

#[test]
fn an_email_change_to_an_address_with_licences_and_expired_links_are_refused() {
    let w = world();
    bought(&w, "txn_buy1");
    let (_, other) = bought(&w, "txn_buy2");
    pollster::block_on(w.cx().set_owner(&other, "Bob", "bob@example.com", "dev")).unwrap();
    let cookie = sign_in(&w);
    let post = |path: &str, body: &str| w.call("POST", "account.filescape.app", path, &[("cookie", &cookie), ("origin", "https://account.filescape.app")], body);
    assert!(post("/email/change", "email=bob%40example.com").header("location").unwrap().contains("already%20has"));
    w.now.set(T0 + 300);
    post("/email/change", "email=new%40example.org");
    let t = link_in_last_email(&w, "/email/confirm?t=");
    w.now.set(T0 + 300 + 2 * DAY);
    assert!(w.call("POST", "account.filescape.app", "/email/confirm", &[("origin", "https://account.filescape.app")], &format!("t={t}")).body.contains("expired"));
}

#[test]
fn sign_in_and_serial_requests_are_limited_per_network() {
    let w = world();
    bought(&w, "txn_buy1");
    let post = |ip: &str, path: &str, email: &str| w.call("POST", "account.filescape.app", path, &[("origin", "https://account.filescape.app"), ("cf-connecting-ip", ip)], &format!("email={email}%40example.com"));
    for i in 0..10 {
        assert!(post("203.0.113.9", "/login", &format!("u{i}")).body.contains("is on its way"));
    }
    assert!(post("203.0.113.9", "/login", "ada").body.contains("Too many"));
    assert!(post("198.51.100.1", "/login", "ada").body.contains("is on its way"), "other networks aren't affected");
    w.now.set(T0 + 3601);
    assert!(post("203.0.113.9", "/login", "ada").body.contains("is on its way"));
}


#[test]
fn every_version_is_listed_and_lapsed_licences_get_the_newest_one_they_unlock() {
    let w = world();
    bought(&w, "txn_buy1");
    // An older version added without announcing it, then the current one announced.
    let r = w.admin("/releases", &format!("version=2.4.0&released_at={}&list_only=1", T0 - 30 * DAY));
    assert!(r.header("location").unwrap().contains("download%20lists"), "{:?}", r.header("location"));
    assert!(pollster::block_on(w.cx().latest_release()).unwrap().is_none(), "list only doesn't announce");
    w.admin("/releases", &format!("version=2.5.0&released_at={}&macos=https%3A%2F%2Fdownloads.filescape.app%2Fspecial.dmg", T0));
    // Anyone can see the list; each version's own files, or the link the release gave.
    let page = w.call("GET", "account.filescape.app", "/versions", &[], "");
    assert!(page.body.contains("2.4.0") && page.body.contains("2.5.0"), "{}", page.body);
    assert!(page.body.contains("https://dl.filescape.app/2.4.0/windows?via=account") && page.body.contains("https://downloads.filescape.app/special.dmg"));
    assert!(page.body.contains("https://dl.filescape.app/2.4.0/linux-deb?via=account"));
    // Hidden versions drop off the lists but stay on the admin page.
    w.admin("/releases", "hide=2.4.0");
    assert!(!w.call("GET", "account.filescape.app", "/versions", &[], "").body.contains("2.4.0"));
    assert!(w.call("GET", "localhost", "/admin/releases", &[], "").body.contains("Hidden"));
    w.admin("/releases", "show=2.4.0");
    // A year and more later, maintenance has ended and 2.6.0 is out: the dashboard points at 2.5.0.
    w.now.set(T0 + 400 * DAY);
    w.admin("/releases", &format!("version=2.6.0&released_at={}", T0 + 399 * DAY));
    let cookie = sign_in(&w);
    let home = w.call("GET", "account.filescape.app", "/", &[("cookie", &cookie)], "");
    let i = home.body.find("newest version your licence unlocks").expect("unlocked line");
    assert!(home.body[i..].contains("Filescape 2.5.0"), "{}", &home.body[i..i + 400]);
    assert!(home.body.contains("Earlier versions"));
}


#[test]
fn maintenance_reminders_go_out_once_per_stage_and_can_be_turned_off() {
    use filescape_licence::maintenance::add_months;
    let w = world();
    let (_, id) = bought(&w, "txn_buy1");
    let until = add_months(T0, 12);
    assert_eq!(until_of(&w, &id), until);
    let run = |w: &World| pollster::block_on(w.cx().send_reminders()).unwrap();
    // Months before: nothing.
    w.now.set(until - 60 * DAY);
    assert_eq!(run(&w), 0);
    // 30 days before: one email, and only once.
    w.now.set(until - 30 * DAY);
    let before = w.net.emails().len();
    assert_eq!(run(&w), 1);
    assert_eq!(run(&w), 0);
    let m = w.net.emails().last().unwrap().clone();
    assert!(m.contains("ends in 30 days") && m.contains("ada@example.com") && m.contains("/reminders/off?e="), "{m}");
    assert_eq!(w.net.emails().len(), before + 1);
    // 7 days before, then the day it ends.
    w.now.set(until - 7 * DAY);
    assert_eq!(run(&w), 1);
    w.now.set(until + DAY);
    assert_eq!(run(&w), 1);
    assert!(w.net.emails().last().unwrap().contains("has ended"));
    assert_eq!(run(&w), 0);
    // A renewal moves the end date: the reminders start again for the new one.
    w.admin(&format!("/licence/{id}/extend"), "months=12&days=0&reason=test");
    let new_until = until_of(&w, &id);
    w.now.set(new_until - 29 * DAY);
    assert_eq!(run(&w), 1);
    // The link in the email turns them off, without signing in; a tampered one doesn't.
    let m: serde_json::Value = serde_json::from_str(w.net.emails().last().unwrap()).unwrap();
    let text = m["text"].as_str().unwrap();
    let i = text.find("/reminders/off?").unwrap();
    let link: String = text[i..].chars().take_while(|c| !c.is_whitespace()).collect();
    assert!(w.call("GET", "account.filescape.app", &link, &[], "").body.contains("Turn reminders off"));
    let q = link.split_once('?').unwrap().1;
    assert!(w.call("POST", "account.filescape.app", "/reminders/off", &[("origin", "https://account.filescape.app")], &q.replace("ada%40", "bob%40")).body.contains("isn't valid"));
    assert!(w.call("POST", "account.filescape.app", "/reminders/off", &[("origin", "https://account.filescape.app")], q).body.contains("no more maintenance reminders"));
    w.now.set(new_until - 6 * DAY);
    assert_eq!(run(&w), 0, "turned off");
}

#[test]
fn reports_show_customers_sales_and_ending_maintenance_and_owners_guard_money() {
    use filescape_licence::maintenance::add_months;
    let w = world();
    // A purchase of two licences with amounts, and one older-style purchase without.
    let mut p = purchase("txn_rep1", 2);
    p["data"]["currency_code"] = "USD".into();
    p["data"]["details"] = serde_json::json!({ "line_items": [ { "price_id": "pri_filescape", "quantity": 2, "totals": { "total": "998" } }, { "price_id": "pri_other", "quantity": 1, "totals": { "total": "5000" } } ] });
    assert_eq!(w.webhook(&p).status, 200);
    let (_, id) = bought(&w, "txn_rep2");
    let amounts: Vec<Option<String>> = {
        let mut st = w.db.0.prepare("SELECT amount FROM maintenance_grants WHERE kind = 'purchase' ORDER BY id").unwrap();
        st.query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect()
    };
    assert_eq!(amounts, vec![Some("4.99".to_string()), Some("4.99".to_string()), None]);
    // Resending the notification doesn't change anything.
    assert_eq!(w.webhook(&p).status, 200);
    // One renewal, and time moves to 20 days before the others' maintenance ends.
    renew(&w, &id, "txn_ren1");
    w.now.set(add_months(T0, 12) - 20 * DAY);
    let r = w.call("GET", "localhost", "/admin/reports", &[], "");
    assert_eq!(r.status, 200, "{}", r.body);
    let b = &r.body;
    assert!(b.contains("<b>1</b>customers") && b.contains("<b>3</b>perpetual licences"), "{b}");
    assert!(b.contains("<b>2</b>in 30 days"), "the renewed licence ends next year: {b}");
    assert!(b.contains("9.98 USD"), "purchase money: {b}");
    assert!(b.contains("2.99 USD"), "renewal money: {b}");
    assert!(b.contains("ada@example.com") && b.contains("customers.csv"));
    let csv = w.call("GET", "localhost", "/admin/reports/customers.csv", &[], "");
    assert_eq!(csv.status, 200);
    assert!(csv.header("content-type").unwrap().starts_with("text/csv"));
    assert!(csv.body.starts_with("email,name,licences") && csv.body.contains("ada@example.com,Ada Buyer,3,0,1,"), "{}", csv.body);
    assert!(csv.body.contains("12.97 USD"), "{}", csv.body);

    // With an owner list, other admins are support: they can look and help, not change money.
    let mut w = w;
    w.cfg.admin_owners = vec!["rich@filescape.app".into()];
    let b = w.call("GET", "localhost", "/admin/reports", &[], "").body;
    assert!(b.contains("dev · support") && !b.contains("customers.csv"), "{b}");
    assert_eq!(w.call("GET", "localhost", "/admin/reports/customers.csv", &[], "").status, 403);
    assert_eq!(w.admin("/settings", "perpetual_limit=9").status, 403);
    assert_eq!(w.admin("/renewals", "enabled=on").status, 403);
    assert_eq!(w.admin(&format!("/licence/{id}/extend"), "months=12&days=0&reason=x").status, 403);
    assert_eq!(w.admin(&format!("/licence/{id}/revoke"), "reason=x").status, 403);
    assert_ne!(w.admin(&format!("/licence/{id}/reset"), "reason=helping").status, 403, "support can reset computers");
    w.cfg.admin_owners = vec!["DEV".into()];
    assert!(w.call("GET", "localhost", "/admin/reports", &[], "").body.contains("dev · owner"));
    assert_ne!(w.admin("/settings", "perpetual_limit=5").status, 403);
}

/// One recorded download link request, as the downloads Worker writes it.
fn dl_event(w: &World, at: i64, os: &str, version: Option<&str>, kind: &str, repeat: i64, campaign: Option<&str>) {
    let (arch, package) = match os {
        "macos" => ("universal", "dmg"),
        "windows" => ("x64", "zip"),
        _ => ("x64", "appimage"),
    };
    let day = filescape_licence_server::web::iso_day(at);
    let source = if kind == "update" { "app" } else { "website" };
    w.dl.as_ref().unwrap().0.execute(
        "INSERT INTO dl_events (at, day, file, os, arch, package, version, version_from, channel, source, campaign, kind, repeat, resume) VALUES (?1, ?2, ?3, ?3, ?4, ?5, ?6, 'release', 'stable', ?7, ?8, ?9, ?10, 0)",
        rusqlite::params![at, day, os, arch, package, version, source, campaign, kind, repeat],
    ).unwrap();
}

#[test]
fn downloads_show_countries_referring_sites_and_pages() {
    let w = world();
    let now = T0 + 6 * DAY + 3600;
    w.now.set(now);
    let db = &w.dl.as_ref().unwrap().0;
    let add = |source: &str, country: Option<&str>, host: Option<&str>, path: Option<&str>| {
        db.execute(
            "INSERT INTO dl_events (at, day, file, os, arch, package, version, version_from, channel, source, kind, country, ref_host, ref_path) VALUES (?1, ?2, 'macos', 'macos', 'universal', 'dmg', '0.3.0', 'release', 'stable', ?3, 'download', ?4, ?5, ?6)",
            rusqlite::params![now - 600, filescape_licence_server::web::iso_day(now), source, country, host, path],
        )
        .unwrap();
    };
    for _ in 0..3 {
        add("referral", Some("DE"), Some("reddit.com"), Some("/r/macapps/comments/1abc/filescape"));
    }
    add("referral", Some("US"), Some("producthunt.com"), None);
    add("website", Some("GB"), Some("filescape.app"), None);
    add("direct", None, None, None);

    let page = w.call("GET", "localhost", "/admin/downloads", &[], "").body;
    assert!(page.contains("<h2>Where downloads come from</h2>"), "{page}");
    assert!(page.contains(">Germany (DE)</a>"), "{page}");
    assert!(page.contains(">reddit.com</a>"), "{page}");
    assert!(page.contains("href=\"https://reddit.com/r/macapps/comments/1abc/filescape\" rel=\"noreferrer noopener\""), "{page}");
    assert!(page.contains("<tr><td>reddit.com</td><td>3</td><td>Germany (DE) 3</td></tr>"), "{page}");
    assert!(page.contains("<tr><td>filescape.app</td><td>1</td><td>United Kingdom (GB) 1</td></tr>"), "{page}");

    // Filtered to one referring site, then one country.
    let reddit = w.call("GET", "localhost", "/admin/downloads?site=reddit.com", &[], "").body;
    assert!(reddit.contains("Referring site: <b>reddit.com</b>"), "{reddit}");
    assert!(reddit.contains("</span><b>3</b>"), "{reddit}");
    assert!(reddit.contains("<input type=\"hidden\" name=\"site\" value=\"reddit.com\">"), "{reddit}");
    let us = w.call("GET", "localhost", "/admin/downloads?country=US", &[], "").body;
    assert!(us.contains("Country: <b>United States (US)</b>"), "{us}");
    assert!(us.contains("</span><b>1</b>"), "{us}");

    let csv = w.call("GET", "localhost", "/admin/downloads/export?group=month&format=csv&site=reddit.com", &[], "").body;
    assert!(csv.contains(",DE,reddit.com,/r/macapps/comments/1abc/filescape,3,3"), "{csv}");
    assert!(!csv.contains("producthunt"), "{csv}");
}

#[test]
fn downloads_pages_count_estimates_apart_from_requests() {
    let w = world();
    let now = T0 + 6 * DAY + 3600; // 29 Nov 2026
    w.now.set(now);
    // Release catalogue: 0.3.0 released 28 Nov.
    let r = w.admin("/releases", &format!("version=0.3.0&released_at={}", T0 + 5 * DAY));
    assert_eq!(r.status, 303, "{}", r.body);
    for _ in 0..3 {
        dl_event(&w, T0 + 5 * DAY + 600, "windows", Some("0.3.0"), "download", 0, None);
    }
    dl_event(&w, T0 + 5 * DAY + 700, "windows", Some("0.3.0"), "download", 1, None); // a repeat
    dl_event(&w, T0 + 5 * DAY + 800, "macos", Some("0.3.0"), "update", 0, None);
    dl_event(&w, T0 + 6 * DAY + 60, "linux", Some("0.3.0"), "bot", 0, None);
    dl_event(&w, T0 + 6 * DAY + 60, "macos", None, "download", 0, None);
    dl_event(&w, T0 - 30 * DAY, "macos", Some("0.2.0"), "download", 0, None); // the previous period

    let page = w.call("GET", "localhost", "/admin/downloads", &[], "").body;
    assert!(page.contains("<h1>Downloads</h1>"), "{page}");
    assert!(page.contains("Tracking started on <b>2026-10-24</b>"), "{page}");
    // 7 requests in the last 30 days, 5 estimated (no bot, no repeat).
    assert!(page.contains("<span>Estimated downloads, 2026-10-31 to 2026-11-29</span><b>5</b>"), "{page}");
    assert!(page.contains("<span>Download requests in that range</span><b>7</b><small>1 from the app"), "{page}");
    assert!(page.contains("<b>1</b>today <span class=\"mute\">(2 requests)</span>"), "{page}");
    assert!(page.contains("Windows <small>3 of 5</small>"), "{page}");
    assert!(page.contains("0.3.0 <small>4 of 5</small>"), "{page}");
    assert!(page.contains("<polyline"), "a chart");
    assert!(page.contains("Bot or crawler"), "kinds are listed");
    assert!(page.contains("purchases per download <span class=\"est\">estimate</span>"));
    // Filtered to macOS.
    let mac = w.call("GET", "localhost", "/admin/downloads?from=2026-11-20&to=2026-11-29&os=macos", &[], "").body;
    assert!(mac.contains("<span>Estimated downloads, 2026-11-20 to 2026-11-29</span><b>2</b>"), "{mac}");
    // A value that isn't a plain value is ignored, not passed to SQL.
    let odd = w.call("GET", "localhost", "/admin/downloads?os=x%27%20OR%201%3D1--", &[], "");
    assert_eq!(odd.status, 200);
    assert!(odd.body.contains("<b>5</b>"));

    // Export.
    let csv = w.call("GET", "localhost", "/admin/downloads/export?from=2026-11-01&to=2026-11-29&group=month&format=csv", &[], "");
    assert!(csv.header("content-type").unwrap().starts_with("text/csv"));
    assert!(csv.body.starts_with("period,os,arch,package,version,channel,source,campaign,kind,country,ref_host,ref_path,requests,estimated_downloads\r\n"), "{}", csv.body);
    assert!(csv.body.contains("2026-11,windows,x64,zip,0.3.0,stable,website,,download,,,,4,3"), "{}", csv.body);
    let json = w.call("GET", "localhost", "/admin/downloads/export?from=2026-11-01&to=2026-11-29&group=week&format=json", &[], "");
    let v: serde_json::Value = serde_json::from_str(&json.body).unwrap();
    assert_eq!(v["group"], "week");
    assert!(v["rows"].as_array().unwrap().iter().any(|r| r["period"] == "2026-11-23" && r["os"] == "windows"), "{}", json.body);

    // Releases: first 24 hours and 7 days, per platform.
    let rel = w.call("GET", "localhost", "/admin/downloads/releases", &[], "").body;
    assert!(rel.contains("<td><b>0.3.0</b></td>"), "{rel}");
    assert!(rel.contains("<td>4 <span class=\"mute\">(6 requests)</span></td><td>4</td><td>4</td>"), "{rel}");
    assert!(rel.contains("Windows 3 · macOS 1"), "{rel}");
    assert!(rel.contains("<td><b>0.2.0</b></td>"), "a downloaded version not in the catalogue is listed too");
    let cmp = w.call("GET", "localhost", "/admin/downloads/releases?a=0.3.0&b=0.2.0&days=7", &[], "").body;
    assert!(cmp.contains(">Day 7<") && cmp.matches("<polyline").count() == 2, "{cmp}");
}

#[test]
fn campaigns_history_and_internal_marking() {
    let mut w = world();
    let r = w.admin("/downloads/campaigns", "add=1&id=reddit-launch&label=Launch+post&channel=reddit&note=");
    assert_eq!(r.status, 303, "{}", r.body);
    let page = w.call("GET", "localhost", "/admin/downloads/campaigns", &[], "").body;
    assert!(page.contains("https://dl.filescape.app/macos?c=reddit-launch") && page.contains("https://filescape.app/?c=reddit-launch#download"), "{page}");
    // Bad identifiers and duplicates are refused, keeping what was typed.
    let bad = w.admin("/downloads/campaigns", "add=1&id=Reddit+Launch&label=Keep+me&channel=reddit");
    assert!(bad.body.contains("Not created") && bad.body.contains("value=\"Keep me\""), "{}", bad.body);
    assert!(w.admin("/downloads/campaigns", "add=1&id=reddit-launch&label=Again&channel=reddit").body.contains("already a campaign"));
    dl_event(&w, T0, "macos", Some("0.3.0"), "download", 0, Some("reddit-launch"));
    assert!(w.call("GET", "localhost", "/admin/downloads/campaigns", &[], "").body.contains("<b>1</b> estimated downloads"));
    assert_eq!(w.admin("/downloads/campaigns", "archive=1&id=reddit-launch").status, 303);
    assert!(w.call("GET", "localhost", "/admin/downloads/campaigns", &[], "").body.contains("Not counted"));

    // History: without a token the button is off; a pasted answer imports; with a token it asks Cloudflare.
    let h = w.call("GET", "localhost", "/admin/downloads/history", &[], "").body;
    assert!(h.contains("disabled") && h.contains("Nothing imported yet"), "{h}");
    let pasted = r#"{"data":{"viewer":{"accounts":[{"r2OperationsAdaptiveGroups":[{"sum":{"requests":2},"dimensions":{"datetime":"2026-11-23T09:00:00Z","objectName":"latest/linux-appimage","actionType":"GetObject","responseStatusCode":200}}]}]}}}"#;
    let r = w.admin("/downloads/history", &format!("paste=1&json={}", filescape_licence_server::web::encode(pasted)));
    assert!(r.header("location").unwrap().contains("Imported%201"), "{:?}", r.headers);
    w.cfg.analytics = Some(filescape_licence_server::AnalyticsConfig { account_id: "acc".into(), token: "tok".into(), bucket: "filescape-downloads".into() });
    w.admin("/downloads/history", "import=1");
    let sent = w.net.sent.borrow().iter().find(|(_, u, _)| u.contains("graphql")).cloned().expect("asked Cloudflare");
    assert!(sent.2.as_ref().unwrap().contains("\"bucketName\":\"filescape-downloads\""));
    let h = w.call("GET", "localhost", "/admin/downloads/history", &[], "").body;
    assert!(h.contains("<b>12</b>estimated whole-file downloads"), "partial reads left out: {h}");
    assert!(h.contains("latest/windows</td><td>6"), "{h}");

    // Internal testing cookie, for the downloads Worker.
    let r = w.admin("/downloads/internal", "internal=1");
    assert!(r.header("set-cookie").unwrap().starts_with("fs_internal=1;"));
    let page = w.call("GET", "localhost", "/admin/downloads", &[("cookie", "fs_internal=1")], "").body;
    assert!(page.contains("counted as <b>internal testing</b>"));

    // Support can look, not change.
    w.cfg.admin_owners = vec!["rich@filescape.app".into()];
    assert_eq!(w.admin("/downloads/campaigns", "add=1&id=x&label=x&channel=reddit").status, 403);
    assert_eq!(w.admin("/downloads/history", "import=1").status, 403);
    assert_eq!(w.call("GET", "localhost", "/admin/downloads", &[], "").status, 200);
}

#[test]
fn downloads_switch_pauses_and_resumes() {
    let mut w = world();
    let page = w.call("GET", "localhost", "/admin/downloads", &[], "").body;
    assert!(page.contains("<span class=\"pill good\">On</span>") && page.contains("value=\"pause\">Pause downloads</button>"), "{page}");

    let r = w.admin("/downloads/switch", "switch=pause&message=Fixing+the+macOS+build.");
    assert_eq!(r.status, 303, "{}", r.body);
    assert!(r.header("location").unwrap().contains("paused"), "{:?}", r.headers);
    let sw = pollster::block_on(w.cx().dl_switch()).unwrap();
    assert!(sw.paused);
    assert_eq!(sw.message.as_deref(), Some("Fixing the macOS build."));
    let paused_at = sw.changed_at.unwrap();
    let page = w.call("GET", "localhost", "/admin/downloads", &[], "").body;
    assert!(page.contains("<span class=\"pill bad\">Paused</span>") && page.contains("Turn downloads back on") && page.contains(">Fixing the macOS build.</textarea>"), "{page}");
    assert!(w.call("GET", "localhost", "/admin/reports", &[], "").body.contains("Downloads are paused."));

    // Changing the message keeps it paused, and keeps when and who paused it.
    w.admin("/downloads/switch", "switch=message&message=Back+tomorrow.");
    let sw = pollster::block_on(w.cx().dl_switch()).unwrap();
    assert_eq!((sw.paused, sw.message.as_deref(), sw.changed_at), (true, Some("Back tomorrow."), Some(paused_at)));

    // Support can see it, not change it.
    w.cfg.admin_owners = vec!["rich@filescape.app".into()];
    assert_eq!(w.admin("/downloads/switch", "switch=on").status, 403);
    let page = w.call("GET", "localhost", "/admin/downloads", &[], "").body;
    assert!(page.contains("Paused") && page.contains("Visitors see: Back tomorrow.") && !page.contains("Turn downloads back on"), "{page}");
    w.cfg.admin_owners = Vec::new();

    w.admin("/downloads/switch", "switch=on&message=");
    let sw = pollster::block_on(w.cx().dl_switch()).unwrap();
    assert!(!sw.paused && sw.message.is_none());
    assert!(!w.call("GET", "localhost", "/admin/reports", &[], "").body.contains("Downloads are paused."));
}

#[test]
fn without_download_statistics_licensing_carries_on() {
    let mut w = world();
    w.dl = None;
    let page = w.call("GET", "localhost", "/admin/downloads", &[], "");
    assert_eq!(page.status, 200);
    assert!(page.body.contains("aren't available") && page.body.contains("Licensing isn't affected"), "{}", page.body);
    assert!(w.call("GET", "localhost", "/admin/downloads/releases", &[], "").body.contains("aren't available"));
    let serial = w.temp_serial(30, 3);
    ok(&w.activate(&serial, "machine-a", "act-a-000001"));
    assert_eq!(w.call("GET", "localhost", "/admin/reports", &[], "").status, 200);
}
