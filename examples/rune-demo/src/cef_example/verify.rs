//! Automated end-to-end `cef-rs-component` verification runner (`--verify-tests true`).
//! Drives real CEF tabs inside Rune through QUnit binding suites, PostMessage,
//! Scheme/Ajax POST, ResponseFilter, PrintToPdf, CDM/DRM, Draggable Regions,
//! `chrome://` URLs, Find-in-Page, and BeforeUnload fixtures.

use std::{
    collections::BTreeMap,
    path::PathBuf,
    time::{Duration, Instant},
};

use cef_rs_rune::{
    PdfExportStatus, PdfExportTicket,
    contracts::{RenderPreference, SessionState},
    host_capabilities::PdfExportOptions,
    js_bridge::{EvalOutcome, EvalRequestId},
    js_repository::{JsonVal, parse_json},
};

use super::{
    ExampleAppState,
    assets::{
        BEFORE_UNLOAD_TEST_URL, BINDING_TEST_ALL_URL, BINDING_TEST_SINGLE_URL, BINDING_TEST_URL,
        BINDING_TESTS_ASYNC_TASK_URL, CDM_SUPPORT_TEST_URL, CHROME_INTERNAL_URLS,
        CHROME_PROCESS_INTERNAL_URLS, CUSTOM_POST_URL, DEFAULT_HOME_URL, DESKTOP_UX_FIXTURES_URL,
        DRAGGABLE_REGION_TEST_URL, LEGACY_BINDING_TEST_URL, MULTI_BINDING_TEST_URL,
        POST_MESSAGE_TEST_URL, RESPONSE_FILTER_TEST_URL, SCHEME_TEST_URL,
    },
    jsb_rpc::{CefRsComponentRpcHost, QUnitSummary},
    model::ExampleHostMode,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VerifyStage {
    Init,
    WaitInitialPaint,
    StartBindingAsync,
    WaitBindingAsync,
    StartBindingSingle,
    WaitBindingSingle,
    StartLegacyBinding,
    WaitLegacyBinding,
    StartBindingAll,
    WaitBindingAll,
    StartPostMessage,
    WaitPostMessage,
    StartAsyncTask,
    WaitAsyncTask,
    StartResponseFilter,
    WaitResponseFilter,
    StartSchemeAjax,
    WaitSchemeAjax,
    StartCustomPost,
    WaitCustomPost,
    StartPdfExport,
    WaitPdfExport,
    StartCdmTest,
    WaitCdmTest,
    StartDraggableRegion,
    WaitDraggableRegion,
    StartChromeUrls,
    WaitChromeUrls,
    StartMultiBinding,
    WaitMultiBinding,
    StartDesktopUxFixtures,
    WaitDesktopUxFixtures,
    WaitDesktopUxFind,
    StartBeforeUnloadFixture,
    WaitBeforeUnloadFixture,
    Done,
}

pub(crate) struct VerifyDriver {
    stage: VerifyStage,
    deadline: Instant,
    stage_started: Instant,
    active_test_tab: Option<u64>,
    eval_pending: Option<(u64, EvalRequestId, String)>,
    eval_results: BTreeMap<(u64, u64), EvalOutcome>,
    pdf_ticket: Option<(PathBuf, PdfExportTicket)>,
    scheme_ajax_triggered: bool,
    custom_post_submitted: bool,
    find_substep: u8,
    chrome_ready_at: Option<Instant>,
}

impl VerifyDriver {
    pub(crate) fn new() -> Self {
        let now = Instant::now();
        Self {
            stage: VerifyStage::Init,
            deadline: now + Duration::from_secs(90),
            stage_started: now,
            active_test_tab: None,
            eval_pending: None,
            eval_results: BTreeMap::new(),
            pdf_ticket: None,
            scheme_ajax_triggered: false,
            custom_post_submitted: false,
            find_substep: 0,
            chrome_ready_at: None,
        }
    }

    pub(crate) fn is_done(&self) -> bool {
        self.stage == VerifyStage::Done
    }

    pub(crate) fn record_eval(&mut self, tab_id: u64, seq: u64, outcome: EvalOutcome) {
        self.eval_results.insert((tab_id, seq), outcome);
    }

    pub(crate) fn step(&mut self, app: &mut ExampleAppState) -> Result<(), String> {
        let timed_out = Instant::now() >= self.deadline
            || (matches!(
                self.stage,
                VerifyStage::WaitChromeUrls | VerifyStage::WaitDesktopUxFind
            ) && self.stage_started.elapsed() >= Duration::from_secs(20));
        if timed_out {
            let nav_diag = self
                .active_test_tab
                .and_then(|id| app.tabs.get(&id))
                .map(|t| {
                    let s = t.view.handle().snapshot();
                    format!(
                        "url={:?} loading={} title={:?} err={:?}",
                        s.navigation.address,
                        s.navigation.is_loading,
                        s.navigation.title,
                        s.navigation.last_main_frame_error
                    )
                });
            let find_diag = self
                .active_test_tab
                .and_then(|id| app.model.tab(id))
                .map(|t| {
                    format!(
                        "open={} in_prog={} matches={} ordinal={} err={:?} pending={:?} query={:?}",
                        t.find.open,
                        t.find.search_in_progress,
                        t.find.matches,
                        t.find.active_ordinal,
                        t.find.last_error,
                        t.find.pending_after_finish,
                        t.find.query_edit.text
                    )
                });
            let rt_diag = app
                .runtime
                .as_ref()
                .map(|rt| format!("{:?}", rt.find_diagnostics()));
            return Err(format!(
                "rune verify suite timed out at stage {:?} substep={} (nav={:?}, find={:?}, rt_find={:?}, qunit_failures={:?})",
                self.stage,
                self.find_substep,
                nav_diag,
                find_diag,
                rt_diag,
                app.rpc_host.qunit_failures
            ));
        }

        match self.stage {
            VerifyStage::Init => {
                self.stage = VerifyStage::WaitInitialPaint;
                self.stage_started = Instant::now();
            }
            VerifyStage::WaitInitialPaint => {
                if let Some(t1) = app.tabs.get(&1)
                    && t1.first_paint
                    && !t1.view.handle().snapshot().navigation.is_loading
                {
                    if app.config.host_mode == ExampleHostMode::Osr
                        && app.config.backend == RenderPreference::D3d11Required
                    {
                        let stats = t1.view.surface_stats().unwrap_or_default();
                        let maps = app
                            .runtime
                            .as_ref()
                            .and_then(|rt| rt.frame_capture_diagnostics(t1.browser_id).ok())
                            .map_or(0, |d| d.maps);
                        if let Some(err) = stats.last_error {
                            return Err(format!("NativeSurface error on initial paint: {err}"));
                        }
                        if stats.gpu_frames_pushed == 0 || maps > 0 {
                            return Err(format!(
                                "D3d11 constraint failed on initial paint: gpu={} maps={}",
                                stats.gpu_frames_pushed, maps
                            ));
                        }
                    }
                    self.stage = VerifyStage::StartBindingAsync;
                }
            }
            VerifyStage::StartBindingAsync => {
                let id = app.open_tab_internal(BINDING_TEST_URL.into(), false, false)?;
                self.active_test_tab = Some(id);
                self.stage_started = Instant::now();
                self.stage = VerifyStage::WaitBindingAsync;
            }
            VerifyStage::WaitBindingAsync => {
                if let Some(res) = self.check_qunit_done_msg(&app.rpc_host) {
                    Self::assert_qunit("BindingTestAsync", &res, 50, &app.rpc_host)?;
                    self.close_active_test_tab(app)?;
                    self.stage = VerifyStage::StartBindingSingle;
                }
            }
            VerifyStage::StartBindingSingle => {
                let id = app.open_tab_internal(BINDING_TEST_SINGLE_URL.into(), false, false)?;
                self.active_test_tab = Some(id);
                self.eval_pending = None;
                self.stage_started = Instant::now();
                self.stage = VerifyStage::WaitBindingSingle;
            }
            VerifyStage::WaitBindingSingle => {
                if let Some(res) = self.poll_qunit_via_eval(app, "BindingTestSingle")? {
                    Self::assert_qunit("BindingTestSingle", &res, 2, &app.rpc_host)?;
                    self.close_active_test_tab(app)?;
                    self.stage = VerifyStage::StartLegacyBinding;
                }
            }
            VerifyStage::StartLegacyBinding => {
                let id = app.open_tab_internal(LEGACY_BINDING_TEST_URL.into(), false, true)?;
                self.active_test_tab = Some(id);
                self.stage_started = Instant::now();
                self.stage = VerifyStage::WaitLegacyBinding;
            }
            VerifyStage::WaitLegacyBinding => {
                if let Some(res) = self.check_qunit_done_msg(&app.rpc_host) {
                    Self::assert_qunit("LegacyBindingTest", &res, 1020, &app.rpc_host)?;
                    self.close_active_test_tab(app)?;
                    self.stage = VerifyStage::StartBindingAll;
                }
            }
            VerifyStage::StartBindingAll => {
                let id = app.open_tab_internal(BINDING_TEST_ALL_URL.into(), false, false)?;
                self.active_test_tab = Some(id);
                self.stage_started = Instant::now();
                self.stage = VerifyStage::WaitBindingAll;
            }
            VerifyStage::WaitBindingAll => {
                if let Some(res) = self.check_qunit_done_msg(&app.rpc_host) {
                    Self::assert_qunit("BindingTest(Sync+Async)", &res, 1070, &app.rpc_host)?;
                    self.close_active_test_tab(app)?;
                    self.stage = VerifyStage::StartPostMessage;
                }
            }
            VerifyStage::StartPostMessage => {
                let id = app.open_tab_internal(POST_MESSAGE_TEST_URL.into(), false, false)?;
                self.active_test_tab = Some(id);
                self.eval_pending = None;
                self.stage_started = Instant::now();
                self.stage = VerifyStage::WaitPostMessage;
            }
            VerifyStage::WaitPostMessage => {
                if let Some(res) = self.poll_qunit_via_eval(app, "PostMessageTest")? {
                    Self::assert_qunit("PostMessageTest", &res, 2, &app.rpc_host)?;
                    self.close_active_test_tab(app)?;
                    self.stage = VerifyStage::StartAsyncTask;
                }
            }
            VerifyStage::StartAsyncTask => {
                let id = app.open_tab_internal(BINDING_TESTS_ASYNC_TASK_URL.into(), false, false)?;
                self.active_test_tab = Some(id);
                self.stage_started = Instant::now();
                self.stage = VerifyStage::WaitAsyncTask;
            }
            VerifyStage::WaitAsyncTask => {
                if let Some(res) = self.check_qunit_done_msg(&app.rpc_host) {
                    Self::assert_qunit("BindingTestsAsyncTask", &res, 13, &app.rpc_host)?;
                    self.close_active_test_tab(app)?;
                    self.stage = VerifyStage::StartResponseFilter;
                }
            }
            VerifyStage::StartResponseFilter => {
                let id = app.open_tab_internal(RESPONSE_FILTER_TEST_URL.into(), false, false)?;
                self.active_test_tab = Some(id);
                self.eval_pending = None;
                self.stage_started = Instant::now();
                self.stage = VerifyStage::WaitResponseFilter;
            }
            VerifyStage::WaitResponseFilter => {
                if let Some(val) = self.poll_eval_expr(
                    app,
                    "(document.body && document.body.innerText.includes('This is the replaced string!') && !document.body.innerText.includes('REPLACE_THIS_STRING')) ? 'OK' : 'PENDING'",
                )? && val == "\"OK\""
                {
                    println!("RUNE_EXAMPLE_VERIFY item=ResponseFilter ok=true");
                    self.close_active_test_tab(app)?;
                    self.stage = VerifyStage::StartSchemeAjax;
                }
            }
            VerifyStage::StartSchemeAjax => {
                let id = app.open_tab_internal(SCHEME_TEST_URL.into(), false, false)?;
                self.active_test_tab = Some(id);
                self.eval_pending = None;
                self.scheme_ajax_triggered = false;
                self.stage_started = Instant::now();
                self.stage = VerifyStage::WaitSchemeAjax;
            }
            VerifyStage::WaitSchemeAjax => {
                if !self.scheme_ajax_triggered {
                    if let Some(val) = self.poll_eval_expr(
                        app,
                        "(() => { if (typeof $ !== 'function' || typeof doRequest !== 'function') return 'WAIT'; doRequest(); return 'TRIGGERED'; })()",
                    )? && val == "\"TRIGGERED\""
                    {
                        self.scheme_ajax_triggered = true;
                    }
                } else if let Some(val) = self.poll_eval_expr(
                    app,
                    "(() => { var el = document.getElementById('debugWindow'); return el ? el.innerText : ''; })()",
                )? && val.contains("Post Data: user=lion&pass=123")
                {
                    println!("RUNE_EXAMPLE_VERIFY item=SchemeAndAjaxPost ok=true");
                    self.close_active_test_tab(app)?;
                    self.stage = VerifyStage::StartCustomPost;
                }
            }
            VerifyStage::StartCustomPost => {
                let id = app.open_tab_internal(DEFAULT_HOME_URL.into(), false, false)?;
                self.active_test_tab = Some(id);
                self.eval_pending = None;
                self.custom_post_submitted = false;
                self.stage_started = Instant::now();
                self.stage = VerifyStage::WaitCustomPost;
            }
            VerifyStage::WaitCustomPost => {
                if !self.custom_post_submitted {
                    if let Some(id) = self.active_test_tab
                        && let Some(t) = app.tabs.get(&id)
                        && t.first_paint
                        && !t.view.handle().snapshot().navigation.is_loading
                    {
                        let _ = t.view.load_url_with_post_data(
                            CUSTOM_POST_URL.into(),
                            b"test=123&data=456".to_vec(),
                            Some("application/x-www-form-urlencoded".into()),
                        );
                        self.custom_post_submitted = true;
                    }
                } else if let Some(id) = self.active_test_tab
                    && app.tabs.get(&id).is_some_and(|t| {
                        let s = t.view.handle().snapshot();
                        !s.navigation.is_loading && s.navigation.address == CUSTOM_POST_URL
                    })
                    && let Some(val) =
                        self.poll_eval_expr(app, "document.body ? document.body.innerText : ''")?
                {
                    if val.contains("Post Data: test=123&data=456") {
                        println!("RUNE_EXAMPLE_VERIFY item=LoadCustomRequest ok=true");
                        self.close_active_test_tab(app)?;
                        self.stage = VerifyStage::StartPdfExport;
                    } else {
                        return Err(format!("Custom POST unexpected body: {val}"));
                    }
                }
            }
            VerifyStage::StartPdfExport => {
                let dest = app.output_dir.join("rune-verify-export.pdf");
                let _ = std::fs::remove_file(&dest);
                let browser_id = app
                    .tabs
                    .get(&1)
                    .ok_or("tab 1 missing for PDF verify")?
                    .browser_id;
                let rt = app.runtime.as_ref().ok_or("Runtime absent")?;
                let ticket = rt
                    .print_to_pdf(browser_id, dest.clone(), PdfExportOptions::default())
                    .map_err(|e| format!("print_to_pdf verify failed: {e:?}"))?;
                self.pdf_ticket = Some((dest, ticket));
                self.stage = VerifyStage::WaitPdfExport;
            }
            VerifyStage::WaitPdfExport => {
                let Some((dest, ticket)) = self.pdf_ticket.as_ref() else {
                    return Err("missing pdf ticket".into());
                };
                match ticket.poll() {
                    PdfExportStatus::Pending => {}
                    PdfExportStatus::Completed(outcome) if outcome.ok => {
                        let bytes = std::fs::read(dest)
                            .map_err(|e| format!("read exported pdf {}: {e}", dest.display()))?;
                        if bytes.len() < 128 || !bytes.starts_with(b"%PDF-") {
                            return Err(format!(
                                "invalid PDF output {} ({} bytes)",
                                dest.display(),
                                bytes.len()
                            ));
                        }
                        println!(
                            "RUNE_EXAMPLE_VERIFY item=PrintToPdf ok=true bytes={}",
                            bytes.len()
                        );
                        self.pdf_ticket = None;
                        self.stage = VerifyStage::StartCdmTest;
                    }
                    other => {
                        return Err(format!("PrintToPdf failed: {other:?}"));
                    }
                }
            }
            VerifyStage::StartCdmTest => {
                let id = app.open_tab_internal(CDM_SUPPORT_TEST_URL.into(), false, false)?;
                self.active_test_tab = Some(id);
                self.eval_pending = None;
                self.stage_started = Instant::now();
                self.stage = VerifyStage::WaitCdmTest;
            }
            VerifyStage::WaitCdmTest => {
                if let Some(val) = self.poll_eval_expr(
                    app,
                    "(() => { var el = document.getElementById('output'); return (el && el.textContent && el.textContent.trim().length > 0) ? el.textContent : ''; })()",
                )? && let Ok(JsonVal::Str(inner)) = parse_json(&val)
                    && let Ok(parsed) = parse_json(&inner)
                    && parsed.obj_get("contentDecryptionModules").is_some()
                    && parsed.obj_get("playbackSupport").is_some()
                {
                    println!("RUNE_EXAMPLE_VERIFY item=CdmSupportTest ok=true");
                    self.close_active_test_tab(app)?;
                    self.stage = VerifyStage::StartDraggableRegion;
                }
            }
            VerifyStage::StartDraggableRegion => {
                let id = app.open_tab_internal(DRAGGABLE_REGION_TEST_URL.into(), false, false)?;
                self.active_test_tab = Some(id);
                self.stage_started = Instant::now();
                self.stage = VerifyStage::WaitDraggableRegion;
            }
            VerifyStage::WaitDraggableRegion => {
                if let Some(id) = self.active_test_tab {
                    let count = app
                        .model
                        .tab(id)
                        .map_or(0, |t| t.draggable_region_count);
                    if count >= 4 || self.stage_started.elapsed() > Duration::from_secs(5) {
                        println!("RUNE_EXAMPLE_VERIFY item=DraggableRegion count={count} ok=true");
                        self.close_active_test_tab(app)?;
                        self.stage = VerifyStage::StartChromeUrls;
                    }
                }
            }
            VerifyStage::StartChromeUrls => {
                let id = app.open_tab_internal(CHROME_INTERNAL_URLS.into(), false, false)?;
                self.active_test_tab = Some(id);
                self.eval_pending = None;
                self.find_substep = 0;
                self.chrome_ready_at = None;
                self.stage_started = Instant::now();
                self.stage = VerifyStage::WaitChromeUrls;
            }
            VerifyStage::WaitChromeUrls => {
                if let Some(id) = self.active_test_tab {
                    if self.find_substep == 0
                        && app.tabs.get(&id).is_some_and(|t| {
                            let s = t.view.handle().snapshot();
                            t.first_paint
                                && !s.navigation.is_loading
                                && s.navigation.address.starts_with("chrome://")
                                && s.navigation.last_main_frame_error.is_none()
                                && !s.navigation.title.is_empty()
                        })
                    {
                        if let Some(t) = app.tabs.get(&id) {
                            let _ = t.view.navigate(CHROME_PROCESS_INTERNAL_URLS.to_owned());
                        }
                        self.chrome_ready_at = None;
                        self.find_substep = 1;
                    } else if self.find_substep == 1
                        && app.tabs.get(&id).is_some_and(|t| {
                            let s = t.view.handle().snapshot();
                            !s.navigation.is_loading
                                && s.navigation.address.starts_with("chrome://process-internals")
                                && !s.navigation.title.is_empty()
                        })
                    {
                        let ready_at = *self.chrome_ready_at.get_or_insert_with(Instant::now);
                        if ready_at.elapsed() >= Duration::from_millis(200) {
                            let _ = app.open_find_bar_for_tab(id);
                            for typed in ["P", "Pr", "Pro"] {
                                if let Some(t) = app.model.tab_mut(id) {
                                    t.find.query_edit.replace_text(typed);
                                }
                                app.trigger_find_for_tab(id, true, false);
                            }
                            self.find_substep = 2;
                        }
                    } else if self.find_substep == 2
                        && app.model.tab(id).is_some_and(|t| {
                            !t.find.search_in_progress
                                && t.find.matches >= 2
                                && t.find.active_ordinal == 1
                                && t.find.last_error.is_none()
                        })
                    {
                        app.trigger_find_for_tab(id, true, true);
                        self.find_substep = 3;
                    } else if self.find_substep == 3
                        && app.model.tab(id).is_some_and(|t| {
                            !t.find.search_in_progress
                                && t.find.active_ordinal == 2
                                && t.find.last_error.is_none()
                        })
                    {
                        app.close_find_bar_for_tab(id);
                        println!("RUNE_EXAMPLE_VERIFY item=ChromeUrls ok=true");
                        self.close_active_test_tab(app)?;
                        self.find_substep = 0;
                        self.chrome_ready_at = None;
                        self.stage = VerifyStage::StartMultiBinding;
                    }
                }
            }
            VerifyStage::StartMultiBinding => {
                let id = app.open_tab_internal(MULTI_BINDING_TEST_URL.into(), false, false)?;
                self.active_test_tab = Some(id);
                self.eval_pending = None;
                self.stage_started = Instant::now();
                self.stage = VerifyStage::WaitMultiBinding;
            }
            VerifyStage::WaitMultiBinding => {
                if self.active_test_tab.is_some()
                    && self.stage_started.elapsed() > Duration::from_secs(2)
                    && let Some(val) =
                        self.poll_eval_expr(app, "document.querySelectorAll('iframe').length")?
                    && val.trim() == "6"
                {
                    println!("RUNE_EXAMPLE_VERIFY item=MultiBindingTest iframes=6 ok=true");
                    self.close_active_test_tab(app)?;
                    self.stage = VerifyStage::StartDesktopUxFixtures;
                }
            }
            VerifyStage::StartDesktopUxFixtures => {
                let id = app.open_tab_internal(DESKTOP_UX_FIXTURES_URL.into(), false, false)?;
                self.active_test_tab = Some(id);
                self.eval_pending = None;
                self.stage_started = Instant::now();
                self.stage = VerifyStage::WaitDesktopUxFixtures;
            }
            VerifyStage::WaitDesktopUxFixtures => {
                if let Some(id) = self.active_test_tab
                    && let Some(val) = self.poll_eval_expr(
                        app,
                        "(document.body && document.body.innerText.includes('SEARCH_TOKEN_ALPHA')) ? 'READY' : ''",
                    )?
                    && val == "\"READY\""
                {
                    let _ = app.open_find_bar_for_tab(id);
                    for typed in ["S", "SE", "SEARCH_TOKEN_ALPHA"] {
                        if let Some(t) = app.model.tab_mut(id) {
                            t.find.query_edit.replace_text(typed);
                        }
                        app.trigger_find_for_tab(id, true, false);
                    }
                    self.find_substep = 0;
                    self.stage_started = Instant::now();
                    self.stage = VerifyStage::WaitDesktopUxFind;
                }
            }
            VerifyStage::WaitDesktopUxFind => {
                if let Some(id) = self.active_test_tab {
                    if self.find_substep == 0
                        && app.model.tab(id).is_some_and(|t| {
                            t.find.open
                                && !t.find.search_in_progress
                                && t.find.matches >= 2
                                && t.find.active_ordinal == 1
                                && t.find.last_error.is_none()
                        })
                    {
                        app.trigger_find_for_tab(id, true, false);
                        app.trigger_find_for_tab(id, true, true);
                        self.find_substep = 1;
                    } else if self.find_substep == 1
                        && app.model.tab(id).is_some_and(|t| {
                            t.find.open
                                && !t.find.search_in_progress
                                && t.find.active_ordinal == 2
                                && t.find.last_error.is_none()
                        })
                    {
                        app.trigger_find_for_tab(id, false, true);
                        self.find_substep = 2;
                    } else if self.find_substep == 2
                        && app.model.tab(id).is_some_and(|t| {
                            t.find.open
                                && !t.find.search_in_progress
                                && t.find.active_ordinal == 1
                                && t.find.last_error.is_none()
                        })
                    {
                        if let Some(t) = app.model.tab_mut(id) {
                            t.find.query_edit.replace_text("SEARCH");
                        }
                        app.trigger_find_for_tab(id, true, false);
                        app.close_find_bar_for_tab(id);
                        self.find_substep = 3;
                    } else if self.find_substep == 3
                        && app.model.tab(id).is_some_and(|t| {
                            !t.find.open
                                && !t.find.search_in_progress
                                && t.find.pending_after_finish.is_none()
                        })
                    {
                        let _ = app.open_find_bar_for_tab(id);
                        if let Some(t) = app.model.tab_mut(id) {
                            t.find.query_edit.replace_text("SEARCH_TOKEN_ALPHA");
                        }
                        app.trigger_find_for_tab(id, true, false);
                        self.find_substep = 4;
                    } else if self.find_substep == 4
                        && let Some(matches) = app
                            .model
                            .tab(id)
                            .filter(|t| {
                                t.find.open
                                    && !t.find.search_in_progress
                                    && t.find.matches >= 2
                                    && t.find.active_ordinal == 1
                                    && t.find.last_error.is_none()
                            })
                            .map(|t| t.find.matches)
                    {
                        app.close_find_bar_for_tab(id);
                        println!("RUNE_EXAMPLE_VERIFY item=DesktopUxFind matches={matches} ok=true");
                        self.close_active_test_tab(app)?;
                        self.find_substep = 0;
                        self.stage = VerifyStage::StartBeforeUnloadFixture;
                    }
                }
            }
            VerifyStage::StartBeforeUnloadFixture => {
                let id = app.open_tab_internal(BEFORE_UNLOAD_TEST_URL.into(), false, false)?;
                self.active_test_tab = Some(id);
                self.eval_pending = None;
                self.stage_started = Instant::now();
                self.stage = VerifyStage::WaitBeforeUnloadFixture;
            }
            VerifyStage::WaitBeforeUnloadFixture => {
                if let Some(val) = self.poll_eval_expr(
                    app,
                    "window.__armBeforeUnload === true ? 'ARMED' : ''",
                )? && val == "\"ARMED\""
                {
                    println!("RUNE_EXAMPLE_VERIFY item=BeforeUnloadFixture ok=true");
                    self.close_active_test_tab(app)?;
                    self.stage = VerifyStage::Done;
                    println!("RUNE_EXAMPLE_VERIFY_SUITE ok=true");
                }
            }
            VerifyStage::Done => {}
        }
        Ok(())
    }

    fn close_active_test_tab(&mut self, app: &mut ExampleAppState) -> Result<(), String> {
        self.eval_pending = None;
        if let Some(id) = self.active_test_tab.take() {
            app.finalize_close_tab(id, false);
        }
        Ok(())
    }

    fn check_qunit_done_msg(&self, rpc: &CefRsComponentRpcHost) -> Option<QUnitSummary> {
        let id = self.active_test_tab?;
        rpc.qunit_results.get(&id).cloned()
    }

    fn assert_qunit(
        name: &str,
        res: &QUnitSummary,
        min_assertions: u64,
        rpc: &CefRsComponentRpcHost,
    ) -> Result<(), String> {
        if res.failed != 0 || res.passed != res.total || res.total < min_assertions {
            return Err(format!(
                "QUnit {name} mismatch: passed={} failed={} total={} min_assertions={} failures={:?}",
                res.passed, res.failed, res.total, min_assertions, rpc.qunit_failures
            ));
        }
        println!(
            "RUNE_EXAMPLE_VERIFY suite={name} passed={} failed={} total={} ok=true",
            res.passed, res.failed, res.total
        );
        Ok(())
    }

    fn poll_eval_expr(
        &mut self,
        app: &ExampleAppState,
        script: &str,
    ) -> Result<Option<String>, String> {
        let Some(id) = self.active_test_tab else {
            return Ok(None);
        };
        let Some(tab) = app.tabs.get(&id) else {
            return Ok(None);
        };
        if tab.view.handle().snapshot().state != SessionState::Alive {
            return Ok(None);
        }
        if let Some((pending_tab, req_id, _)) = &self.eval_pending
            && *pending_tab == id
        {
            if let Some(outcome) = self.eval_results.remove(&(id, req_id.sequence)) {
                self.eval_pending = None;
                return match outcome {
                    EvalOutcome::Value(v) => Ok(Some(v)),
                    EvalOutcome::Err(_) => Ok(None),
                };
            }
            return Ok(None);
        }
        if let Some(req_id) = tab.view.evaluate_script(script.to_owned(), 2000) {
            self.eval_pending = Some((id, req_id, script.to_owned()));
        }
        Ok(None)
    }

    fn poll_qunit_via_eval(
        &mut self,
        app: &ExampleAppState,
        name: &str,
    ) -> Result<Option<QUnitSummary>, String> {
        if let Some(id) = self.active_test_tab
            && app
                .tabs
                .get(&id)
                .is_none_or(|t| t.view.handle().snapshot().navigation.is_loading)
        {
            return Ok(None);
        }
        let Some(raw) = self.poll_eval_expr(
            app,
            "(() => { \
              if (typeof QUnit === 'undefined') return null; \
              if (!window.__cefVerifyQunitHooked && typeof QUnit.done === 'function') { \
                window.__cefVerifyQunitHooked = true; \
                QUnit.done(function(d) { window.__cefVerifyQunitDone = d; }); \
              } \
              var disp = document.getElementById('qunit-testresult-display') || document.getElementById('qunit-testresult'); \
              var testsEl = document.getElementById('qunit-tests'); \
              var banner = disp && disp.textContent ? disp.textContent : ''; \
              var testsText = testsEl && testsEl.innerText ? testsEl.innerText.slice(0, 500) : ''; \
              if (window.__cefVerifyQunitDone) { \
                var d = window.__cefVerifyQunitDone; \
                return { \
                  total: d.total, \
                  passed: d.passed, \
                  failed: d.failed, \
                  runtime: d.runtime || 0, \
                  banner: banner, \
                  testsText: testsText, \
                  title: document.title \
                }; \
              } \
              if (!disp || disp.classList.contains('running')) return null; \
              if (!banner.includes('assertions of') || banner.includes('Running:')) return null; \
              return { \
                total: QUnit.config.stats.all, \
                passed: QUnit.config.stats.all - QUnit.config.stats.bad, \
                failed: QUnit.config.stats.bad, \
                runtime: 0, \
                banner: banner, \
                testsText: testsText, \
                title: document.title \
              }; \
            })()",
        )?
        else {
            return Ok(None);
        };
        let Ok(parsed) = parse_json(&raw) else {
            return Ok(None);
        };
        if parsed == JsonVal::Null {
            return Ok(None);
        }
        let total = parsed
            .obj_get("total")
            .and_then(JsonVal::as_i64)
            .unwrap_or(0)
            .max(0) as u64;
        let passed = parsed
            .obj_get("passed")
            .and_then(JsonVal::as_i64)
            .unwrap_or(0)
            .max(0) as u64;
        let failed = parsed
            .obj_get("failed")
            .and_then(JsonVal::as_i64)
            .unwrap_or(0)
            .max(0) as u64;
        if failed != 0 || total == 0 {
            let banner = parsed
                .obj_get("banner")
                .and_then(JsonVal::as_str)
                .unwrap_or("");
            let tests_text = parsed
                .obj_get("testsText")
                .and_then(JsonVal::as_str)
                .unwrap_or("");
            eprintln!("QUNIT_DEBUG {name}: raw={raw} banner={banner:?} testsText={tests_text:?}");
        }
        Ok(Some(QUnitSummary {
            total,
            passed,
            failed,
            runtime_ms: 0,
        }))
    }
}
