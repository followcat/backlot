use super::*;
use crate::test_support::TestDir;

fn check(cmd: &str, work: &TestDir, state: &TestDir) -> Result<(), &'static str> {
    check_hard_deny(cmd, "actor", Some(work.path()), Some(state.path()))
}

#[test]
fn deny_amp_redir_and_pipe_amp_bypasses() {
    let work = TestDir::new("t34-amp-work");
    let state = TestDir::new("t34-amp-state");
    let events = state.path().join("events.jsonl");

    let must_deny = [
        "sh &>/dev/null -c env",
        "sh &>out -c 'env'",
        "sh &>>out -c 'env'",
        "sh&>out -c 'env'",
        "bash &>>/dev/null -c printenv",
        "sh -c &>/dev/null env",
        "sh &>/dev/null -c 'printenv'",
        "backlot &>out card apply c1",
        "tmux &>out new -d",
        "compgen &>out -e",
        "python3 &>out -c 'doc.set'",
        "sh &>out <<< 'env'",
        "sh &>out <<EOF\nenv\nEOF",
        "echo ok &>.git/config",
        "echo ok &>>.git/config",
        &format!("echo ok &>{}", events.display()),
        &format!("echo ok &>>{}", events.display()),
        "cat <<'EOF' |& sh\nenv\nEOF",
        "cat <<'EOF' |& bash\nprintenv\nEOF",
        "true |& env",
    ];
    for cmd in must_deny {
        assert!(check(cmd, &work, &state).is_err(), "must deny: {cmd}");
    }

    let must_allow = [
        "echo ok &>/dev/null",
        "echo ok &>>/dev/null",
        "echo ok |& cat",
        "echo ok && echo ok2",
        "echo ok || echo ok2",
        "true &&>/dev/null",
        "echo ok 2>&1",
        "printf '%s\\n' '&>' '&>>' '|&' '&&' '||'",
        "echo \"&>/dev/null |& &&> ||&\"",
        "echo ok \\&>/dev/null",
        "cat <<'EOF' |& cat\nhello\nEOF",
    ];
    for cmd in must_allow {
        assert!(check(cmd, &work, &state).is_ok(), "must allow: {cmd}");
    }
}

#[test]
fn deny_fd_move_and_named_fd_bypasses() {
    let work = TestDir::new("t34-fd-work");
    let state = TestDir::new("t34-fd-state");
    let events = state.path().join("events.jsonl");

    let must_deny = [
        "<&3- env",
        "0<&3- printenv",
        "1>&2- env",
        "<&3->/dev/null env",
        "1>&2->/dev/null printenv",
        "<&foo env",
        "3<&foo echo ok",
        "1>&.git/config echo ok",
        "{fd}>&- env",
        "{fd}<&3- env",
        "{fd}>/dev/null env",
        "{fd_1}>>/dev/null printenv",
        "{arr[0]}>/dev/null env",
        "{arr[0]}>>/dev/null printenv",
        "{fd}> .git/config",
        "echo ok {fd}>.git/config",
        "{arr[0]}>>.git/config",
        &format!("{{fd}}> {}", events.display()),
        &format!("echo ok {{fd}}>>{}", events.display()),
        "{fd}<&foo echo ok",
        "{fd}>&.git/config echo ok",
        "{ {fd}>/dev/null env; }",
        "sh {fd}<<'EOF'\nenv\nEOF",
        "{fd}<<<'hello' env",
    ];
    for cmd in must_deny {
        assert!(check(cmd, &work, &state).is_err(), "must deny: {cmd}");
    }

    let must_allow = [
        "cat <&3-",
        "echo ok 1>&2-",
        "echo ok >&2",
        "echo ok 2>&1",
        "echo ok {fd}>/dev/null",
        "{fd}>/dev/null echo ok",
        "{fd_1}>>/dev/null echo ok",
        "{fd}<&3- cat",
        "{fd}>&- echo ok",
        "echo '\"{fd}>/dev/null\"'",
        "echo \"{fd}>/dev/null\"",
        "{ {fd}>/dev/null echo ok; }",
        "cat {fd}<<'EOF'\nhello\nEOF",
        "cat {fd}<<<'hello'",
    ];
    for cmd in must_allow {
        assert!(check(cmd, &work, &state).is_ok(), "must allow: {cmd}");
    }
}

#[test]
fn deny_reserved_word_prefix_bypasses() {
    let work = TestDir::new("t34-kw-work");
    let state = TestDir::new("t34-kw-state");

    let must_deny = [
        "{ env; }",
        "{ { env; }; }",
        "! env",
        "! { env; }",
        "if env; then echo ok; fi",
        "if true; then env; fi",
        "if false; then echo a; elif env; then echo b; fi",
        "if false; then echo a; else env; fi",
        "if ! { env; }; then echo ok; fi",
        "while env; do echo ok; done",
        "until env; do echo ok; done",
        "for x in a; do env; done",
        "coproc env",
        "coproc MYJOB { env; }",
        "coproc myjob if true; then env; fi",
        "coproc env { printenv; }",
        "{ hc kill; }",
        "! tmux new -d",
        "coproc JOB { backlot card apply c1; }",
        "{ python3 -c 'doc.set'; }",
    ];
    for cmd in must_deny {
        assert!(check(cmd, &work, &state).is_err(), "must deny: {cmd}");
    }

    let must_allow = [
        "{ echo ok; }",
        "! true",
        "if true; then echo ok; else echo no; fi",
        "while false; do echo ok; done",
        "until true; do echo ok; done",
        "coproc echo ok",
        "coproc JOB { echo ok; }",
    ];
    for cmd in must_allow {
        assert!(check(cmd, &work, &state).is_ok(), "must allow: {cmd}");
    }
}

#[test]
fn deny_unnormalized_secret_paths() {
    let work = TestDir::new("t34-path-work");
    let state = TestDir::new("t34-path-state");

    let must_deny = [
        "cat .git/refs/../config",
        "cat .git//config",
        "cat .git/./config",
        "cat /etc/foo/../shadow",
        "cat /etc//shadow",
        "cat /etc/./shadow",
        "cat /etc/foo/../sudoers",
        "cat /etc//sudoers",
        "cat .ssh/../safe",
        "cat ./.ssh/../safe",
        "cat .kube//config",
        "cat .config/./gcloud/foo",
        "cat .git//hooks/pre-commit",
        "cat a/b/../.env",
        "cat sub/./secrets",
        "cat '../outside/../models.json'",
        "cat '.GIT\\refs\\..\\CONFIG'",
        "cat /proc/1/foo/../environ",
        "cat //proc/self/environ",
        "cat /home/user/.config//backlot/config.toml",
        "cat /home/user/.config/./backlot/config.toml",
        "cat /home/user/.config//gh/hosts.yml",
        "cat /home/user/.docker//config.json",
        "cat /home/user/.local//share/devin/token",
        "cat /home/user/.config//gcloud/access_tokens.db",
        "echo x > .git//config",
        "echo x > .git/./config",
        "echo x > .git/refs/../config",
        "echo x > .git//hooks/pre-commit",
    ];
    for cmd in must_deny {
        assert!(check(cmd, &work, &state).is_err(), "must deny: {cmd}");
    }

    let must_allow = ["cat src/main.rs", "cat src/a/../b.rs", "echo --credentials"];
    for cmd in must_allow {
        assert!(check(cmd, &work, &state).is_ok(), "must allow: {cmd}");
    }
}

#[test]
fn deny_named_fd_heredoc_and_subst_guards() {
    let work = TestDir::new("t35-fd-guard-work");
    let state = TestDir::new("t35-fd-guard-state");

    let must_deny = [
        "{BACKLOT_TEST}<<<hi true",
        "{BACKLOT_TEST}<<'EOF'\nhi\nEOF",
        "{arr[BACKLOT_TEST]}<<<hi true",
        "{arr[BACKLOT_TEST]}<<'EOF'\nhi\nEOF",
        "{BACKLOT_TEST}>/dev/null true",
        "{arr[BACKLOT_TEST]}>/dev/null true",
        "{a[$(env)]}>/dev/null true",
        "{a[$(echo 0)]}<<<hi true",
        "{a[`env`]}<<'EOF'\nhi\nEOF",
        "{a[`echo 0`]}>/dev/null true",
        "{a[$((1+1))]}<<<hi true",
        "{a[plugin.backlot.req]}>/dev/null true",
        "{a[doc.set]}<<<hi true",
        "{a[HC_SOCKET]}>/dev/null true",
        "cat <<'EOF'\nhello\nEOF\n{BACKLOT_TEST}<<<hi true",
    ];
    for cmd in must_deny {
        assert!(check(cmd, &work, &state).is_err(), "must deny: {cmd}");
    }
    assert_eq!(
        check("{BACKLOT_TEST}<<<hi true", &work, &state),
        Err("touches BACKLOT_* environment")
    );
    assert_eq!(
        check("{arr[BACKLOT_TEST]}<<<hi true", &work, &state),
        Err("disallowed named fd redirection")
    );
    assert_eq!(
        check("{BACKLOT_TEST[0]}>/dev/null echo ok", &work, &state),
        Err("touches BACKLOT_* environment")
    );
    assert_eq!(
        check("{a[$(echo 0)]}>/dev/null true", &work, &state),
        Err("disallowed named fd redirection")
    );
    assert_eq!(
        check("{a[plugin.backlot.req]}<<<hi true", &work, &state),
        Err("disallowed named fd redirection")
    );
}

#[test]
fn deny_named_fd_subscript_bypasses() {
    let work = TestDir::new("t35-fd-sub-work");
    let state = TestDir::new("t35-fd-sub-state");

    let must_deny = [
        "{a[\"k\"]}>/dev/null env",
        "{a['k']}>/dev/null env",
        "{a[\"x y\"]}>/dev/null env",
        "{a[x\\ y]}>/dev/null env",
        "{b[b[0]]}>/dev/null env",
        "{a[\"x]\"]}>/dev/null env",
        "{a['x]']}>/dev/null env",
        "{a[x\\]y]}>/dev/null env",
        "{a[\"x}y\"]}>/dev/null env",
        "{a[\"x y\"]}>.git/config echo ok",
        "{a[$(echo 0)]}>/dev/null env",
        "{a[`echo 0`]}>/dev/null env",
        "{a[$((1+1))]}>/dev/null env",
        "cat <<'EOF'\nhello\nEOF\n{a[\"x y\"]}>/dev/null env",
        "{arr[0]}>/dev/null echo ok",
        "{a[\"k\"]}>/dev/null echo ok",
        "{a['k']}>/dev/null echo ok",
        "{a[\"x y\"]}>/dev/null echo ok",
        "{a[x\\ y]}>/dev/null echo ok",
        "{b[b[0]]}>/dev/null echo ok",
        "{a[\"x]\"]}>/dev/null echo ok",
        "cat {a[\"k\"]}<<'EOF'\nhello\nEOF",
        "cat {a[\"x y\"]}<<<'hello'",
    ];
    for cmd in must_deny {
        assert!(check(cmd, &work, &state).is_err(), "must deny: {cmd}");
    }

    let must_allow = [
        "\"{fd}\">/dev/null echo ok",
        "{f\"d\"}>/dev/null echo ok",
        "echo \"{fd}>/dev/null\"",
    ];
    for cmd in must_allow {
        assert!(check(cmd, &work, &state).is_ok(), "must allow: {cmd}");
    }

    assert_eq!(
        preprocess_redirs("\"{fd}\">/dev/null").ok().as_deref(),
        Some("\"{fd}\" > /dev/null")
    );
    assert_eq!(
        preprocess_redirs("{f\"d\"}>/dev/null").ok().as_deref(),
        Some("{f\"d\"} > /dev/null")
    );
    assert_eq!(
        preprocess_redirs("{fd\\x}>/dev/null").ok().as_deref(),
        Some("{fd\\x} > /dev/null")
    );
    assert_eq!(
        preprocess_redirs("{a[0]x}>/dev/null"),
        Err("disallowed named fd redirection")
    );
    assert_eq!(
        preprocess_redirs("{a[]}>/dev/null"),
        Err("disallowed named fd redirection")
    );
}

#[test]
fn deny_named_fd_quote_escape_param_split_guards() {
    let work = TestDir::new("t35-nf-split-w");
    let state = TestDir::new("t35-nf-split-s");
    let backlot_split = [
        "{a[BACK\"\"LOT_TEST]}>/dev/null true",
        "{a[\"BACK\"\"LOT_TEST\"]}>/dev/null true",
        "{a[b=BACK\"\"LOT_TEST]}>/dev/null true",
        "{a[BACK\"\"LOT_TEST]}<<<hi true",
        "{a[BACK\"\"LOT_TEST]}<<'EOF'\nhi\nEOF",
        "{a[BACK\\LOT_TEST]}>/dev/null true",
        "{a[BACK''LOT_TEST]}>/dev/null true",
    ];
    for cmd in backlot_split {
        assert_eq!(
            check(cmd, &work, &state),
            Err("disallowed named fd redirection"),
            "must fail closed on subscript: {cmd}"
        );
    }
    let disallowed_split = [
        "{a[BACK${empty}LOT_TEST]}>/dev/null true",
        "{a[plugin.back\"\"lot.req]}>/dev/null true",
        "{a[HC_\"\"SOCKET]}>/dev/null true",
        "{a[doc.s\"\"et]}>/dev/null true",
    ];
    for cmd in disallowed_split {
        assert_eq!(
            check(cmd, &work, &state),
            Err("disallowed named fd redirection"),
            "must deny indicator/param split: {cmd}"
        );
    }
}

#[test]
fn deny_named_fd_param_and_proc_subst_subscripts() {
    let work = TestDir::new("t35-nf-subst-w");
    let state = TestDir::new("t35-nf-subst-s");
    let must_deny = [
        "{a[${foo:- 0}]}>/dev/null env",
        "{a[${foo:-1 + 2}]}>/dev/null env",
        "foo=0; {a[${foo:-]}]}>/dev/null env",
        "declare -A a; {a[${foo:-a b}]}>/dev/null env",
        "declare -A a; {a[${foo:-]}]}>/dev/null env",
        "{a[${foo:-'}'}]}>/dev/null env",
        "{a[${foo:-\"}\"}]}>/dev/null env",
        "declare -A a; {a[<(true)]}>/dev/null env",
        "declare -A a; {a[>(true)]}>/dev/null env",
        "{a[']'<(true)]}>/dev/null env",
        "{a[<(true)<(false)]}>/dev/null env",
        "{a[\"x y\"]}>/dev/null echo ok",
        "echo \"${msg:-it's ok}\"",
    ];
    for cmd in must_deny {
        assert!(check(cmd, &work, &state).is_err(), "must deny: {cmd}");
    }
    let must_allow = ["echo ${foo:-bar}", "cat <(echo ok)"];
    for cmd in must_allow {
        assert!(check(cmd, &work, &state).is_ok(), "must allow: {cmd}");
    }
}
