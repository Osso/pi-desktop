use super::ChatView;
use super::{parse_unit_decimal, unit_text};
use crate::app::tests::{apply_frame, click, draw, open_chat};
use gpui_kit::px;
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext, VisualTestContext};
use serde_json::{Value, json};

fn sent(chat: &Entity<ChatView>, cx: &mut TestAppContext) -> Vec<Value> {
    chat.update(cx, |chat, _| chat.hosts.take_outbox(0))
}

fn only_request(chat: &Entity<ChatView>, cx: &mut TestAppContext, kind: &str) -> Value {
    let [request]: [Value; 1] = sent(chat, cx).try_into().unwrap();
    assert_eq!(request["type"], kind);
    request
}

fn reply(chat: &Entity<ChatView>, cx: &mut TestAppContext, request: &Value, data: Value) {
    apply_frame(
        chat,
        cx,
        json!({"type":"response", "id":request["id"], "success":true,"data":data}),
    );
}

fn visible(cx: &mut TestAppContext, window: AnyWindowHandle, selector: &'static str) -> bool {
    draw(cx, window);
    VisualTestContext::from_window(window, cx)
        .debug_bounds(selector)
        .is_some()
}

/// Editors hide by default; this toggle opens and closes one panel.
fn toggle_edit(cx: &mut TestAppContext, window: AnyWindowHandle, selector: &'static str) {
    click(cx, window, selector);
}

/// host 0 (agent-server): alpha has finite limits, beta's disk is null.
fn quotas_data() -> Value {
    json!({"projects":[
        {"projectId":"alpha","uid":1001,"diskUsedBytes":107374182400u64,"diskMaxBytes":200_000_000_000u64,
         "memoryCurrentBytes":1610612736u64,"memoryWorkingBytes":2147483648u64,
         "memoryHighBytes":4294967297u64,"memoryMaxBytes":null},
        {"projectId":"beta","uid":1002,"diskUsedBytes":53687091200u64,"diskMaxBytes":null,
         "memoryCurrentBytes":1073741824u64,"memoryWorkingBytes":1610612736u64,
         "memoryHighBytes":null,"memoryMaxBytes":8589934592u64}
    ]})
}

fn open_page(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<ChatView>) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| chat.links.clear());
    // A spoke joins the hub list: the page still targets only the hub.
    apply_frame(
        &chat,
        cx,
        json!({"type":"machine_updated","machine":{"hostId":"aso","status":"online"}}),
    );
    sent(&chat, cx);
    click(cx, window, "sidebar-quotas");
    let list = only_request(&chat, cx, "list_project_quotas");
    assert_eq!(list["hostId"], "agent-server");
    assert!(list.get("sessionId").is_none(), "hub-only command: {list}");
    reply(&chat, cx, &list, quotas_data());
    (window, chat)
}

fn set_input(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    chat: &Entity<ChatView>,
    key: &(usize, String),
    field: &str,
    value: &str,
) {
    let input = chat.read_with(cx, |chat, _| {
        let panel = &chat.quotas.panels[key];
        match field {
            "disk" => panel.disk.clone(),
            "memory-high" => panel.memory_high.clone(),
            "memory-max" => panel.memory_max.clone(),
            _ => unreachable!(),
        }
        .expect("quota input exists")
    });
    cx.update_window(window, |_, window, cx| {
        input.update(cx, |input, cx| input.set_value(value, window, cx));
    })
    .unwrap();
}

fn input_value(
    chat: &Entity<ChatView>,
    cx: &mut TestAppContext,
    key: &(usize, String),
    field: &str,
) -> String {
    let input = chat.read_with(cx, |chat, _| {
        let panel = &chat.quotas.panels[key];
        match field {
            "disk" => panel.disk.clone(),
            "memory-high" => panel.memory_high.clone(),
            "memory-max" => panel.memory_max.clone(),
            _ => unreachable!(),
        }
        .expect("quota input exists")
    });
    input.read_with(cx, |input, _| input.value().to_string())
}

#[test]
fn quota_units_round_trip_exact_decimals() {
    assert_eq!(
        parse_unit_decimal("1.5", 1_073_741_824),
        Some(1_610_612_736)
    );
    assert_eq!(
        parse_unit_decimal("200", 1_000_000_000),
        Some(200_000_000_000)
    );
    assert_eq!(parse_unit_decimal("0.5", 1_000_000_000), Some(500_000_000));
    assert_eq!(
        parse_unit_decimal(" 2 ", 1_073_741_824),
        Some(2_147_483_648)
    );
    assert_eq!(parse_unit_decimal("", 1_000_000_000), None);
    assert_eq!(parse_unit_decimal("-1", 1_000_000_000), None);
    assert_eq!(parse_unit_decimal("1.5.2", 1_000_000_000), None);
    assert_eq!(parse_unit_decimal("abc", 1_000_000_000), None);
    // 4 GiB + 1 byte: the GiB field rounds to 4.000, so it must read back
    // as the untouched value rather than a re-parsed 4 GiB.
    assert_eq!(unit_text(4_294_967_297, 1_073_741_824), "4");
    assert_eq!(unit_text(1, 1_000_000_000), "0.000000001");
    assert_eq!(
        parse_unit_decimal(&unit_text(1_610_612_737, 1_000_000_000), 1_000_000_000),
        Some(1_610_612_737)
    );
}

#[test]
fn disk_limit_round_trips_the_last_byte_and_rejects_overflow() {
    use super::GB;
    let largest = unit_text(u64::MAX, GB);
    assert_eq!(largest, "18446744073.709551615");
    assert_eq!(parse_unit_decimal(&largest, GB), Some(u64::MAX));
    assert_eq!(parse_unit_decimal("18446744073.709551616", GB), None);
    assert_eq!(parse_unit_decimal(&u128::MAX.to_string(), GB), None);
    assert_eq!(parse_unit_decimal("1.0000000000000000001", GB), None);
}

#[gpui_kit::test]
fn quotas_page_lists_usage_and_read_back_limits(cx: &mut TestAppContext) {
    let (window, chat) = open_page(cx);
    assert!(visible(cx, window, "project-quotas"));
    assert!(visible(cx, window, "quota-project-0-alpha"));
    // Usage shows by default; limit editors stay hidden until asked.
    assert!(visible(cx, window, "quota-edit-0-alpha"));
    assert!(!visible(cx, window, "quota-disk-0-alpha"));
    assert!(!visible(cx, window, "quota-memory-high-0-alpha"));
    assert!(!visible(cx, window, "quota-memory-max-0-alpha"));
    assert!(!visible(cx, window, "quota-apply-0-alpha"));
    // A collapsed project must fit both meters in one compact row.
    let mut visual = VisualTestContext::from_window(window, cx);
    let alpha = visual.debug_bounds("quota-project-0-alpha").unwrap();
    let beta = visual.debug_bounds("quota-project-0-beta").unwrap();
    let pitch = beta.top() - alpha.top();
    assert!(
        pitch >= alpha.size.height && pitch <= px(60.),
        "row pitch: {pitch:?}"
    );
    // Beta is read-only: no editor and no toggle can open one.
    assert!(visible(cx, window, "quota-readonly-0-beta"));
    assert!(!visible(cx, window, "quota-edit-0-beta"));
    assert!(!visible(cx, window, "quota-disk-0-beta"));
    assert!(!visible(cx, window, "quota-memory-high-0-beta"));
    assert!(!visible(cx, window, "quota-memory-max-0-beta"));
    assert!(!visible(cx, window, "quota-apply-0-beta"));
    toggle_edit(cx, window, "quota-edit-0-alpha");
    assert!(visible(cx, window, "quota-disk-0-alpha"));
    assert!(visible(cx, window, "quota-memory-high-0-alpha"));
    assert!(visible(cx, window, "quota-memory-max-0-alpha"));
    let mut visual = VisualTestContext::from_window(window, cx);
    let disk = visual.debug_bounds("quota-disk-0-alpha").unwrap();
    let throttle = visual.debug_bounds("quota-memory-high-0-alpha").unwrap();
    let hard = visual.debug_bounds("quota-memory-max-0-alpha").unwrap();
    let page = visual.debug_bounds("project-quotas").unwrap();
    assert!(disk.size.width > px(0.));
    assert!(hard.right() <= page.right());
    for (left, right) in [(disk, throttle), (throttle, hard)] {
        assert!(left.right() <= right.left() || left.bottom() <= right.top());
    }
    if page.size.width >= px(720.) {
        assert_eq!(disk.top(), hard.top());
    }
    // beta's null disk limit keeps its panel input read-only in state,
    // but the read-only project renders no editor at all.
    assert!(
        !visible(cx, window, "machine-quotas-1"),
        "spokes render no section"
    );
    chat.read_with(cx, |chat, _| {
        let beta = &chat.quotas.panels[&(0, "beta".to_owned())];
        assert!(beta.disk.is_none(), "null disk limit has no input");
        assert!(
            beta.memory_high.is_some(),
            "null RAM high is an editable empty input"
        );
        assert!(beta.memory_max.is_some());
        let alpha = &chat.quotas.panels[&(0, "alpha".to_owned())];
        assert_eq!(alpha.disk_text.as_deref(), Some("200"));
        assert_eq!(alpha.memory_high_text.as_deref(), Some("4"));
        assert_eq!(alpha.memory_max_text, None);
    });

    // Explicit Refresh asks again.
    click(cx, window, "quota-refresh-0");
    let refresh = only_request(&chat, cx, "list_project_quotas");
    reply(&chat, cx, &refresh, quotas_data());
}

#[gpui_kit::test]
fn quota_editors_hidden_by_default_and_toggle_independently(cx: &mut TestAppContext) {
    let (window, chat) = open_page(cx);
    let alpha = (0, "alpha".to_owned());
    // The editable project starts collapsed; beta never gets an editor.
    assert!(visible(cx, window, "quota-edit-0-alpha"));
    assert!(visible(cx, window, "quota-readonly-0-beta"));
    assert!(!visible(cx, window, "quota-edit-0-beta"));
    assert!(!visible(cx, window, "quota-disk-0-alpha"));
    assert!(!visible(cx, window, "quota-apply-0-alpha"));
    // Opening alpha leaves beta read-only.
    toggle_edit(cx, window, "quota-edit-0-alpha");
    assert!(visible(cx, window, "quota-disk-0-alpha"));
    assert!(!visible(cx, window, "quota-disk-0-beta"));
    assert!(!visible(cx, window, "quota-edit-0-beta"));
    // Unsaved text survives hiding and re-opening alpha.
    set_input(cx, window, &chat, &alpha, "memory-high", "9");
    toggle_edit(cx, window, "quota-edit-0-alpha");
    assert!(!visible(cx, window, "quota-disk-0-alpha"));
    assert!(!visible(cx, window, "quota-apply-0-alpha"));
    assert_eq!(input_value(&chat, cx, &alpha, "memory-high"), "9");
    toggle_edit(cx, window, "quota-edit-0-alpha");
    assert!(visible(cx, window, "quota-disk-0-alpha"));
    assert_eq!(input_value(&chat, cx, &alpha, "memory-high"), "9");
}

#[gpui_kit::test]
fn quota_apply_preserves_untouched_exact_values(cx: &mut TestAppContext) {
    let (window, chat) = open_page(cx);
    toggle_edit(cx, window, "quota-edit-0-alpha");
    let alpha = (0, "alpha".to_owned());
    set_input(cx, window, &chat, &alpha, "memory-max", "12");
    click(cx, window, "quota-apply-0-alpha");
    let set = only_request(&chat, cx, "set_project_quota");
    assert_eq!(set["hostId"], "agent-server");
    assert_eq!(set["projectId"], "alpha");
    assert_eq!(set["diskMaxBytes"], 200_000_000_000u64);
    assert_eq!(
        set["memoryHighBytes"], 4_294_967_297u64,
        "untouched high keeps its exact byte"
    );
    assert_eq!(set["memoryMaxBytes"], 12_884_901_888u64);
    assert!(set.get("sessionId").is_none());

    // The set reply carries the full list: fields resync from it and no
    // follow-up list is queued.
    let next = json!({"projects":[
        {"projectId":"alpha","uid":1001,"diskUsedBytes":107374182400u64,"diskMaxBytes":200_000_000_000u64,
         "memoryCurrentBytes":1610612736u64,"memoryWorkingBytes":2147483648u64,
         "memoryHighBytes":4294967297u64,"memoryMaxBytes":12_884_901_888u64}
    ]});
    reply(&chat, cx, &set, next);
    assert!(
        sent(&chat, cx).is_empty(),
        "set read-back needs no extra list"
    );
    assert_eq!(input_value(&chat, cx, &alpha, "memory-max"), "12");
    // Apply leaves the editor expanded.
    assert!(visible(cx, window, "quota-disk-0-alpha"));
    assert!(visible(cx, window, "quota-apply-0-alpha"));
}

#[gpui_kit::test]
fn quota_apply_validates_limits_before_any_write(cx: &mut TestAppContext) {
    let (window, chat) = open_page(cx);
    toggle_edit(cx, window, "quota-edit-0-alpha");
    let alpha = (0, "alpha".to_owned());
    let cases: &[(&str, &str, &str, &str)] = &[
        ("disk", "100", "least used disk plus 5 GB", "200"),
        ("disk", "0", "greater than 0", "200"),
        ("memory-high", "0.5", "at least 1 GiB", "4"),
        ("memory-max", "not a number", "Enter RAM in GiB", ""),
    ];
    for (field, value, error, restore) in cases {
        set_input(cx, window, &chat, &alpha, field, value);
        click(cx, window, "quota-apply-0-alpha");
        assert!(
            sent(&chat, cx).is_empty(),
            "invalid {field}={value} must not write"
        );
        chat.read_with(cx, |chat, _| {
            let text = chat.quotas.panels[&alpha].error.clone().unwrap();
            assert!(text.contains(error), "{field}={value}: {text}");
        });
        set_input(cx, window, &chat, &alpha, field, restore);
    }
    // Untouched values are valid again.
    click(cx, window, "quota-apply-0-alpha");
    let set = only_request(&chat, cx, "set_project_quota");
    assert_eq!(set["diskMaxBytes"], 200_000_000_000u64);
}

#[gpui_kit::test]
fn quota_apply_requires_high_within_max_and_allows_unlimited_combinations(cx: &mut TestAppContext) {
    let (window, chat) = open_page(cx);
    toggle_edit(cx, window, "quota-edit-0-alpha");
    let alpha = (0, "alpha".to_owned());
    // high 8 GiB with max 6 GiB is rejected locally.
    set_input(cx, window, &chat, &alpha, "memory-high", "8");
    set_input(cx, window, &chat, &alpha, "memory-max", "6");
    click(cx, window, "quota-apply-0-alpha");
    assert!(sent(&chat, cx).is_empty());
    chat.read_with(cx, |chat, _| {
        let error = chat.quotas.panels[&alpha].error.clone().unwrap();
        assert!(error.contains("must not exceed"), "{error}");
    });
    // Finite high with unlimited max is allowed.
    set_input(cx, window, &chat, &alpha, "memory-max", "");
    click(cx, window, "quota-apply-0-alpha");
    let set = only_request(&chat, cx, "set_project_quota");
    assert_eq!(set["memoryHighBytes"], 8_589_934_592u64);
    assert_eq!(set["memoryMaxBytes"], Value::Null);
    // Server rejection shows in the panel and keeps the typed text.
    apply_frame(
        &chat,
        cx,
        json!({"type":"response", "id":set["id"], "success":false,
            "error":{"code":"quota_rejected","message":"Nope"}}),
    );
    assert!(visible(
        cx,
        window,
        "quota-error-0-alpha-Nope (quota_rejected)"
    ));
    assert_eq!(input_value(&chat, cx, &alpha, "memory-high"), "8");
    assert!(sent(&chat, cx).is_empty());
    // A refresh after the refusal keeps the error and the dirty text.
    click(cx, window, "quota-refresh-0");
    let refresh = only_request(&chat, cx, "list_project_quotas");
    reply(&chat, cx, &refresh, quotas_data());
    assert!(visible(
        cx,
        window,
        "quota-error-0-alpha-Nope (quota_rejected)"
    ));
    assert_eq!(input_value(&chat, cx, &alpha, "memory-high"), "8");
}

#[gpui_kit::test]
fn quota_header_tracks_machine_space_without_project_inventory(cx: &mut TestAppContext) {
    let (window, chat) = open_page(cx);
    let reading = "quota-space-0-230.59 GB free of 3935.76 GB";
    let update = |cx: &mut TestAppContext, disk: Value| {
        apply_frame(
            &chat,
            cx,
            json!({"type":"machine_updated","machine":{
                "hostId":"agent-server","status":"online","disk":disk
            }}),
        );
    };
    assert!(!visible(cx, window, reading));
    update(
        cx,
        json!({"totalBytes":3935762763776u64,"availableBytes":230588608512u64}),
    );
    assert!(visible(cx, window, reading));
    click(cx, window, "quota-refresh-0");
    let request = only_request(&chat, cx, "list_project_quotas");
    reply(&chat, cx, &request, json!({}));
    assert!(visible(cx, window, "quotas-unavailable-0"));
    assert!(visible(cx, window, reading));
    update(cx, json!({"totalBytes":1000000000,"availableBytes":0}));
    assert!(visible(cx, window, "quota-space-0-0.00 GB free of 1.00 GB"));
    update(
        cx,
        json!({"totalBytes":1000000000,"availableBytes":2000000000}),
    );
    assert!(!visible(
        cx,
        window,
        "quota-space-0-2.00 GB free of 1.00 GB"
    ));
    assert!(!visible(
        cx,
        window,
        "quota-space-0-0.00 GB free of 1.00 GB"
    ));
}

#[gpui_kit::test]
fn quota_apply_is_blocked_when_disconnected(cx: &mut TestAppContext) {
    let (window, chat) = open_page(cx);
    toggle_edit(cx, window, "quota-edit-0-alpha");
    let alpha = (0, "alpha".to_owned());
    set_input(cx, window, &chat, &alpha, "memory-high", "8");

    // The machine drops off the hub: its panels are cleared, the section
    // shows unavailable, and Apply cannot write.
    apply_frame(
        &chat,
        cx,
        json!({"type":"machine_updated","machine":{"hostId":"agent-server","status":"offline"}}),
    );
    sent(&chat, cx);
    chat.read_with(cx, |chat, _| {
        assert!(
            chat.quotas.panels.keys().all(|(host, _)| *host != 0),
            "offline host panels must be cleared"
        );
    });
    assert!(visible(cx, window, "quotas-unavailable-0"));
    chat.update(cx, |chat, cx| chat.apply_quota(0, "alpha", cx));
    assert!(sent(&chat, cx).is_empty(), "offline Apply must not write");
    // A spoke write is refused even through the panel entry point.
    chat.update(cx, |chat, cx| chat.apply_quota(1, "alpha", cx));
    assert!(sent(&chat, cx).is_empty(), "spoke Apply must not write");
}

#[gpui_kit::test]
fn quota_failed_refresh_keeps_dirty_draft_until_project_leaves_inventory(cx: &mut TestAppContext) {
    let (window, chat) = open_page(cx);
    let alpha = (0, "alpha".to_owned());
    toggle_edit(cx, window, "quota-edit-0-alpha");
    set_input(cx, window, &chat, &alpha, "memory-high", "9");
    assert_eq!(input_value(&chat, cx, &alpha, "memory-high"), "9");

    // A failed list refresh marks the inventory unavailable but must not
    // discard the unsaved draft.
    click(cx, window, "quota-refresh-0");
    let refresh = only_request(&chat, cx, "list_project_quotas");
    apply_frame(
        &chat,
        cx,
        json!({"type":"response", "id":refresh["id"], "success":false,
            "error":{"code":"quota_unavailable","message":"Nope"}}),
    );
    assert!(visible(cx, window, "quotas-unavailable-0"));
    assert!(sent(&chat, cx).is_empty(), "failed refresh must not write");
    chat.read_with(cx, |chat, _| {
        assert!(
            chat.quotas.panels.contains_key(&alpha),
            "failed refresh keeps the dirty panel"
        );
    });
    assert_eq!(input_value(&chat, cx, &alpha, "memory-high"), "9");

    // The same inventory returning restores the expanded editor and draft.
    click(cx, window, "quota-refresh-0");
    let refresh = only_request(&chat, cx, "list_project_quotas");
    reply(&chat, cx, &refresh, quotas_data());
    assert!(visible(cx, window, "quota-memory-high-0-alpha"));
    assert!(visible(cx, window, "quota-apply-0-alpha"));
    assert_eq!(input_value(&chat, cx, &alpha, "memory-high"), "9");
    assert!(sent(&chat, cx).is_empty(), "recovery must not write");

    // A valid empty inventory is authoritative: alpha leaves, so its
    // draft is forgotten when the original inventory returns.
    click(cx, window, "quota-refresh-0");
    let refresh = only_request(&chat, cx, "list_project_quotas");
    reply(&chat, cx, &refresh, json!({"projects": []}));
    assert!(!visible(cx, window, "quota-project-0-alpha"));
    chat.read_with(cx, |chat, _| {
        assert!(
            !chat.quotas.panels.contains_key(&alpha),
            "empty inventory drops the departed project's panel"
        );
    });

    click(cx, window, "quota-refresh-0");
    let refresh = only_request(&chat, cx, "list_project_quotas");
    reply(&chat, cx, &refresh, quotas_data());
    toggle_edit(cx, window, "quota-edit-0-alpha");
    assert_eq!(input_value(&chat, cx, &alpha, "memory-high"), "4");
    assert!(sent(&chat, cx).is_empty(), "forgetting must not write");
}

#[gpui_kit::test]
fn quota_dirty_refresh_shows_reload_until_server_values_restored(cx: &mut TestAppContext) {
    let (window, chat) = open_page(cx);
    let alpha = (0, "alpha".to_owned());
    toggle_edit(cx, window, "quota-edit-0-alpha");
    set_input(cx, window, &chat, &alpha, "memory-high", "9");
    assert_eq!(input_value(&chat, cx, &alpha, "memory-high"), "9");
    assert!(visible(cx, window, "quota-apply-0-alpha"));
    assert!(!visible(cx, window, "quota-reload-0-alpha"));

    // A refresh that changed alpha's disk server-side conflicts with the
    // unsaved memory-high draft: keep the draft, block Apply, offer reload.
    click(cx, window, "quota-refresh-0");
    let refresh = only_request(&chat, cx, "list_project_quotas");
    let changed = json!({"projects":[
        {"projectId":"alpha","uid":1001,"diskUsedBytes":107374182400u64,"diskMaxBytes":220_000_000_000u64,
         "memoryCurrentBytes":1610612736u64,"memoryWorkingBytes":2147483648u64,
         "memoryHighBytes":4294967297u64,"memoryMaxBytes":null},
        {"projectId":"beta","uid":1002,"diskUsedBytes":53687091200u64,"diskMaxBytes":null,
         "memoryCurrentBytes":1073741824u64,"memoryWorkingBytes":1610612736u64,
         "memoryHighBytes":null,"memoryMaxBytes":8589934592u64}
    ]});
    reply(&chat, cx, &refresh, changed);
    assert!(
        sent(&chat, cx).is_empty(),
        "conflicting refresh must not write"
    );
    assert_eq!(
        input_value(&chat, cx, &alpha, "memory-high"),
        "9",
        "draft survives the conflicting refresh"
    );
    assert_eq!(input_value(&chat, cx, &alpha, "disk"), "200");
    assert!(!visible(cx, window, "quota-apply-0-alpha"));
    assert!(visible(cx, window, "quota-reload-0-alpha"));

    // Reloading restores the server values and the Apply button, silently.
    click(cx, window, "quota-reload-0-alpha");
    assert!(sent(&chat, cx).is_empty(), "reload must not write");
    assert_eq!(input_value(&chat, cx, &alpha, "disk"), "220");
    assert_eq!(input_value(&chat, cx, &alpha, "memory-high"), "4");
    assert!(visible(cx, window, "quota-apply-0-alpha"));
    assert!(!visible(cx, window, "quota-reload-0-alpha"));
}

fn set_new_input(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    chat: &Entity<ChatView>,
    field: &str,
    value: &str,
) {
    let input = chat.read_with(cx, |chat, _| {
        let form = &chat.quotas.new_project[&0];
        match field {
            "project" => form.project_id.clone(),
            "disk" => form.disk.clone(),
            "memory-high" => form.memory_high.clone(),
            "memory-max" => form.memory_max.clone(),
            _ => unreachable!(),
        }
        .expect("new-project input exists")
    });
    cx.update_window(window, |_, window, cx| {
        input.update(cx, |input, cx| input.set_value(value, window, cx));
    })
    .unwrap();
}

fn new_input_value(chat: &Entity<ChatView>, cx: &mut TestAppContext, field: &str) -> String {
    let input = chat.read_with(cx, |chat, _| {
        let form = &chat.quotas.new_project[&0];
        match field {
            "project" => form.project_id.clone(),
            "disk" => form.disk.clone(),
            "memory-high" => form.memory_high.clone(),
            "memory-max" => form.memory_max.clone(),
            _ => unreachable!(),
        }
        .expect("new-project input exists")
    });
    input.read_with(cx, |input, _| input.value().to_string())
}

#[gpui_kit::test]
fn quota_new_project_form_stays_hidden_until_asked_for(cx: &mut TestAppContext) {
    let (window, chat) = open_page(cx);
    assert!(visible(cx, window, "quota-new-project-0"));
    assert!(!visible(cx, window, "quota-new-id-0"));
    assert!(
        !chat.read_with(cx, |chat, _| chat.quotas.new_project.contains_key(&0)),
        "no form state exists before the toggle"
    );
    click(cx, window, "quota-new-project-0");
    assert!(visible(cx, window, "quota-new-id-0"));
    assert!(visible(cx, window, "quota-new-disk-0"));
    assert!(visible(cx, window, "quota-new-memory-high-0"));
    assert!(visible(cx, window, "quota-new-memory-max-0"));
    assert!(visible(cx, window, "quota-create-0"));
    assert_eq!(new_input_value(&chat, cx, "project"), "");
    // Cancel hides the form again without writing.
    click(cx, window, "quota-new-cancel-0");
    assert!(!visible(cx, window, "quota-new-id-0"));
    assert!(visible(cx, window, "quota-new-project-0"));
    assert!(sent(&chat, cx).is_empty());
}

#[gpui_kit::test]
fn quota_create_project_submits_empty_project_with_optional_ram(cx: &mut TestAppContext) {
    let (window, chat) = open_page(cx);
    click(cx, window, "quota-new-project-0");
    set_new_input(cx, window, &chat, "project", "gamma");
    set_new_input(cx, window, &chat, "disk", "50");
    // RAM fields stay blank: both limits are unlimited (JSON null).
    click(cx, window, "quota-create-0");
    let create = only_request(&chat, cx, "create_project");
    assert_eq!(create["hostId"], "agent-server");
    assert_eq!(create["projectId"], "gamma");
    assert_eq!(create["diskMaxBytes"], 50_000_000_000u64);
    assert_eq!(create["memoryHighBytes"], Value::Null);
    assert_eq!(create["memoryMaxBytes"], Value::Null);
    assert!(create.get("sessionId").is_none());

    // The read-back replaces the inventory: gamma appears as its own
    // panel and the form resets for the next project.
    let next = json!({"projects":[
        {"projectId":"alpha","uid":1001,"diskUsedBytes":107374182400u64,"diskMaxBytes":200_000_000_000u64,
         "memoryCurrentBytes":1610612736u64,"memoryWorkingBytes":2147483648u64,
         "memoryHighBytes":4294967297u64,"memoryMaxBytes":null},
        {"projectId":"gamma","uid":1003,"diskUsedBytes":0u64,"diskMaxBytes":50_000_000_000u64,
         "memoryCurrentBytes":0u64,"memoryWorkingBytes":0u64,
         "memoryHighBytes":null,"memoryMaxBytes":null}
    ]});
    reply(&chat, cx, &create, next);
    assert!(
        sent(&chat, cx).is_empty(),
        "create read-back needs no extra list"
    );
    assert!(visible(cx, window, "quota-project-0-gamma"));
    assert_eq!(new_input_value(&chat, cx, "project"), "");
    assert_eq!(new_input_value(&chat, cx, "disk"), "");
    chat.read_with(cx, |chat, _| {
        let form = &chat.quotas.new_project[&0];
        assert!(!form.busy && form.error.is_none() && form.shown);
    });
}

#[gpui_kit::test]
fn quota_create_project_validates_before_any_write(cx: &mut TestAppContext) {
    let (window, chat) = open_page(cx);
    click(cx, window, "quota-new-project-0");
    let cases: &[(&[(&str, &str)], &str)] = &[
        (&[], "Enter a project ID"),
        (&[("project", "alpha")], "already exists"),
        (&[("project", "gamma")], "Enter the disk hard limit in GB"),
        (&[("project", "gamma"), ("disk", "0")], "greater than 0"),
        (
            &[("project", "gamma"), ("disk", "4")],
            "least used disk plus 5 GB",
        ),
        (
            &[("project", "gamma"), ("disk", "50"), ("memory-max", "0.5")],
            "at least 1 GiB",
        ),
        (
            &[
                ("project", "gamma"),
                ("disk", "50"),
                ("memory-high", "8"),
                ("memory-max", "6"),
            ],
            "must not exceed",
        ),
    ];
    for (fields, error) in cases {
        for (field, value) in *fields {
            set_new_input(cx, window, &chat, field, value);
        }
        click(cx, window, "quota-create-0");
        assert!(sent(&chat, cx).is_empty(), "invalid form must not write");
        chat.read_with(cx, |chat, _| {
            let text = chat.quotas.new_project[&0].error.clone().unwrap();
            assert!(text.contains(error), "{fields:?}: {text}");
        });
    }
    // Fixing the fields submits: finite RAM throttles under the hard cap.
    set_new_input(cx, window, &chat, "memory-max", "12");
    click(cx, window, "quota-create-0");
    let create = only_request(&chat, cx, "create_project");
    assert_eq!(create["projectId"], "gamma");
    assert_eq!(create["diskMaxBytes"], 50_000_000_000u64);
    assert_eq!(create["memoryHighBytes"], 8_589_934_592u64);
    assert_eq!(create["memoryMaxBytes"], 12_884_901_888u64);
}

#[gpui_kit::test]
fn quota_create_project_rejection_keeps_the_typed_form(cx: &mut TestAppContext) {
    let (window, chat) = open_page(cx);
    click(cx, window, "quota-new-project-0");
    set_new_input(cx, window, &chat, "project", "gamma");
    set_new_input(cx, window, &chat, "disk", "50");
    click(cx, window, "quota-create-0");
    let create = only_request(&chat, cx, "create_project");
    assert_eq!(create["type"], "create_project");
    apply_frame(
        &chat,
        cx,
        json!({"type":"response", "id":create["id"], "success":false,
            "error":{"code":"quota_rejected","message":"Nope"}}),
    );
    assert!(visible(
        cx,
        window,
        "quota-create-error-0-Nope (quota_rejected)"
    ));
    assert_eq!(new_input_value(&chat, cx, "project"), "gamma");
    assert_eq!(new_input_value(&chat, cx, "disk"), "50");
    assert!(sent(&chat, cx).is_empty());
}

fn move_page(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<ChatView>) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.refresh_quotas(0, cx);
    });
    let list = only_request(&chat, cx, "list_project_quotas");
    reply(&chat, cx, &list, quotas_data());
    chat.update(cx, |chat, cx| chat.open_project_move(0, "s1", "alpha", cx));
    draw(cx, window);
    (window, chat)
}

fn move_plan(id: &str, folder: &str) -> Value {
    let dest = format!("/projects/{id}/{folder}");
    json!({"planId":"plan1","source":"/p","destination":dest,"projectId":id,"sessions":[
        {"sessionId":"s1","name":null,"cwd":"/p","newCwd":dest,"running":true},
        {"sessionId":"s2","name":"Stopped","cwd":"/p/nested","newCwd":format!("{dest}/nested"),"running":false}
    ]})
}

#[gpui_kit::test]
fn project_move_reviews_all_sessions_before_confirming(cx: &mut TestAppContext) {
    let (window, chat) = move_page(cx);
    let preview = only_request(&chat, cx, "preview_project_move");
    assert_eq!(preview["create"], false);
    reply(&chat, cx, &preview, move_plan("alpha", "p"));
    for selector in [
        "affected-s1",
        "affected-s2",
        "history-warning",
        "confirm-project-move",
    ] {
        assert!(visible(cx, window, selector), "{selector}");
    }
    assert!(sent(&chat, cx).is_empty());
    click(cx, window, "confirm-project-move");
    let confirm = only_request(&chat, cx, "project_move");
    assert_eq!(confirm["planId"], "plan1");
    for key in ["sessionId", "runtimeInstanceId", "projectId", "create"] {
        assert_eq!(confirm[key], preview[key]);
    }
    assert!(!visible(cx, window, "confirm-project-move"));
    reply(
        &chat,
        cx,
        &confirm,
        json!({"sessions":[{"sessionId":"s1","cwd":"/projects/alpha/p","owner":"server","status":"running","runtimeInstanceId":"r2","projectId":"alpha"}]}),
    );
    let attach = only_request(&chat, cx, "attach_session");
    assert_eq!(attach["sessionId"], "s1");
    chat.read_with(cx, |chat, _| {
        assert!(chat.is_open(0, "s1"));
        assert!(chat.project_move_runtime(0, "s1").is_none());
        assert_eq!(
            chat.hosts.list[0].session("s1").unwrap().cwd,
            "/projects/alpha/p"
        );
    });
}

#[gpui_kit::test]
fn project_move_disconnect_discards_confirmation(cx: &mut TestAppContext) {
    let (window, chat) = move_page(cx);
    let preview = only_request(&chat, cx, "preview_project_move");
    reply(&chat, cx, &preview, move_plan("alpha", "p"));
    assert!(visible(cx, window, "confirm-project-move"));
    for status in ["offline", "online"] {
        apply_frame(
            &chat,
            cx,
            json!({"type":"machine_updated","machine":{"hostId":"agent-server","status":status}}),
        );
        assert!(!visible(cx, window, "confirm-project-move"));
        assert!(sent(&chat, cx).iter().all(|frame| !matches!(
            frame["type"].as_str(),
            Some("project_move" | "preview_project_move")
        )));
    }
}

/// Allison's account listed on the shared host while the secondary's own
/// project inventory is unavailable: the primary hub's `accountQuotas`
/// row replaces the placeholder under the secondary, and only the
/// primary may write to it.
fn account_quota_page(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<ChatView>, usize) {
    let (window, chat) = open_page(cx);
    chat.update(cx, |chat, cx| {
        let mut foreign = crate::server::Host::new("agent-server".into(), false);
        foreign.account = chat.hosts.add_account("allison@agent-server");
        chat.hosts.accounts[foreign.account].hub_host_id = Some("agent-server".into());
        foreign.status = crate::server::Status::Online;
        foreign.quotas = crate::server::ProjectQuotaList::Unavailable;
        chat.hosts.list.push(foreign);
        cx.notify();
    });
    // Index 1 is the aso spoke `open_page` added; Allison's machine follows.
    let secondary = 2;
    assert!(
        visible(cx, window, "quotas-unavailable-2"),
        "secondary shows the unavailable placeholder before the primary reply"
    );
    let data = json!({
        "projects": quotas_data()["projects"].clone(),
        "accountQuotas": [{"user": "allison", "uid": 1001,
            "diskUsedBytes": 100_000_000_000u64, "diskMaxBytes": 200_000_000_000u64,
            "memoryCurrentBytes": 37048320u64, "memoryWorkingBytes": 29040640u64,
            "memoryHighBytes": 6442450944u64, "memoryMaxBytes": 8589934592u64}]
    });
    let list = {
        click(cx, window, "quota-refresh-0");
        only_request(&chat, cx, "list_project_quotas")
    };
    reply(&chat, cx, &list, data);
    draw(cx, window);
    (window, chat, secondary)
}

fn set_account_disk(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    chat: &Entity<ChatView>,
    owner: usize,
    user: &str,
    value: &str,
) {
    let input = chat.read_with(cx, |chat, _| {
        chat.quotas.accounts[&(owner, user.to_owned())]
            .input
            .clone()
    });
    cx.update_window(window, |_, window, cx| {
        input.update(cx, |input, cx| input.set_value(value, window, cx));
    })
    .unwrap();
}

fn account_disk_value(
    chat: &Entity<ChatView>,
    cx: &mut TestAppContext,
    owner: usize,
    user: &str,
) -> String {
    chat.read_with(cx, |chat, _| {
        chat.quotas.accounts[&(owner, user.to_owned())]
            .input
            .read_with(cx, |input, _| input.value().to_string())
    })
}

#[gpui_kit::test]
fn quota_account_row_writes_through_primary_while_secondary_is_down(cx: &mut TestAppContext) {
    let (window, chat, secondary) = account_quota_page(cx);
    assert_eq!(secondary, 2);
    let row = "quota-account-2-allison";
    assert!(visible(cx, window, row));
    assert!(
        visible(cx, window, "quota-account-ram-2-allison"),
        "account RAM row shows beside the disk row"
    );
    chat.read_with(cx, |chat, _| {
        let account = &chat.hosts.list[0].account_quotas[0];
        assert_eq!(account.memory_current_bytes, 37048320);
        assert_eq!(account.memory_working_bytes, 29040640);
        assert_eq!(account.memory_high_bytes, Some(6442450944));
        assert_eq!(account.memory_max_bytes, Some(8589934592));
    });
    assert!(
        !visible(cx, window, "quotas-unavailable-2"),
        "the row replaced the secondary's unavailable placeholder"
    );
    assert!(visible(cx, window, "quota-account-edit-0-allison"));
    // The editor stays hidden until asked for.
    assert!(!visible(cx, window, "quota-account-disk-0-allison"));
    assert!(!visible(cx, window, "quota-account-apply-0-allison"));
    click(cx, window, "quota-account-edit-0-allison");
    assert_eq!(
        account_disk_value(&chat, cx, 0, "allison"),
        "200",
        "editor starts at the listed limit"
    );
    assert!(visible(cx, window, "quota-account-disk-0-allison"));
    assert!(visible(cx, window, "quota-account-apply-0-allison"));

    // A limit below used disk plus 5 GB is refused locally.
    set_account_disk(cx, window, &chat, 0, "allison", "104");
    click(cx, window, "quota-account-apply-0-allison");
    assert!(
        sent(&chat, cx).is_empty(),
        "invalid account limit must not write"
    );
    assert_eq!(
        account_disk_value(&chat, cx, 0, "allison"),
        "104",
        "refusal keeps the typed value"
    );
    assert!(
        chat.read_with(cx, |chat, _| chat.quotas.accounts
            [&(0, "allison".to_owned())]
            .error
            .clone())
            .unwrap()
            .contains("at least used disk plus 5 GB"),
        "panel error names the floor"
    );
    assert!(visible(cx, window, "quota-account-apply-0-allison"));

    // A valid edit goes only to the primary account's outbox.
    set_account_disk(cx, window, &chat, 0, "allison", "220");
    click(cx, window, "quota-account-apply-0-allison");
    let set = only_request(&chat, cx, "set_account_quota");
    assert_eq!(set["hostId"], "agent-server");
    assert_eq!(set["user"], "allison");
    assert_eq!(set["diskMaxBytes"], 220_000_000_000u64);
    assert!(set.get("sessionId").is_none(), "hub-only command: {set}");
    assert!(
        chat.read_with(cx, |chat, _| chat.quotas.accounts
            [&(0, "allison".to_owned())]
            .error
            .is_none()),
        "a queued write clears the earlier refusal"
    );
    assert!(
        chat.update(cx, |chat, _| chat.hosts.take_outbox(1))
            .is_empty(),
        "no write through the secondary"
    );

    // A server refusal keeps the typed value and shows its message.
    apply_frame(
        &chat,
        cx,
        json!({"type": "response", "id": set["id"], "success": false,
            "error": {"code": "quota_rejected", "message": "Nope"}}),
    );
    assert_eq!(account_disk_value(&chat, cx, 0, "allison"), "220");
    assert_eq!(
        chat.read_with(cx, |chat, _| chat.quotas.accounts
            [&(0, "allison".to_owned())]
            .error
            .clone())
            .unwrap(),
        "Nope (quota_rejected)"
    );
    assert!(
        visible(cx, window, "quota-account-apply-0-allison"),
        "failure keeps the editor open"
    );
    assert!(sent(&chat, cx).is_empty(), "refusal must not retry");

    // Retrying writes again; the read-back resyncs and closes the editor.
    click(cx, window, "quota-account-apply-0-allison");
    let set = only_request(&chat, cx, "set_account_quota");
    assert_eq!(set["diskMaxBytes"], 220_000_000_000u64);
    let readback = json!({
        "projects": quotas_data()["projects"].clone(),
        "accountQuotas": [{"user": "allison", "uid": 1001,
            "diskUsedBytes": 100_000_000_000u64, "diskMaxBytes": 220_000_000_000u64,
            "memoryCurrentBytes": 37048320u64, "memoryWorkingBytes": 29040640u64,
            "memoryHighBytes": 6442450944u64, "memoryMaxBytes": 8589934592u64}]
    });
    reply(&chat, cx, &set, readback);
    assert!(
        sent(&chat, cx).is_empty(),
        "account read-back needs no extra list"
    );
    assert!(
        chat.read_with(cx, |chat, _| !chat
            .quotas
            .accounts
            .contains_key(&(0, "allison".to_owned()))),
        "read-back closes the editor"
    );
    assert!(visible(cx, window, row));
    // Reopening loads the read-back limit, not the stale typed value.
    click(cx, window, "quota-account-edit-0-allison");
    assert_eq!(account_disk_value(&chat, cx, 0, "allison"), "220");
    assert!(sent(&chat, cx).is_empty(), "reopening must not write");
}

#[gpui_kit::test]
fn quota_account_failed_refresh_keeps_draft_but_empty_inventory_forgets_it(
    cx: &mut TestAppContext,
) {
    let (window, chat, _secondary) = account_quota_page(cx);
    let key = (0, "allison".to_owned());
    let inventory = |account_quotas| {
        json!({"projects": quotas_data()["projects"].clone(),
            "accountQuotas": account_quotas})
    };
    let allison = |disk_max_bytes| {
        json!([{"user": "allison", "uid": 1001,
            "diskUsedBytes": 100_000_000_000u64, "diskMaxBytes": disk_max_bytes,
            "memoryCurrentBytes": 37048320u64, "memoryWorkingBytes": 29040640u64,
            "memoryHighBytes": 6442450944u64, "memoryMaxBytes": 8589934592u64}])
    };
    click(cx, window, "quota-account-edit-0-allison");
    set_account_disk(cx, window, &chat, 0, "allison", "220");
    assert_eq!(account_disk_value(&chat, cx, 0, "allison"), "220");

    // A failed refresh marks the inventory unavailable but keeps the draft;
    // the same inventory returning restores the open editor with it.
    click(cx, window, "quota-refresh-0");
    let refresh = only_request(&chat, cx, "list_project_quotas");
    apply_frame(
        &chat,
        cx,
        json!({"type": "response", "id": refresh["id"], "success": false,
            "error": {"code": "quota_unavailable", "message": "Nope"}}),
    );
    assert!(sent(&chat, cx).is_empty(), "failed refresh must not write");
    chat.read_with(cx, |chat, _| {
        assert!(
            chat.quotas.accounts.contains_key(&key),
            "failed refresh keeps the dirty account editor"
        );
    });
    click(cx, window, "quota-refresh-0");
    let refresh = only_request(&chat, cx, "list_project_quotas");
    reply(&chat, cx, &refresh, inventory(allison(200_000_000_000u64)));
    assert!(visible(cx, window, "quota-account-disk-0-allison"));
    assert!(visible(cx, window, "quota-account-apply-0-allison"));
    assert_eq!(account_disk_value(&chat, cx, 0, "allison"), "220");
    assert!(sent(&chat, cx).is_empty(), "recovery must not write");

    // An explicit empty account list is authoritative: the draft is
    // forgotten, so re-adding the same account at the same baseline
    // opens fresh at 200 instead of resurrecting 220.
    click(cx, window, "quota-refresh-0");
    let refresh = only_request(&chat, cx, "list_project_quotas");
    reply(&chat, cx, &refresh, inventory(json!([])));
    assert!(!visible(cx, window, "quota-account-2-allison"));
    chat.read_with(cx, |chat, _| {
        assert!(
            !chat.quotas.accounts.contains_key(&key),
            "empty account inventory drops the departed account's editor"
        );
    });
    click(cx, window, "quota-refresh-0");
    let refresh = only_request(&chat, cx, "list_project_quotas");
    reply(&chat, cx, &refresh, inventory(allison(200_000_000_000u64)));
    assert!(visible(cx, window, "quota-account-2-allison"));
    assert!(
        !visible(cx, window, "quota-account-disk-0-allison"),
        "re-added account must not reopen the stale draft"
    );
    click(cx, window, "quota-account-edit-0-allison");
    assert_eq!(account_disk_value(&chat, cx, 0, "allison"), "200");
    assert!(sent(&chat, cx).is_empty(), "forgetting must not write");
}

#[gpui_kit::test]
fn project_move_cancel_never_moves(cx: &mut TestAppContext) {
    let (window, chat) = move_page(cx);
    let preview = only_request(&chat, cx, "preview_project_move");
    assert_eq!(preview["projectId"], "alpha");
    assert!(preview.get("diskMaxBytes").is_none());
    reply(&chat, cx, &preview, move_plan("alpha", "p"));
    click(cx, window, "project-move-cancel");
    assert!(!visible(cx, window, "confirm-project-move"));
    assert!(sent(&chat, cx).is_empty());
}

/// The report: Allison's machine showed the server's system disk, but her
/// projects are on a disk of her own.
#[gpui_kit::test]
fn an_account_with_its_own_disk_shows_that_disk(cx: &mut TestAppContext) {
    let (window, chat, secondary) = account_quota_page(cx);
    chat.update(cx, |chat, _| {
        chat.hosts.list[secondary].disk = Some(crate::server::DiskSpace {
            available_bytes: 1_398_550_000_000,
            total_bytes: 3_935_760_000_000,
        });
    });
    let show = |cx: &mut TestAppContext, space: Value| {
        click(cx, window, "quota-refresh-0");
        let list = only_request(&chat, cx, "list_project_quotas");
        let data = json!({
            "projects": quotas_data()["projects"].clone(),
            "accountQuotas": [{"user": "allison", "uid": 1001,
                "diskUsedBytes": 48_920_000_000u64, "diskMaxBytes": 1_900_000_000_000u64,
                "memoryCurrentBytes": 1, "memoryWorkingBytes": 1,
                "memoryHighBytes": null, "memoryMaxBytes": null,
                "dataDisk": {"mount": "/home/allison/Projects", "space": space}}]});
        reply(&chat, cx, &list, data);
    };
    let system_disk = "quota-space-2-1398.55 GB free of 3935.76 GB";
    assert!(visible(cx, window, system_disk), "no own disk reported");

    show(
        cx,
        json!({"totalBytes": 2000398934016u64, "freeBytes": 1137564307456u64}),
    );
    let own_disk = "quota-space-2-1137.56 GB free of 2000.40 GB";
    assert!(visible(cx, window, own_disk));
    assert!(!visible(cx, window, system_disk));
    let mut visual = VisualTestContext::from_window(window, cx);
    let data = visual.debug_bounds("quota-account-data-2-allison").unwrap();
    let home = visual.debug_bounds("quota-account-2-allison").unwrap();
    assert!(data.bottom() <= home.top(), "the own disk comes first");
    assert!(visible(cx, window, "quota-account-edit-0-allison"));

    show(cx, Value::Null);
    let unmounted = "quota-account-data-unmounted-2-allison";
    assert!(visible(cx, window, unmounted));
    assert!(visible(
        cx,
        window,
        "quota-space-2-Projects disk not mounted"
    ));
    assert!(!visible(cx, window, system_disk));
}

#[gpui_kit::test]
fn a_failed_quota_read_shows_no_system_disk_for_a_login(cx: &mut TestAppContext) {
    let (window, chat, secondary) = account_quota_page(cx);
    chat.update(cx, |chat, _| {
        chat.hosts.list[secondary].disk = Some(crate::server::DiskSpace {
            available_bytes: 1_398_550_000_000,
            total_bytes: 3_935_760_000_000,
        });
    });
    let system_disk = "quota-space-2-1398.55 GB free of 3935.76 GB";
    assert!(visible(cx, window, system_disk));
    click(cx, window, "quota-refresh-0");
    let list = only_request(&chat, cx, "list_project_quotas");
    let error = json!({"code":"internal", "message":"read failed"});
    apply_frame(
        &chat,
        cx,
        json!({"type":"response", "id":list["id"], "success":false, "error":error}),
    );
    assert!(!visible(cx, window, system_disk));
}
