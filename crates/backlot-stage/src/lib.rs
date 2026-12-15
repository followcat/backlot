//! `backlot-stage`: the studio layer's durable side — the state
//! directory, the append-only ledger store, the `backlot` studio
//! commands and the stage process that schedules role terminals.

mod accounts;
mod accounts_store;
mod accounts_summary;
mod act;
mod actor_orientation;
pub mod args;
mod args_card;
mod args_decide;
mod args_design;
mod args_hwood;
mod args_skill;
mod args_source;
mod args_studio;
mod args_studio_check;
mod args_task;
mod args_usage;
mod artifact;
mod ask_answer;
pub(crate) mod catalog_doc;
mod check_cmd;
mod check_env;
mod check_output;
mod check_subset;
mod checkrun;
mod checks;
mod checks_preflight;
mod checkwork;
pub mod cli;
mod cli_run;
pub mod commands;
pub mod config;
mod config_prices;
#[cfg(test)]
mod config_prices_tests;
#[cfg(test)]
mod context_rotate_tests;
mod confirm;
mod connerr;
mod daemon;
mod decision_doc;
mod delete;
mod delete_ops;
mod delete_render;
mod deliver;
mod design_capture;
mod design_doc;
mod design_notices;
mod design_watch;
mod digest;
mod discover;
mod doc;
pub mod doc_client;
pub(crate) mod doc_dedupe;
mod doc_dispatch;
mod doc_dispatch_read;
mod doc_dispatch_studio;
pub(crate) mod doc_req;
mod draft;
mod driver;
mod evidence;
mod exchange_read;
mod exec_bridge;
mod follow_up_spawn;
mod fsutil;
mod gitcmd;
mod guard;
mod guard_git;
mod guard_git_env;
mod guard_git_parse;
mod guard_git_probe;
mod guard_git_push;
mod guard_git_push_opts;
mod guard_machine;
mod guard_prep;
mod guard_probes;
mod guard_remote;
mod guard_remote_parse;
mod guard_rules;
mod guard_shell;
mod guard_shell_lex;
mod guard_snapshot_sync;
mod guard_synth;
mod guard_tmux;
mod guide;
mod handoff;
mod handoff_commit;
mod handoff_pkg;
mod handoff_run;
mod handoff_term;
mod handoff_verify;
mod hcard;
mod hcard_cast;
mod hcard_new;
mod hcard_outward;
mod hcard_outward_bind;
mod hcard_outward_cwd;
mod hcard_outward_env;
mod hcard_outward_exec;
mod hcard_outward_gh;
mod hcard_outward_git;
mod hcard_outward_merge;
mod hcard_outward_url;
mod hcard_remote;
mod hcard_snapshot;
mod hcoach;
mod hcoach_cmd;
mod hdeliver;
mod hdeliver_fmt;
mod hfinished;
mod hlife;
mod hnotice;
mod hnotice_stale;
pub mod hook;
mod hook_cwd;
mod hook_pi;
// Wave 1 helpers read by unit tests now and wired into hooks in Wave 2.
#[cfg_attr(not(test), allow(dead_code))]
mod hook_pi_deny;
#[cfg_attr(not(test), allow(dead_code))]
mod hook_pi_deny_cmds;
#[cfg_attr(not(test), allow(dead_code))]
mod hook_pi_deny_heredocs;
#[cfg_attr(not(test), allow(dead_code))]
mod hook_pi_deny_paths;
#[cfg_attr(not(test), allow(dead_code))]
mod hook_pi_deny_redirs;
mod house_rule;
mod hrender;
mod hrender_accounts;
mod hsetup;
mod hstage;
mod hswitch_verbs;
mod hwatch;
mod hwcli;
mod hwood;
mod hwood_answers;
mod hwood_base;
mod hwood_read;
mod hwood_show;
mod launch_telemetry;
mod lease_doc;
mod limits;
pub mod link;
mod live;
mod liveness;
mod liveness_diff;
mod liveness_probe;
mod liveness_progress;
#[cfg(test)]
mod liveness_progress_tests;
mod liveness_work;
mod machine_backlot;
mod machine_install;
mod machine_line;
mod member_add_ops;
mod member_convert_guard;
mod member_convert_ops;
mod member_convert_preflight;
mod members;
mod members_ops;
mod metrics_cli;
mod metrics_digest_render;
mod metrics_economy_render;
mod metrics_render;
mod metrics_tokens_render;
mod migrate;
mod msg_show;
mod msg_show_fmt;
mod notices;
mod nudge;
mod paths;
#[cfg(test)]
mod paths_tests;
#[cfg(test)]
mod perf_tests;
mod permission;
mod permit;
mod permit_auto;
mod permit_cmd;
#[cfg(test)]
mod permit_log_tests;
pub mod permit_rules;
mod person_only;
mod playbook;
mod proc_guard;
#[cfg(test)]
mod proc_guard_cli_tests;
#[cfg(test)]
#[cfg(target_os = "linux")]
mod proc_guard_detach_tests;
#[cfg(test)]
mod proc_guard_tests;
mod producer_inbox;
mod protected_guard;
mod prompts;
mod prune;
mod prune_paths;
mod prune_render;
mod prune_report;
mod question;
mod queue_status;
mod range;
mod ratelimit;
mod readonly_args;
mod readonly_args_backlot;
pub(crate) mod readonly_cd_semi;
pub(crate) mod readonly_cmd;
mod readonly_fileargs;
mod readonly_flags;
mod readonly_flags_ext;
mod readonly_flags_specs;
mod readonly_git;
mod readonly_git_flags;
mod readonly_hook;
mod readonly_path;
mod readonly_scan;
mod readonly_short_flags;
mod readonly_tar;
mod reasons;
pub mod reconcile;
mod refusal_help;
mod relabel;
mod remote_git;
pub mod render;
mod render_compact;
mod repo_note;
mod repo_note_members;
mod repos;
mod restore;
mod review_delta;
mod role_client;
mod role_consume;
mod role_dispatch;
mod role_docs;
mod role_exec;
mod role_map;
mod route;
mod runners;
mod sample;
mod scorecard_cli;
mod sendfail;
mod server_adopt;
mod server_adopt_fs;
pub mod server_lock;
mod server_mode;
mod server_service;
mod service;
mod shell_cli;
mod shutdown_signal;
pub mod signals;
mod signin;
pub mod skill;
mod skill_agents;
mod skill_status;
mod stage;
mod stage_accounts;
mod stagelog;
mod stale;
mod stall;
mod status_json;
mod stdin_stage;
pub mod store;
mod studio_cast;
mod studio_check;
#[cfg(test)]
mod studio_convert_push_tests;
#[cfg(test)]
mod studio_convert_refusal_tests;
#[cfg(test)]
mod studio_convert_rollback_tests;
#[cfg(test)]
mod studio_convert_testkit;
#[cfg(test)]
mod studio_convert_tests;
mod studio_fmt;
mod studio_list;
mod studio_member;
#[cfg(test)]
mod studio_member_task_tests;
#[cfg(test)]
mod studio_member_tests;
mod studio_mirror;
mod sub_thread;
mod supervise;
mod supervisor_dispute;
mod supervisor_review;
mod supervisor_review_outcome;
mod tell_guard;
mod transcript;
mod transcript_ext;
mod transcript_runners;
mod trouble;
mod trouble_body;
mod usage_agy;
mod usage_capture;
mod usage_devin_db;
mod usage_pi;
mod usage_readers;
mod usage_runner_readers;
mod verbs;
mod verbs_card_show;
mod verbs_decide;
mod verbs_design;
mod verbs_fmt;
mod verbs_hwood;
mod verdict_findings;
mod verdict_horizon;
mod verdict_notice;
pub mod version;
mod wake_digest;
mod watch;
mod watchdog;
mod wizard;
mod wizard_cast;
mod wizard_paths;
mod wizard_picker;
mod workareas;

#[cfg(test)]
mod act_tests;
#[cfg(test)]
mod actor_orientation_tests;
#[cfg(test)]
mod ask_answer_guards_tests;
#[cfg(test)]
mod ask_answer_tests;
#[cfg(test)]
mod ask_tests;
#[cfg(test)]
mod audit_worktree_tests;
#[cfg(test)]
mod budget_cmd_tests;
#[cfg(test)]
mod cards_hardening_steps_tests;
#[cfg(test)]
mod cards_hardening_tests;
#[cfg(test)]
mod cast_card_tests;
#[cfg(test)]
mod cast_effect_tests;
#[cfg(test)]
mod catalog_cache_tests;
#[cfg(test)]
mod check_cmd_env_tests;
#[cfg(test)]
mod check_cmd_tests;
#[cfg(test)]
mod check_env_tests;
#[cfg(test)]
mod check_output_tests;
#[cfg(test)]
mod checkrun_tests;
#[cfg(test)]
mod checks_tests;
#[cfg(test)]
mod checkwork_tests;
#[cfg(test)]
mod cli_list_tests;
#[cfg(test)]
mod cli_mode_tests;
#[cfg(test)]
mod cli_session_tests;
#[cfg(test)]
mod cli_state_tests;
#[cfg(test)]
mod cli_suggest_tests;
#[cfg(test)]
mod cli_testkit;
#[cfg(test)]
mod cli_tests;
#[cfg(test)]
mod closed_actor_mail_tests;
#[cfg(test)]
mod daemon_lease_tests;
#[cfg(test)]
mod daemon_tests;
#[cfg(test)]
mod decide_tests;
#[cfg(test)]
mod delete_tests;
#[cfg(test)]
mod deliver_coalesce_tests;
#[cfg(test)]
mod deliver_refuse_tests;
#[cfg(test)]
mod deliver_tests;
#[cfg(test)]
mod dep_cmd_tests;
#[cfg(test)]
mod design_capture_gate_tests;
#[cfg(test)]
mod design_capture_hook_tests;
#[cfg(test)]
mod design_capture_tests;
#[cfg(test)]
#[cfg(test)]
mod design_cli_tests;
#[cfg(test)]
mod design_doc_tests;
#[cfg(test)]
#[cfg(test)]
mod design_gate_nudge_tests;
#[cfg(test)]
mod design_gate_stage_tests;
#[cfg(test)]
mod design_remote_tests;
#[cfg(test)]
mod digest_tests;
#[cfg(test)]
mod discover_tests;
#[cfg(test)]
mod doc_req_cap_tests;
#[cfg(test)]
mod doc_req_card_tests;
#[cfg(test)]
mod doc_req_cast_tests;
#[cfg(test)]
mod doc_req_fake_core;
#[cfg(test)]
mod doc_req_skill_tests;
#[cfg(test)]
mod doc_req_studio_json_tests;
#[cfg(test)]
mod doc_req_studio_seed;
#[cfg(test)]
mod doc_req_studio_tests;
#[cfg(test)]
mod doc_req_tests;
#[cfg(test)]
mod doc_req_verbs_seed;
#[cfg(test)]
mod doc_req_verbs_tests;
#[cfg(test)]
mod docs_tests;
#[cfg(test)]
mod draft_dry_run_tests;
#[cfg(test)]
mod draft_tests;
#[cfg(test)]
mod driver_record_tests;
#[cfg(test)]
mod exchange_read_tests;
#[cfg(test)]
mod expect_checks_tests;
#[cfg(test)]
mod facts_tests;
#[cfg(test)]
mod field_notes_1127_tests;
#[cfg(test)]
mod field_notes_1203_tests;
#[cfg(test)]
mod finish_guard_tests;
#[cfg(test)]
mod finish_sweep_tests;
#[cfg(test)]
mod follow_up_spawn_tests;
#[cfg(test)]
mod fsutil_tests;
#[cfg(test)]
mod gitcmd_tests;
#[cfg(test)]
mod guard_dev_tests;
#[cfg(test)]
mod guard_git_review1_tests;
#[cfg(test)]
mod guard_git_tests;
#[cfg(test)]
mod guard_init_target_tests;
#[cfg(test)]
mod guard_line_tests;
#[cfg(test)]
mod guard_remote_git_tests;
#[cfg(test)]
mod guard_remote_tests;
#[cfg(test)]
mod guard_tests;
#[cfg(test)]
mod guard_tmux_expansion_tests;
#[cfg(test)]
mod guard_tmux_probe_tests;
#[cfg(test)]
mod guard_tmux_shell_bypass_tests;
#[cfg(test)]
mod guard_tmux_tests;
#[cfg(test)]
mod guide_tests;
#[cfg(test)]
mod machine_backlot_tests;
#[cfg(test)]
mod machine_env_file_tests;
#[cfg(test)]
mod machine_files_tests;
#[cfg(test)]
mod machine_git_tests;
#[cfg(test)]
mod machine_guards_tests;
#[cfg(test)]
mod machine_line_down_tests;
#[cfg(test)]
mod machine_outward_tests;
#[cfg(test)]
mod machine_tests;
#[cfg(test)]
mod role_cli_shim_tests;

#[cfg(test)]
mod hcard_tests;
#[cfg(test)]
mod hdeliver_extra_tests;
#[cfg(test)]
mod hdeliver_passive_tests;
#[cfg(test)]
mod hdeliver_tests;
#[cfg(test)]
mod hnotice_stale_tests;
#[cfg(test)]
mod hnotice_tests;
#[cfg(test)]
mod hook_agy_tests;
#[cfg(test)]
mod hook_cargo_tests;
#[cfg(test)]
mod hook_pi_deny_rework_tests;
#[cfg(test)]
mod hook_pi_deny_t39_tests;
#[cfg(test)]
mod hook_pi_deny_tests;
#[cfg(test)]
mod hook_pi_fixed_role_audit_tests;
#[cfg(test)]
mod hook_pi_fixed_role_d11_tests;
#[cfg(test)]
mod hook_pi_fixed_role_d7_tests;
#[cfg(test)]
mod hook_pi_fixed_role_d8_tests;
#[cfg(test)]
mod hook_pi_fixed_role_tests;
#[cfg(test)]
mod hook_pi_tests;
#[cfg(test)]
mod hook_tests;
#[cfg(test)]
mod house_rule_tests;
#[cfg(test)]
mod hsetup_tests;
#[cfg(test)]
mod hstage_tests;
#[cfg(test)]
mod hwatch_tests;
#[cfg(test)]
mod hwood_read_design_tests;
#[cfg(test)]
mod hwood_read_tests;
#[cfg(test)]
mod hwood_show_tests;
#[cfg(test)]
mod hwood_tests;
#[cfg(test)]
mod launch_telemetry_tests;
#[cfg(test)]
mod limits_cmd_tests;
#[cfg(test)]
mod live_tests;
#[cfg(test)]
mod liveness_probe_tests;
#[cfg(test)]
mod liveness_tests;
#[cfg(test)]
mod loop_cmd_tests;
#[cfg(test)]
mod metrics_cli_tests;
#[cfg(test)]
mod metrics_digest_cli_tests;
#[cfg(test)]
mod metrics_usage_cli_tests;
#[cfg(test)]
mod migrate_tests;
#[cfg(test)]
mod misreads_tests;
#[cfg(test)]
mod msg_show_extra_tests;
#[cfg(test)]
mod msg_show_tests;
#[cfg(test)]
mod notices_tests;
#[cfg(test)]
mod nudge_tests;
#[cfg(test)]
mod outward_cancel_tests;
#[cfg(test)]
mod outward_card_tests;
#[cfg(test)]
mod outward_exec_tests;
#[cfg(test)]
mod outward_workspace_tests;
#[cfg(test)]
mod permit_cmd_tests;
#[cfg(test)]
mod permit_path_tests;
#[cfg(test)]
mod permit_rules_tests;
#[cfg(test)]
mod permit_tests;
#[cfg(test)]
mod priority_cmd_tests;
#[cfg(test)]
mod producer_inbox_inflight_tests;
#[cfg(test)]
mod producer_inbox_tests;
#[cfg(test)]
mod progress_cmd_tests;
#[cfg(test)]
mod prompt_ask_cmd_tests;
#[cfg(test)]
mod prompt_fixtures;
#[cfg(test)]
mod prompts_delta_tests;
#[cfg(test)]
mod prompts_tests;
#[cfg(test)]
mod prune_cli_tests;
#[cfg(test)]
mod prune_tests;
#[cfg(test)]
mod range_cmd_tests;
#[cfg(test)]
mod range_tests;
#[cfg(test)]
mod readonly_audit_tests;
#[cfg(test)]
mod readonly_backlot_tests;
#[cfg(test)]
mod readonly_cd_semi_tests;
#[cfg(test)]
mod readonly_cmd_tests;
#[cfg(test)]
mod readonly_pi_matrix_tests;
#[cfg(test)]
mod readonly_t15_t16_tests;
#[cfg(test)]
mod readonly_t17_rework_tests;
#[cfg(test)]
mod readonly_t18_rework_tests;
#[cfg(test)]
mod readonly_t19_d3_tests;
#[cfg(test)]
mod readonly_t19_tests;
#[cfg(test)]
mod readonly_t22_tests;
#[cfg(test)]
mod recast_cmd_tests;
#[cfg(test)]
mod recast_standby_tests;
#[cfg(test)]
mod refusal_help_tests;
#[cfg(test)]
mod refused_noise_tests;
#[cfg(test)]
mod render_compact_tests;
#[cfg(test)]
mod render_tests;
#[cfg(test)]
mod reopen_cmd_tests;
#[cfg(test)]
mod repo_note_tests;
#[cfg(test)]
mod repos_tests;
#[cfg(test)]
mod restart_cmd_tests;
#[cfg(test)]
mod restore_tests;
#[cfg(test)]
mod resume_prompt_tests;
#[cfg(test)]
mod role_cmd_tests;
#[cfg(test)]
mod route_tests;
#[cfg(test)]
mod sample_tests;
#[cfg(test)]
mod scorecard_cli_tests;
#[cfg(test)]
mod studio_mirror_tests;

#[cfg(test)]
mod server_adopt_tests;

#[cfg(test)]
mod remote_test_core;

#[cfg(test)]
mod remote_card_tests;

#[cfg(test)]
mod remote_reads_tests;

#[cfg(test)]
mod role_docs_tests;

#[cfg(test)]
mod role_verbs_tests;

#[cfg(test)]
mod server_fake_core;

#[cfg(test)]
mod server_mode_tests;

#[cfg(test)]
mod server_service_tests;

#[cfg(test)]
mod shell_cli_tests;
#[cfg(test)]
mod signals_tests;
#[cfg(test)]
mod skill_stage_tests;
#[cfg(test)]
mod skill_tests;
#[cfg(test)]
mod stagelog_tests;
#[cfg(test)]
mod stale_coach_tests;
#[cfg(test)]
mod stale_tests;
#[cfg(test)]
mod stall_tests;
#[cfg(test)]
mod status_json_tests;
#[cfg(test)]
mod stdin_cast_tests;
#[cfg(test)]
mod store_tests;
#[cfg(test)]
mod studio_cast_tests;
#[cfg(test)]
mod studio_cast_tier_tests;
#[cfg(test)]
mod studio_kind_tests;
#[cfg(test)]
mod studio_members_card_delete_tests;
#[cfg(test)]
mod studio_members_tests;
#[cfg(test)]
mod supervisor_review_halt_tests;
#[cfg(test)]
mod supervisor_review_machine_tests;
#[cfg(test)]
mod supervisor_review_tests;
#[cfg(test)]
mod supervisor_tests;
#[cfg(test)]
mod tell_guard_tests;
#[cfg(test)]
mod trouble_routing_tests;
#[cfg(test)]
mod trouble_tests;
#[cfg(test)]
mod trust_tests;
#[cfg(test)]
mod writer_reconcile_tests;

#[cfg(test)]
mod halt_cli_tests;
#[cfg(test)]
mod handoff_extra_tests;
#[cfg(test)]
mod handoff_pkg_tests;
#[cfg(test)]
mod handoff_term_tests;
#[cfg(test)]
mod handoff_tests;
#[cfg(test)]
mod hcard_setup_tests;
#[cfg(test)]
mod hcoach_cmd_tests;
#[cfg(test)]
mod hcoach_deliver_tests;
#[cfg(test)]
mod hcoach_tests;
#[cfg(test)]
mod hswitch_cli_tests;
#[cfg(test)]
mod hwood_setup_tests;
#[cfg(test)]
mod studio_hold_tests;
#[cfg(test)]
mod studio_park_tests;
#[cfg(test)]
mod test_support;
#[cfg(test)]
mod text_src_tests;
#[cfg(test)]
mod transcript_tests;
#[cfg(test)]
mod unknown_stage_tests;
#[cfg(test)]
mod unknown_tests;
#[cfg(test)]
mod usage_agy_tests;
#[cfg(test)]
mod usage_close_tests;
#[cfg(test)]
mod usage_pi_tests;
#[cfg(test)]
mod usage_readers_tests;
#[cfg(test)]
mod usage_stage_tests;
#[cfg(test)]
mod usage_tests;
#[cfg(test)]
mod verdict_notice_tests;
#[cfg(test)]
mod wake_digest_tests;
#[cfg(test)]
mod watch_tests;
#[cfg(test)]
mod wizard_paths_tests;
#[cfg(test)]
mod wizard_tests;
#[cfg(test)]
mod workareas_tests;

pub mod remote_doc_cli;
#[cfg(test)]
mod remote_doc_cli_tests;
#[cfg(test)]
mod remote_doc_read_tests;
#[cfg(test)]
mod remote_doc_studio_tests;
mod remote_exec;
mod remote_read;
pub mod server_cfg;
#[cfg(test)]
mod server_cfg_tests;

pub use cli::{Env, Fail, maybe_run};
pub use commands::validate_cast_file;
pub use delete::DeleteReport;
pub use runners::detect;
