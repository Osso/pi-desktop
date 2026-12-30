//! User request 2026-12-11: a main session row lists its
//! capabilities with their state, not one grant entry.

use std::fs;
use std::path::Path;

use serde_json::json;

use super::{
    Capabilities, CapabilityAction, CapabilityItem, Change, Lookups, RemoteExecutionTarget,
    RowTarget,
};
use crate::app::hosts::Selected;
use crate::server::{Host, Hosts, SessionSummary};
use crate::session_grants::{Revoke, SessionGrant, SessionGrants, Source};

fn session(id: &str, computer_use: bool) -> SessionSummary {
    let mut summary = SessionSummary::from_value(&json!({"sessionId": id, "cwd": "/p",
            "name": format!("{id} name"), "status": "running", "owner": "server",
            "runtimeInstanceId": "rt-1"}))
    .unwrap();
    summary.computer_use = computer_use;
    summary
}

/// aso (this computer), agent-server, and a second account's agent-server;
/// each lists s1 (computer use off) and s2 (on).
fn machines() -> Hosts {
    let mut hosts = Hosts::new("agent-server", "aso");
    let mut foreign = Host::new("agent-server".into(), false);
    foreign.account = hosts.add_account("allison@agent-server");
    hosts.list = vec![
        Host::new("aso".into(), true),
        Host::new("agent-server".into(), false),
        foreign,
    ];
    for host in &mut hosts.list {
        host.sessions = vec![session("s1", false), session("s2", true)];
    }
    hosts
}

fn row(host: usize, session_id: &str) -> RowTarget {
    RowTarget::Session {
        host,
        session_id: session_id.into(),
    }
}

fn settings(dir: &Path, refuse_remote_execution: bool) {
    let text = json!({"server": {"allowRemoteExecution": !refuse_remote_execution}});
    fs::write(dir.join("settings.json"), text.to_string()).unwrap();
}

/// Label, checked, clickable (or the number of submenu entries).
fn shown(items: &[CapabilityItem]) -> Vec<(&str, bool, bool)> {
    let clickable = |item: &CapabilityItem| item.action.is_some() || !item.submenu.is_empty();
    items
        .iter()
        .map(|item| (item.label.as_str(), item.checked, clickable(item)))
        .collect()
}

fn items(hosts: &Hosts, target: RowTarget, dir: &Path, lookups: &Lookups) -> Vec<CapabilityItem> {
    Capabilities::read_for_row(hosts, &target, Some(dir))
        .unwrap()
        .items(lookups)
}

fn grant(title: &str, revoke: Revoke) -> SessionGrant {
    SessionGrant {
        title: title.into(),
        revoke,
    }
}

fn found(grants: Vec<SessionGrant>) -> Lookups {
    let sources = vec![Source::Broker, Source::Network];
    Lookups {
        grants: Some(Ok(SessionGrants { grants, sources })),
        ..Lookups::default()
    }
}

/// An authsudo lookup answered with `state` granted (None: not available).
fn with_authsudo(state: Option<bool>) -> Lookups {
    Lookups {
        authsudo: Some(Ok(state)),
        ..Lookups::default()
    }
}

/// This computer's s1 has ended (no runtime); s2 still runs.
fn ended_hosts() -> Hosts {
    let mut hosts = machines();
    hosts.list[0].sessions[0].runtime_instance_id = None;
    hosts
}

#[test]
fn a_remote_main_session_lists_tools_and_the_capabilities_kept_on_its_machine() {
    let dir = tempfile::tempdir().unwrap();
    settings(dir.path(), true);
    let hosts = machines();
    let checking = items(&hosts, row(1, "s2"), dir.path(), &Lookups::default());
    assert_eq!(
        shown(&checking),
        [
            ("Tools and sub-agents on aso (checking…)", false, false),
            ("Computer use (set on agent-server)", true, false),
            ("Local network (set on agent-server)", false, false),
            ("Browser use (set on agent-server)", false, false),
            ("WARP access (set on agent-server)", false, false),
            ("Pi server control (set on agent-server)", false, false),
            ("authsudo (set on agent-server)", false, false),
            ("Session grants (only for sessions on aso)", false, false),
        ]
    );
    let granted = Lookups {
        remote: Some(Ok(Change::Revoke)),
        ..Lookups::default()
    };
    let listed = items(&hosts, row(1, "s1"), dir.path(), &granted);
    assert_eq!(
        shown(&listed),
        [
            ("Tools and sub-agents on aso", true, true),
            ("Computer use (set on agent-server)", false, false),
            ("Local network (set on agent-server)", false, false),
            ("Browser use (set on agent-server)", false, false),
            ("WARP access (set on agent-server)", false, false),
            ("Pi server control (set on agent-server)", false, false),
            ("authsudo (set on agent-server)", false, false),
            ("Session grants (only for sessions on aso)", false, false),
        ]
    );
    let target = RemoteExecutionTarget {
        agent_dir: dir.path().to_owned(),
        local_host_id: "aso".into(),
        remote_host_id: "agent-server".into(),
        session_id: "s1".into(),
    };
    let revoke = CapabilityAction::RemoteExecution(target.clone(), Change::Revoke);
    assert_eq!(listed[0].action, Some(revoke));
    let not_granted = Lookups {
        remote: Some(Ok(Change::Grant)),
        ..Lookups::default()
    };
    let item = &items(&hosts, row(1, "s1"), dir.path(), &not_granted)[0];
    assert_eq!(
        (item.checked, item.action.clone()),
        (
            false,
            Some(CapabilityAction::RemoteExecution(target, Change::Grant))
        )
    );
}

#[test]
fn the_tools_item_is_disabled_with_its_reason_or_absent() {
    let dir = tempfile::tempdir().unwrap();
    let hosts = machines();
    let tools = |host, lookups: &Lookups| items(&hosts, row(host, "s1"), dir.path(), lookups);
    let first = |items: Vec<CapabilityItem>| (items[0].label.clone(), items[0].action.is_some());
    let allowed = (
        "Tools and sub-agents on aso (allowed for all sessions)".into(),
        false,
    );
    // No settings file: Pi allows remote execution by default.
    assert_eq!(first(tools(1, &Lookups::default())), allowed);
    settings(dir.path(), false);
    assert_eq!(first(tools(1, &Lookups::default())), allowed);
    settings(dir.path(), true);
    let failed = Lookups {
        remote: Some(Err("The local Pi server did not respond in time".into())),
        ..Lookups::default()
    };
    let expected = "Tools and sub-agents on aso (The local Pi server did not respond in time)";
    assert_eq!(first(tools(1, &failed)), (expected.into(), false));
    let here = (
        "Tools and sub-agents on aso (session runs here)".into(),
        false,
    );
    assert_eq!(first(tools(0, &Lookups::default())), here);
    // A second account's machine has no tools item; its first item is computer use.
    assert_eq!(tools(2, &Lookups::default()).len(), 7);
    let agent = RowTarget::Agent {
        owner: Selected {
            host: 1,
            session_id: "s1".into(),
        },
        id: "agent_1".into(),
    };
    assert!(Capabilities::read_for_row(&hosts, &agent, Some(dir.path())).is_none());
}

#[test]
fn computer_use_on_this_computer_toggles_the_summarys_state() {
    let dir = tempfile::tempdir().unwrap();
    let hosts = machines();
    let computer_use = |id| items(&hosts, row(0, id), dir.path(), &Lookups::default())[1].clone();
    let off = computer_use("s1");
    assert_eq!((off.label.as_str(), off.checked), ("Computer use", false));
    let enable = CapabilityAction::ComputerUse {
        hub: None,
        session_id: "s1".into(),
        session_label: "s1 name".into(),
        enable: true,
    };
    assert_eq!(off.action, Some(enable));
    let on = computer_use("s2");
    assert_eq!((on.label.as_str(), on.checked), ("Computer use", true));
    let disable = CapabilityAction::ComputerUse {
        hub: None,
        session_id: "s2".into(),
        session_label: "s2 name".into(),
        enable: false,
    };
    assert_eq!(on.action, Some(disable));
}

#[test]
fn session_flags_toggle_independently_and_keep_remote_state_visible() {
    let mut hosts = machines();
    let dir = tempfile::tempdir().unwrap();
    let flags = [
        ("localNetwork", "Local network", "9", "set_local_network"),
        ("browserUse", "Browser use", "10", "set_browser_use"),
        ("warpAccess", "WARP access", "11", "set_warp_access"),
        (
            "serverControl",
            "Pi server control",
            "12",
            "set_server_control",
        ),
        (
            "allowDeployments",
            "Allow deployments",
            "14",
            "set_allow_deployments",
        ),
        (
            "journalAccess",
            "Allow journal access",
            "15",
            "set_journal_access",
        ),
    ];
    for (enabled, ..) in flags {
        let session = SessionSummary::from_value(
            &json!({"sessionId":"s1", "cwd":"/p", "deployEligible":true, (enabled):true}),
        )
        .unwrap();
        for host in &mut hosts.list {
            host.sessions[0] = session.clone();
        }
        let menu = |host| items(&hosts, row(host, "s1"), dir.path(), &Lookups::default());
        let local = menu(0);
        let other = menu(2);
        for (index, (field, label, id, command)) in flags.into_iter().enumerate() {
            let checked = field == enabled;
            let item = &local[index + 2];
            assert_eq!((item.label.as_str(), item.checked), (label, checked));
            assert_eq!(
                item.action.as_ref().unwrap().frames(),
                [json!({"id":id, "type":command, "sessionId":"s1", "enabled":!checked})]
            );
            let remote = &other[index + 1];
            assert_eq!(remote.label, format!("{label} (set on agent-server)"));
            assert_eq!(remote.checked, checked);
            assert!(remote.action.is_none());
        }
    }
}

/// User request 2026-12-24: Keep open is not a capability.
#[test]
fn keep_open_is_a_row_menu_setting_and_not_a_capability() {
    let mut hosts = machines();
    for host in &mut hosts.list {
        host.sessions[1].keep_open = true;
    }
    let read =
        |hosts: &Hosts, host, id| Capabilities::read_for_row(hosts, &row(host, id), None).unwrap();
    let capabilities = read(&hosts, 0, "s1").items(&Lookups::default());
    assert!(!capabilities.iter().any(|i| i.label.contains("Keep open")));
    for (id, checked, notice) in [
        ("s1", false, "Keep open turned on for s1 name"),
        ("s2", true, "Keep open turned off for s2 name"),
    ] {
        let item = read(&hosts, 0, id).keep_open_item();
        assert_eq!((item.label.as_str(), item.checked), ("Keep open", checked));
        let action = item.action.unwrap();
        assert_eq!(
            action.frames(),
            [json!({"id":"13", "type":"set_keep_open", "sessionId":id, "enabled":!checked})]
        );
        assert_eq!(action.notice().0, notice);
    }
    let remote = read(&hosts, 2, "s2").keep_open_item();
    assert_eq!(remote.label, "Keep open (set on agent-server)");
    assert!(remote.checked && remote.action.is_none());
    hosts.accounts[0].hub_host_id = Some("agent-server".into());
    hosts.accounts[0].status = crate::server::Status::Online;
    hosts.list[1].status = crate::server::Status::Online;
    let action = read(&hosts, 1, "s1").keep_open_item().action;
    assert!(
        matches!(action, Some(CapabilityAction::SetFlag { hub: Some(hub), .. }) if hub == "agent-server")
    );
}

#[test]
fn session_flags_only_show_ineligible_grants_for_revocation() {
    let mut hosts = machines();
    let mut summary = json!({"sessionId":"s1", "projectId":"beta", "localNetwork":true});
    let mut menu = |value: &serde_json::Value| {
        hosts.list[0].sessions[0] = SessionSummary::from_value(value).unwrap();
        Capabilities::read_for_row(&hosts, &row(0, "s1"), None)
            .unwrap()
            .items(&Lookups::default())
    };
    for (field, label, id, command) in [
        (
            "allowDeployments",
            "Allow deployments",
            "14",
            "set_allow_deployments",
        ),
        (
            "journalAccess",
            "Allow journal access",
            "15",
            "set_journal_access",
        ),
    ] {
        assert!(!menu(&summary).iter().any(|item| item.label == label));
        summary[field] = json!(true);
        let entries = menu(&summary);
        let item = entries.iter().find(|item| item.label == label).unwrap();
        assert!(item.checked);
        assert_eq!(
            item.action.as_ref().unwrap().frames(),
            [json!({"id":id, "type":command, "sessionId":"s1", "enabled":false})]
        );
    }
}

#[test]
fn session_flags_on_primary_use_direct_stdio_without_a_tools_grant() {
    use crate::server::Status;
    let mut hosts = machines();
    hosts.accounts[0].hub_host_id = Some("agent-server".into());
    hosts.accounts[0].status = Status::Online;
    hosts.list[1].status = Status::Online;
    hosts.list[1].sessions[0] = SessionSummary::from_value(&json!({
        "sessionId":"s1", "projectId":"beta", "deployEligible":true, "unloaded":true, "status":"ended"
    }))
    .unwrap();
    let menu = Capabilities::read_for_row(&hosts, &row(1, "s1"), None).unwrap();
    let entries = menu.items(&Lookups::default());
    for (item, name) in entries[2..8].iter().zip([
        "local network",
        "browser use",
        "WARP access",
        "Pi server control",
        "deployment access",
        "journal access",
    ]) {
        let action = item.action.as_ref().unwrap();
        assert!(
            matches!(action, CapabilityAction::SetFlag { hub: Some(hub), .. } if hub == "agent-server")
        );
        let send = |host: &str| {
            let argv = [
                concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/fixtures/fake_pi_grants.py"
                )
                .into(),
                "server".into(),
                "--stdio".into(),
                host.into(),
            ];
            futures::executor::block_on(crate::remote_grants::exchange_at(
                "primary",
                &argv,
                action.frames().remove(0),
                true,
            ))
        };
        assert_eq!(send("agent-server").unwrap(), json!({}));
        assert_eq!(
            send("aso").unwrap_err().to_string(),
            format!("Expected agent-server for {name}")
        );
    }
}

#[test]
fn computer_use_on_agent_server_requires_an_aso_tools_grant_to_enable() {
    use crate::server::Status;
    let dir = tempfile::tempdir().unwrap();
    settings(dir.path(), true);
    let mut hosts = machines();
    hosts.accounts[0].hub_host_id = Some("agent-server".into());
    hosts.accounts[0].status = Status::Online;
    hosts.list[1].status = Status::Online;
    let remote = |change| Lookups {
        remote: Some(Ok(change)),
        ..Lookups::default()
    };
    let computer = |id, change| items(&hosts, row(1, id), dir.path(), &remote(change))[1].clone();
    assert!(computer("s1", Change::Grant).action.is_none());
    let on = computer("s1", Change::Revoke).action.unwrap();
    assert_eq!(
        on.frames(),
        [json!({"id":"4","type":"set_computer_use","sessionId":"s1","enabled":true})]
    );
    assert!(matches!(on,CapabilityAction::ComputerUse{hub:Some(hub),..} if hub=="agent-server"));
    let off = computer("s2", Change::Grant);
    assert!(off.checked);
    assert!(matches!(
        off.action,
        Some(CapabilityAction::ComputerUse {
            enable: false,
            hub: Some(_),
            ..
        })
    ));
    assert!(
        items(&hosts, row(2, "s1"), dir.path(), &remote(Change::Revoke))[0]
            .action
            .is_none()
    );
}

#[test]
fn signed_hub_authsudo_keeps_its_destination_in_actions_and_errors() {
    let hosts = machines();
    let mut capabilities = Capabilities::read_for_row(&hosts, &row(1, "s1"), None).unwrap();
    capabilities.authsudo_hub = Some("agent-server".into());
    assert!(capabilities.needs_lookup());
    for granted in [true, false] {
        let item = capabilities.authsudo_item(&Some(Ok(Some(granted))));
        assert_eq!(item.checked, granted);
        let Some(CapabilityAction::Authsudo {
            hub,
            session_id,
            enable,
            ..
        }) = item.action
        else {
            panic!("expected authsudo action")
        };
        assert_eq!(hub.as_deref(), Some("agent-server"));
        assert_eq!(session_id, "s1");
        assert_eq!(enable, !granted);
    }
    let failure = Some(Err("The Pi server did not respond in time".into()));
    let item = capabilities.authsudo_item(&failure);
    assert_eq!(
        shown(&[item]),
        [(
            "authsudo (agent-server: The Pi server did not respond in time)",
            false,
            false,
        )]
    );
}

#[test]
fn authsudo_on_this_computer_shows_its_state_and_toggles_it() {
    let dir = tempfile::tempdir().unwrap();
    let hosts = machines();
    let item = |id, lookups: &Lookups| items(&hosts, row(0, id), dir.path(), lookups)[6].clone();
    fn state(item: &CapabilityItem) -> Vec<(&str, bool, bool)> {
        shown(std::slice::from_ref(item))
    }
    assert_eq!(
        state(&item("s1", &Lookups::default())),
        [("authsudo (checking…)", false, false)]
    );
    for (error, label) in [
        (
            "Authsudo needs an active local main session (not_allowed)",
            "authsudo (needs active local session)",
        ),
        (
            "The local Pi server did not respond in time",
            "authsudo (The Pi server did not respond in time)",
        ),
    ] {
        let refused = Lookups {
            authsudo: Some(Err(error.into())),
            ..Lookups::default()
        };
        assert_eq!(state(&item("s1", &refused)), [(label, false, false)]);
    }
    assert_eq!(
        state(&item("s1", &with_authsudo(None))),
        [("authsudo (not available)", false, false)]
    );
    let off = item("s1", &with_authsudo(Some(false)));
    assert_eq!((off.label.as_str(), off.checked), ("authsudo", false));
    assert!(off.action.is_some());
    let mut failed_broker = with_authsudo(Some(true));
    failed_broker.grants = Some(Err("Broker unavailable".into()));
    assert_eq!(
        state(&item("s1", &failed_broker)),
        [("authsudo", true, true)]
    );
}

/// User decision 2026-12-22: show config-guard access and offer only its
/// revoke. An unknown state is never shown as no access.
#[test]
fn config_guard_access_can_be_revoked_but_not_added() {
    let dir = tempfile::tempdir().unwrap();
    let hosts = machines();
    let item = |host, config_access| {
        let lookups = Lookups {
            config_access,
            ..Lookups::default()
        };
        items(&hosts, row(host, "s1"), dir.path(), &lookups)
            .into_iter()
            .find(|item| item.label.starts_with("Config-guard access"))
    };
    let not_active = "Authsudo needs an active local main session (not_allowed)";
    for (lookup, label) in [
        (None, "Config-guard access (checking…)"),
        (Some(Ok(Some(false))), "Config-guard access (none)"),
        (
            Some(Err("Could not read the grant (grant_failed)".into())),
            "Config-guard access (Could not read the grant (grant_failed))",
        ),
        (
            Some(Err(not_active.into())),
            "Config-guard access (needs active local session)",
        ),
    ] {
        assert_eq!(shown(&[item(0, lookup).unwrap()]), [(label, false, false)]);
    }
    assert_eq!(item(0, Some(Ok(None))), None);
    assert_eq!(item(1, None), None);
    let granted = item(0, Some(Ok(Some(true)))).unwrap();
    assert_eq!(
        (granted.label.as_str(), granted.checked),
        ("Config-guard access", true)
    );
    let action = granted.action.unwrap();
    assert_eq!(
        action.frames(),
        [
            json!({"id": "17", "type": "session_grants", "source": "authsudo",
            "action": "revoke_config_access", "sessionId": "s1"})
        ]
    );
    assert_eq!(action.notice().0, "Config-guard access revoked for s1 name");
}

#[test]
fn authsudo_of_an_ended_local_session_can_be_revoked_but_not_granted() {
    let dir = tempfile::tempdir().unwrap();
    let hosts = ended_hosts();
    let item = |lookups: &Lookups| items(&hosts, row(0, "s1"), dir.path(), lookups)[6].clone();
    let not_granted = item(&with_authsudo(Some(false)));
    assert_eq!(
        shown(std::slice::from_ref(&not_granted)),
        [("authsudo (session not running)", false, false)]
    );
    assert_eq!(not_granted.action, None);
    let granted = item(&with_authsudo(Some(true)));
    assert_eq!(
        (granted.label.as_str(), granted.checked),
        ("authsudo", true)
    );
    assert_eq!(
        granted.action.unwrap().frames(),
        [
            json!({"id": "8", "type": "session_grants", "source": "authsudo",
            "action": "revoke", "sessionId": "s1"})
        ]
    );
}

#[test]
fn session_grants_list_each_grant_with_its_revoke_and_revoke_all() {
    let dir = tempfile::tempdir().unwrap();
    let hosts = machines();
    let grants_item =
        |lookups: &Lookups| items(&hosts, row(0, "s1"), dir.path(), lookups)[8].clone();
    let scope = grant(
        "Secrets Broker: mysql-gc:prod (Production)",
        Revoke::Scope("mysql-gc:prod".into()),
    );
    let rule = grant("Network: example.org port 443 tcp", Revoke::Rule(3));
    let menu = grants_item(&found(vec![scope.clone(), rule]));
    assert_eq!(
        shown(std::slice::from_ref(&menu)),
        [("Session grants", false, true)]
    );
    assert_eq!(
        shown(&menu.submenu),
        [
            ("Secrets Broker: mysql-gc:prod (Production)", false, true),
            ("Network: example.org port 443 tcp", false, true),
            ("Revoke all", false, true),
        ]
    );
    let revoke = |revokes, done: &str| CapabilityAction::Revoke {
        session_id: "s1".into(),
        revokes,
        done: done.into(),
    };
    let revoke_scope = revoke(
        vec![Revoke::Scope("mysql-gc:prod".into())],
        "Revoked Secrets Broker: mysql-gc:prod (Production)",
    );
    assert_eq!(menu.submenu[0].action, Some(revoke_scope));
    let revoke_rule = revoke(
        vec![Revoke::Rule(3)],
        "Revoked Network: example.org port 443 tcp",
    );
    assert_eq!(menu.submenu[1].action, Some(revoke_rule));
    let all = revoke(
        vec![Revoke::All(Source::Broker), Revoke::All(Source::Network)],
        "Revoked the session grants of s1 name",
    );
    assert_eq!(menu.submenu[2].action, Some(all));
    let single = grants_item(&found(vec![scope]));
    assert_eq!(
        shown(&single.submenu),
        [("Secrets Broker: mysql-gc:prod (Production)", false, true)]
    );
}

#[test]
fn session_grants_without_grants_are_disabled_with_the_reason() {
    let dir = tempfile::tempdir().unwrap();
    let hosts = machines();
    let label = |lookups: &Lookups| items(&hosts, row(0, "s1"), dir.path(), lookups)[8].clone();
    let disabled = |text: &str| (text.to_owned(), false, Vec::new());
    let state = |item: CapabilityItem| (item.label, item.action.is_some(), item.submenu);
    assert_eq!(
        state(label(&Lookups::default())),
        disabled("Session grants (checking…)")
    );
    assert_eq!(
        state(label(&found(vec![]))),
        disabled("Session grants (none)")
    );
    for (answered, expected) in [
        (
            Source::Network,
            "Session grants (Secrets Broker unavailable)",
        ),
        (Source::Broker, "Session grants (appfw unavailable)"),
    ] {
        let partial = Lookups {
            grants: Some(Ok(SessionGrants {
                grants: vec![],
                sources: vec![answered],
            })),
            ..Lookups::default()
        };
        assert_eq!(state(label(&partial)), disabled(expected));
    }
    let absent = Lookups {
        grants: Some(Ok(SessionGrants::default())),
        ..Lookups::default()
    };
    assert_eq!(
        state(label(&absent)),
        disabled("Session grants (not available)")
    );
    let refused = Lookups {
        grants: Some(Err("Session metadata not found (not_found)".into())),
        ..Lookups::default()
    };
    assert_eq!(
        state(label(&refused)),
        disabled("Session grants (Session metadata not found (not_found))")
    );
}

/// A click sends these local Pi server commands: the frames the fake local
/// server in `remote_grants`, `computer_use` and `session_grants` answers.
#[test]
fn each_capability_click_sends_its_local_server_command() {
    let dir = tempfile::tempdir().unwrap();
    settings(dir.path(), true);
    let hosts = machines();
    let remote = Lookups {
        remote: Some(Ok(Change::Grant)),
        ..Lookups::default()
    };
    let clicks = |host, id, lookups: &Lookups| {
        let items = items(&hosts, row(host, id), dir.path(), lookups);
        let submenu = items.iter().flat_map(|item| item.submenu.clone());
        let all: Vec<_> = items.iter().cloned().chain(submenu).collect();
        all.into_iter()
            .filter_map(|item| Some((item.label, item.action?.frames())))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        clicks(1, "s1", &remote),
        [(
            "Tools and sub-agents on aso".to_owned(),
            vec![
                json!({"id":"1", "type":"grant_remote_execution", "hostId":"agent-server", "sessionId":"s1"})
            ]
        )]
    );
    let scope = grant(
        "Secrets Broker: mysql-gc:prod",
        Revoke::Scope("mysql-gc:prod".into()),
    );
    let rule = grant("Network: example.org port 443 tcp", Revoke::Rule(3));
    let authsudo = |action: &str| {
        json!({"id": "8", "type": "session_grants", "source": "authsudo",
            "action": action, "sessionId": "s2"})
    };
    let revoke = |source: &str, selector: Option<(&str, serde_json::Value)>| {
        let mut frame = json!({"id":"6", "type":"session_grants", "sessionId":"s2",
            "action":"revoke", "source":source});
        if let Some((key, value)) = selector {
            frame[key] = value;
        }
        frame
    };
    let mut with_grants = found(vec![scope, rule]);
    with_grants.authsudo = Some(Ok(Some(false)));
    assert_eq!(
        clicks(0, "s2", &with_grants),
        [
            (
                "Computer use".to_owned(),
                vec![
                    json!({"id":"4", "type":"set_computer_use", "sessionId":"s2", "enabled":false})
                ]
            ),
            (
                "Local network".to_owned(),
                vec![
                    json!({"id":"9", "type":"set_local_network", "sessionId":"s2", "enabled":true})
                ]
            ),
            (
                "Browser use".to_owned(),
                vec![
                    json!({"id":"10", "type":"set_browser_use", "sessionId":"s2", "enabled":true})
                ]
            ),
            (
                "WARP access".to_owned(),
                vec![
                    json!({"id":"11", "type":"set_warp_access", "sessionId":"s2", "enabled":true})
                ]
            ),
            (
                "Pi server control".to_owned(),
                vec![
                    json!({"id":"12", "type":"set_server_control", "sessionId":"s2", "enabled":true})
                ]
            ),
            ("authsudo".to_owned(), vec![authsudo("grant")]),
            (
                "Secrets Broker: mysql-gc:prod".to_owned(),
                vec![revoke("broker", Some(("scope", json!("mysql-gc:prod"))))]
            ),
            (
                "Network: example.org port 443 tcp".to_owned(),
                vec![revoke("network", Some(("ruleId", json!(3))))]
            ),
            (
                "Revoke all".to_owned(),
                vec![revoke("broker", None), revoke("network", None)]
            ),
        ]
    );
    with_grants.authsudo = Some(Ok(Some(true)));
    let actions = clicks(0, "s2", &with_grants);
    assert_eq!(
        actions[5],
        ("authsudo".to_owned(), vec![authsudo("revoke")])
    );
    assert_eq!(
        actions.last().unwrap().1,
        [revoke("broker", None), revoke("network", None)]
    );
}
