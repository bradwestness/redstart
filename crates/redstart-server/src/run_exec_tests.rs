use super::*;
use crate::agent::OutboundFrame;
use crate::agent_auto_close::AutoCloseCoordinator;
use crate::agent_interactive::{AgentInteractiveTracker, CreatedSessionEvent};
use crate::agent_load_tracker::{
    ClientLoadTracker, is_internal_host_rpc_frame, is_reserved_internal_rpc_id_str,
    reject_reserved_client_rpc_id, validate_client_rpc_metadata,
};

#[test]
fn run_exec_rpc_prefix_is_reserved_filtered_and_isolated_for_bg_auto_close() {
    let prefix = run_exec_rpc_prefix("run-abc", 7);
    assert_eq!(prefix, "rs-run-run-abc-7");

    let mut client_tracker = ClientLoadTracker::default();
    for suffix in ["init", "load", "new", "prompt"] {
        let rpc_id = format!("{prefix}-{suffix}");
        assert!(
            is_reserved_internal_rpc_id_str(&rpc_id),
            "{rpc_id} must be recognized as a reserved host-internal RPC ID"
        );

        let inbound_spoof =
            format!(r#"{{"jsonrpc":"2.0","id":"{rpc_id}","method":"session/list","params":{{}}}}"#);
        assert!(reject_reserved_client_rpc_id(&inbound_spoof).is_some());
        assert!(validate_client_rpc_metadata(&inbound_spoof).is_some());

        let outbound_resp = format!(r#"{{"jsonrpc":"2.0","id":"{rpc_id}","result":{{}}}}"#);
        assert!(is_internal_host_rpc_frame(&outbound_resp));
        let frame = OutboundFrame {
            seq: None,
            line: outbound_resp,
            finished_session_id: None,
            is_loading: false,
            loading_session_id: None,
        };
        assert!(
            client_tracker.transform_outbound(&frame).is_none(),
            "internal response for {rpc_id} must not leak to WebSocket clients"
        );
    }

    // Verify session/new under run_exec prefix emits InternalBg and pins via bg_pins without
    // hijacking the interactive user's active session keep.
    let new_id = format!("{prefix}-new");
    let interactive = AgentInteractiveTracker::default();
    let auto_close = AutoCloseCoordinator::default();
    let user_open = auto_close.begin_session_open(None, "s-user-active");
    drop(auto_close.finish_session_open(user_open, true, true, None));
    let mut bg_guard = auto_close.begin_bg_session_create(None, &new_id);

    interactive.observe_stdin_line(&format!(
        r#"{{"jsonrpc":"2.0","id":"{new_id}","method":"session/new","params":{{}}}}"#
    ));
    let created = interactive.observe_stdout_line_with(
        &format!(r#"{{"jsonrpc":"2.0","id":"{new_id}","result":{{"sessionId":"s-bg-run"}}}}"#),
        false,
        |ev| match ev {
            CreatedSessionEvent::InternalBg { req_id, session_id } => {
                assert!(auto_close.pin_bg_created_if_waiting(req_id, session_id));
            }
            CreatedSessionEvent::User(sid) => {
                panic!("run_exec session/new must not emit User({sid})");
            }
        },
    );
    assert_eq!(
        created,
        Some(CreatedSessionEvent::InternalBg {
            req_id: new_id,
            session_id: "s-bg-run".to_owned(),
        })
    );
    assert!(auto_close.is_protected("s-user-active"));
    assert!(auto_close.is_protected("s-bg-run"));
    let (keep, _, _) = auto_close.snapshot_for_pass().expect("snapshot");
    assert_eq!(keep, "s-user-active");

    bg_guard.mark_reserved();
    drop(bg_guard);
}
