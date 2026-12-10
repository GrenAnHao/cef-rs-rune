//! Reference `JsObjectRepository` setup for `event-playground`.

use std::sync::{Arc, atomic::Ordering};

use cef_rs_rune::{
    BoundObject, JsBindingSettings, JsObjectRepository, JsValue,
    js_repository::{JsonVal, encode_invoke_callback_json},
};

use crate::hooks::{EventCategory, PlaygroundShared};

#[must_use]
pub fn build_playground_js_repository(shared: Arc<PlaygroundShared>) -> JsObjectRepository {
    let mut repo = JsObjectRepository::new(JsBindingSettings::default());

    let shared_ping = Arc::clone(&shared);
    let shared_policy = Arc::clone(&shared);
    let shared_cb = Arc::clone(&shared);

    let bridge = BoundObject::new("playgroundBridge")
        .with_method("ping", move |_ctx, args| {
            shared_ping
                .counters
                .jsb_calls
                .fetch_add(1, Ordering::Relaxed);
            let msg = args
                .first()
                .and_then(JsValue::as_str)
                .unwrap_or("")
                .to_owned();
            shared_ping.log(
                EventCategory::Jsb,
                "JSB_PING",
                format!("msg={msg:?}"),
                "playgroundBridge.ping()",
            );
            let seen = shared_ping.counters.requests_seen.load(Ordering::Relaxed);
            let blocked = shared_ping.counters.uploads_blocked.load(Ordering::Relaxed);
            Ok(JsValue::Object(vec![
                ("ok".into(), JsValue::Bool(true)),
                ("echo".into(), JsValue::String(msg)),
                ("pid".into(), JsValue::Number(f64::from(std::process::id()))),
                ("requestsSeen".into(), JsValue::Number(seen as f64)),
                ("uploadsBlocked".into(), JsValue::Number(blocked as f64)),
            ]))
        })
        .with_method("getPolicy", move |_ctx, _args| {
            shared_policy
                .counters
                .jsb_calls
                .fetch_add(1, Ordering::Relaxed);
            let p = shared_policy.policy_snapshot();
            shared_policy.log(
                EventCategory::Jsb,
                "JSB_POLICY",
                "getPolicy()",
                format!(
                    "uploadInspect={} mock={}",
                    p.upload_inspect_enabled, p.mock_api_enabled
                ),
            );
            Ok(JsValue::Object(vec![
                ("injectHeaders".into(), JsValue::Bool(p.inject_headers)),
                ("blockUrlPattern".into(), JsValue::Bool(p.block_url_pattern)),
                ("mockApiEnabled".into(), JsValue::Bool(p.mock_api_enabled)),
                (
                    "responseFilterEnabled".into(),
                    JsValue::Bool(p.response_filter_enabled),
                ),
                (
                    "uploadInspectEnabled".into(),
                    JsValue::Bool(p.upload_inspect_enabled),
                ),
                ("uploadBlockAll".into(), JsValue::Bool(p.upload_block_all)),
                (
                    "blockTrackerCookies".into(),
                    JsValue::Bool(p.block_tracker_cookies),
                ),
                (
                    "blockForbiddenNav".into(),
                    JsValue::Bool(p.block_forbidden_nav),
                ),
            ]))
        })
        .with_method("invokeWithCallback", move |ctx, args| {
            shared_cb.counters.jsb_calls.fetch_add(1, Ordering::Relaxed);
            let label = args
                .first()
                .and_then(JsValue::as_str)
                .unwrap_or("default")
                .to_owned();
            let Some(cb) = args.get(1).and_then(JsValue::as_callback).cloned() else {
                return Err("second argument must be a JS callback function".into());
            };
            shared_cb.log(
                EventCategory::Jsb,
                "JSB_CALLBACK",
                format!("label={label}"),
                "Invoking JS callback from Rust",
            );
            ctx.invoke_callback(
                &cb,
                vec![JsValue::Object(vec![
                    ("from".into(), JsValue::String("rust-host".into())),
                    ("label".into(), JsValue::String(label)),
                ])],
                true,
                None,
            );
            Ok(JsValue::Bool(true))
        });

    repo.register(bridge);

    let shared_pm = Arc::clone(&shared);
    repo.set_post_message_handler(move |ev, out_messages| {
        shared_pm.counters.jsb_calls.fetch_add(1, Ordering::Relaxed);
        let text = ev.raw_payload_json.to_json_string();
        shared_pm.log(
            EventCategory::Jsb,
            "POST_MESSAGE",
            format!("tab={}", ev.tab_id),
            &text,
        );
        if let Some(cb) = ev
            .payload
            .obj_get("callback")
            .and_then(JsValue::as_callback)
        {
            let reply = encode_invoke_callback_json(
                &cb.ctx_id,
                &cb.cb_id,
                vec![JsonVal::Obj(vec![
                    ("ack".into(), JsonVal::Bool(true)),
                    ("echo".into(), ev.raw_payload_json.clone()),
                ])],
                true,
                None,
            );
            out_messages.push((cb.tab_id, reply));
        } else {
            let ack = JsonVal::Obj(vec![
                ("__cefKind".into(), JsonVal::Str("playgroundAck".into())),
                ("ctxId".into(), JsonVal::Str(ev.ctx_id.clone())),
                ("received".into(), ev.raw_payload_json.clone()),
            ])
            .to_json_string();
            out_messages.push((ev.tab_id, ack));
        }
    });

    repo
}
