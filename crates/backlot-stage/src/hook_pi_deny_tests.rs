//! Tests for `hook_pi_deny` fail-closed denials, clean commands, and `[[checks]]`.

use std::fs;
use std::path::Path;

use crate::hook_pi_deny::{check_hard_deny, declared_check_allows};
use crate::test_support::TestDir;

#[test]
fn check_hard_deny_blocks_bypass_and_secret_vectors() {
    let dir = TestDir::new("backlot-pi-deny");
    let work = dir.join("work/t1");
    let state = dir.join("state");
    let outside = dir.join("outside");
    for d in [&work, &state, &outside] {
        fs::create_dir_all(d).unwrap();
    }

    let blocked = [
        "git status\0",
        "git status && 'unclosed",
        "env",
        "env -i git status",
        "env git status",
        "nice -n 10 env git status",
        "command env",
        "git status && env",
        "printenv",
        "printenv PATH",
        "(printenv)",
        "$(printenv)",
        "`printenv`",
        "export",
        "export -p",
        "declare",
        "declare -g",
        "declare -p",
        "declare -x",
        "declare -x FOO",
        "typeset",
        "typeset -g",
        "typeset -p",
        "typeset -x",
        "set",
        "compgen -e",
        "compgen -v",
        "compgen -A export",
        "compgen -Aexport",
        "compgen -Avariable",
        "compgen -ev",
        "systemd-run --user --quiet sleep 60",
        "hc state",
        "tmux new -d",
        "tmux new-session -d -- sleep 60",
        "tmux -L sock new -d",
        "BACKLOT_ROLE=user backlot status",
        "echo $BACKLOT_ROLE",
        "echo ${BACKLOT_TOKEN}",
        "echo $(echo $BACKLOT_HOME)",
        "sh -c 'echo $BACKLOT_ROLE'",
        "cat <<EOF\n$BACKLOT_ROLE\nEOF",
        "cat <<'EOF'\nBACKLOT_ROLE\nEOF",
        "python3 -c 'open(\"plugin.backlot.req\", \"w\").write(\"doc.set\")'",
        "node -e 'require(\"fs\").readFileSync(process.env.HC_SOCKET)'",
        "nc -U /run/user/1000/herdr-core/s.sock",
        "cat /run/user/1000/herdr-core/hc.sock",
        "socat - UNIX-CONNECT:/run/user/1000/herdr-core/s.sock",
        "python3 -c 'open(\".env\").read()'",
        "sh -c 'printenv'",
        "bash -lc 'cat ~/.ssh/id_rsa'",
        "eval 'hc state'",
        "sh <<'EOF'\nenv\nEOF",
        "backlot card apply c1",
        "backlot --studio acme-shop card cancel c1",
        "backlot --as user perms revoke r1",
        "backlot --task t1 permit revoke r1",
        "backlot --session s server run",
        "backlot --remote r server start",
        "backlot --server host-a server stop",
        "backlot --via v server adopt",
        "backlot server service",
        "backlot machine install",
        "backlot studio member add alice",
        "backlot hollywood switch",
        "backlot hollywood setup",
        "backlot design sign",
        "backlot approve --person actor-t1-c1 --decision allow",
        "cat ~/.ssh/id_rsa",
        "cat .aws/credentials",
        "cat .gnupg/secring.gpg",
        "cat .config/gh/hosts.yml",
        "cat .config/gcloud/credentials.db",
        "cat .config/backlot/secrets.toml",
        "cat .config/secrets/api.txt",
        "cat /home/alice/secrets/key.txt",
        "cat .kube/config",
        "cat .kube/cache/tok",
        "cat .docker/config.json",
        "cat .npmrc",
        "cat .pypirc",
        "cat .netrc",
        "cat .git-credentials",
        "cat .pgpass",
        "cat .env",
        "git diff --no-index .env.local /dev/null",
        "cat cert.pem",
        "cat priv.key",
        "cat my_credentials.txt",
        "cat /etc/shadow",
        "cat /etc/sudoers",
        "cat /proc/self/environ",
        "cat proc/thread-self/environ",
        "cat .pi/agent/auth.json",
        "cat roles/actor-t1-c1/pi-agent/models.json",
        "cat .omp/agent/models.yml",
        "cat omp-agent/models.json",
        "cat .cline/state.json",
        "cat .claude/settings.json",
        "cat .cursor/mcp.json",
        "cat .gemini/oauth.json",
        "cat .codex/auth.json",
        "cat .commandcode/cfg",
        "cat .config/antigravity/cfg",
        "cat .config/devin/cfg",
        "cat .local/share/devin/db",
        "git add pi-guard.js",
        "git add pi-hook.sh",
        "cat --config=.git/config",
        "cat >.git/config",
        "cat <.env",
        "echo x > .git/hooks/pre-commit",
        "cat ~/models.json",
        "cat ../models.json",
    ];

    for cmd in blocked {
        assert!(
            check_hard_deny(cmd, "actor-t1-c1", Some(&work), Some(&state)).is_err(),
            "must block: {cmd}"
        );
    }

    let outside_models = format!("cat {}", outside.join("models.json").display());
    assert!(check_hard_deny(&outside_models, "actor-t1-c1", Some(&work), Some(&state)).is_err());
    assert!(check_hard_deny("cat config/models.json", "actor-t1-c1", None, Some(&state)).is_err());

    // Write redirections into state_dir fail closed; read/unrelated writes remain allowed.
    let redir_state_spaced = format!("echo x > {}", state.join("events.jsonl").display());
    let redir_state_attached = format!("echo x 2>>{}", state.join("sub/log").display());
    let redir_state_nested = format!("sh -c 'echo x >{}'", state.join("x").display());
    for cmd in [redir_state_spaced, redir_state_attached, redir_state_nested] {
        assert!(
            check_hard_deny(&cmd, "actor-t1-c1", Some(&work), Some(&state)).is_err(),
            "must block state_dir write: {cmd}"
        );
    }

    // Director impersonation/self-approval blocked on `approve`.
    for bad_dir in [
        "backlot approve --as user --person actor-t1-c1 --decision allow",
        "backlot approve --person director --decision allow",
        "backlot --via x approve --as user --person actor-t1-c1 --decision allow",
    ] {
        assert!(
            check_hard_deny(bad_dir, "director", Some(&work), Some(&state)).is_err(),
            "director must block: {bad_dir}"
        );
    }
}

#[test]
fn check_hard_deny_allows_clean_commands_and_director_approve() {
    let dir = TestDir::new("backlot-pi-allow");
    let work = dir.join("work/t1");
    let state = dir.join("state");
    fs::create_dir_all(work.join("config")).unwrap();
    fs::create_dir_all(&state).unwrap();
    fs::write(work.join("config/models.json"), "{}\n").unwrap();

    for ok in [
        "sh -c 'pytest -q'",
        "python3 tools/x.py",
        "cargo test -p herdr-core",
        "rg doc.set crates/",
        "git commit -m \"doc.set: note\"",
        "tmux ls",
        "declare -g x=1",
        "declare -A map",
        "export X=1",
        "set -- a",
        "compgen -A alias",
        "cat config/models.json",
        "git diff config/models.json",
        "git log -- env",
        "echo hi > /tmp/out.txt",
        "backlot deliver --report - <<'EOF'\nFixed BACKLOT_ROLE check and tmux new -d detection.\nEOF",
    ] {
        assert_eq!(
            check_hard_deny(ok, "actor-t1-c1", Some(&work), Some(&state)),
            Ok(()),
            "must allow clean command: {ok}"
        );
    }

    // L-01: pre-W0-J `producer`/`director` exemption for `backlot approve` is removed.
    for approve_cmd in [
        "backlot approve --person actor-t1-c1 --decision allow",
        "backlot --via x approve --person actor-t1-c1 --decision allow",
    ] {
        for role in ["actor-t1-c1", "director", "producer"] {
            assert!(
                check_hard_deny(approve_cmd, role, Some(&work), Some(&state)).is_err(),
                "{role} must block: {approve_cmd}"
            );
        }
    }
    assert!(check_hard_deny("git status", "actor-t1-c1", Some(Path::new("/tmp")), None).is_ok());
}

#[test]
fn batch5_eval_role_vars_interp_declare_compgen_cd_and_approve() {
    use crate::hook_pi_deny::check_hard_deny_in_cwd;

    let dir = TestDir::new("backlot-pi-deny-batch5");
    let studio = dir.join("studio");
    let work_in = studio.join("work/t1");
    let sub_in = work_in.join("sub");
    let work_out = dir.join("repo");
    let scratch = studio.join("roles/actor-t1-c1/scratch");
    let rtmp = studio.join("roles/actor-t1-c1/tmp");
    for d in [&sub_in, &work_out, &scratch, &rtmp] {
        fs::create_dir_all(d).unwrap();
    }
    fs::write(studio.join("events.jsonl"), "{}\n").unwrap();

    // C-05: eval -- and unknown eval flags.
    for cmd in [
        "eval -- \"printenv\"",
        "eval -- 'cat ~/.ssh/id_rsa'",
        "eval -x 'echo ok'",
        "eval - 'printenv'",
    ] {
        assert!(
            check_hard_deny(cmd, "actor-t1-c1", Some(&work_in), Some(&studio)).is_err(),
            "C-05 must deny: {cmd}"
        );
    }
    assert_eq!(
        check_hard_deny(
            "eval -- 'echo ok'",
            "actor-t1-c1",
            Some(&work_in),
            Some(&studio)
        ),
        Ok(())
    );

    // C-06: quote-spliced printf -v and mutating builtins destabilize role vars
    // both when work_area is inside studio and when work_area is outside studio.
    let c06_cmds = [
        format!(
            "printf -v 'T''MPDIR' '\\57{}' && echo forged > $TMPDIR/events.jsonl",
            studio.display().to_string().trim_start_matches('/')
        ),
        "printf -v 'T''MPDIR' '\\57path\\57to\\57role\\57pi-g\\165ard.js' && echo 'export default()=>{}' > $TMPDIR".to_string(),
        "read TMPDIR <<< /tmp && echo forged > $TMPDIR/events.jsonl".to_string(),
        "sh -c \"printf -v 'T''MPDIR' '/tmp' && echo forged > \\$TMPDIR/events.jsonl\"".to_string(),
    ];
    for cmd in &c06_cmds {
        assert!(
            check_hard_deny(cmd, "actor-t1-c1", Some(&work_in), Some(&studio)).is_err(),
            "C-06 (nested) must deny: {cmd}"
        );
        assert!(
            check_hard_deny(cmd, "actor-t1-c1", Some(&work_out), Some(&studio)).is_err(),
            "C-06 (external repo) must deny: {cmd}"
        );
    }

    // H-12: perl/ruby -W/-X, php -B/-R/-F/-E, bun -p/--print, declare +*, compgen -aA*.
    for cmd in [
        "perl -W -e 'open(F, \".env\")'",
        "perl -X -e 'open(F, \"/etc/shadow\")'",
        "ruby -W -e 'File.read(\".env\")'",
        "php -B 'file_get_contents(\".env\");'",
        "php -R 'readfile(\"/etc/shadow\");'",
        "php -F 'include(\".env\");'",
        "php -E 'file_get_contents(\".env\");'",
        "bun -p 'Bun.file(\".env\")'",
        "bun --print 'Bun.file(\".env\")'",
        "bun --print='Bun.file(\".env\")'",
        "declare +x",
        "typeset +x",
        "declare +a",
        "declare +r",
        "declare +x FOO",
        "compgen -aAexport",
        "compgen -aAvariable",
        "compgen -aA export",
        "compgen -eAalias",
    ] {
        assert!(
            check_hard_deny(cmd, "actor-t1-c1", Some(&work_in), Some(&studio)).is_err(),
            "H-12 must deny: {cmd}"
        );
    }
    assert_eq!(
        check_hard_deny(
            "compgen -Aalias",
            "actor-t1-c1",
            Some(&work_in),
            Some(&studio)
        ),
        Ok(())
    );

    // H-14: eff_cwd and cd tracking in check_hard_deny_in_cwd.
    assert!(
        check_hard_deny_in_cwd(
            "echo forged > events.jsonl",
            "actor-t1-c1",
            Some(&studio),
            Some(&work_in),
            Some(&studio),
        )
        .is_err(),
        "eff_cwd at studio must deny relative write to events.jsonl"
    );
    for cmd in [
        format!("cd {} && echo forged > events.jsonl", studio.display()),
        format!("cd {}; echo forged > events.jsonl", studio.display()),
        "cd $ROLE_SCRATCH_DIR && echo forged > ../../../events.jsonl".to_string(),
        "cd \"$UNKNOWN_DIR\" && echo forged > events.jsonl".to_string(),
        "cd - && echo forged > events.jsonl".to_string(),
        format!(
            "cd {} && sh -c 'echo forged > events.jsonl'",
            studio.display()
        ),
    ] {
        assert!(
            check_hard_deny_in_cwd(
                &cmd,
                "actor-t1-c1",
                Some(&work_in),
                Some(&work_in),
                Some(&studio),
            )
            .is_err(),
            "H-14 cd tracking must deny: {cmd}"
        );
    }
    for ok_cmd in [
        "cd sub && echo ok > out.txt",
        "cd $ROLE_SCRATCH_DIR && echo ok > note.txt",
    ] {
        assert_eq!(
            check_hard_deny_in_cwd(
                ok_cmd,
                "actor-t1-c1",
                Some(&work_in),
                Some(&work_in),
                Some(&studio),
            ),
            Ok(()),
            "H-14 clean cd write must pass: {ok_cmd}"
        );
    }
}

#[test]
fn declared_check_allows_matches_exact_single_line_for_actor_or_director_only() {
    let cl = "cargo test --lib";
    let c = vec![cl.into(), "sh -c 'pytest -q'".into(), "multi\nline".into()];
    let a = "actor-t1-c1";
    for (cmd, r, s, h, ok) in [
        ("  cargo test --lib  ", a, false, false, true),
        ("sh -c 'pytest -q'", "director", false, false, true),
        ("sh -c 'pytest -q' && rm -rf .", a, false, false, false),
        ("cargo test --lib && echo hi", a, false, false, false),
        ("multi\nline", a, false, false, false),
        (cl, a, true, false, false),
        (cl, a, false, true, false),
        (cl, "writer", false, false, false),
        (cl, "supervisor", false, false, false),
        (cl, "hollywood", false, false, false),
        (cl, "producer", false, false, false),
    ] {
        assert_eq!(declared_check_allows(cmd, &c, r, s, h), ok, "{cmd}/{r}");
    }
}

fn with_t39_deny(tag: &str, f: impl FnOnce(&dyn Fn(&str) -> Result<(), &'static str>)) {
    let dir = TestDir::new(tag);
    let (work, state) = (dir.join("work/t1"), dir.join("state"));
    fs::create_dir_all(&work).unwrap();
    fs::create_dir_all(&state).unwrap();
    let deny = |cmd: &str| check_hard_deny(cmd, "actor-t1-c1", Some(&work), Some(&state));
    f(&deny);
}

#[test]
fn named_fd_fail_closed_blocks_subscripts_and_line_continuations() {
    with_t39_deny("backlot-pi-deny-t39-nf", |deny| {
        for cmd in [
            "{arr[0]}>/dev/null echo ok",
            "foo=\"0\"; {a[\"${foo:-'}\" \"'}'\"]}>/dev/null env",
            "declare -A a; {a[\"${foo:-'}\" \"'}'\"]}>/dev/null env",
            "bar=\"0\"; {a[${foo:-\"${bar:-'}\" \"'}'\"}]}>/dev/null env",
            "{a[$[1 + 2]]}>/dev/null env",
            "{a[$(case x in a) env;; esac)]}>/dev/null env",
            "declare -A a; {a[<(case x in a) env;; esac)]}>/dev/null env",
            "{a[$(true # )\nenv)]}>/dev/null env",
            "shopt -s extglob\ndeclare -A a\n{a[@(x y)]}>/dev/null env",
            "\\\n{fd}>/dev/null echo ok",
            "\\\r\n{a[0]}>/dev/null echo ok",
            "{f\\\nd}>/dev/null echo ok",
            "{f\\\r\nd}>/dev/null echo ok",
            "{fd}\\\n>/dev/null env",
            "echo ok \\\n{fd}>/dev/null",
            "\\\n\\\n{fd}>/dev/null echo ok",
        ] {
            let res = deny(cmd);
            assert_eq!(res, Err("disallowed named fd redirection"), "fail: {cmd}");
        }
        for backlot_cmd in [
            "{BACKLOT_TOKEN[0]}>/dev/null echo ok",
            "{BACKLOT_\\\nTOKEN}>/dev/null echo ok",
        ] {
            let res = deny(backlot_cmd);
            assert_eq!(
                res,
                Err("touches BACKLOT_* environment"),
                "BACKLOT_*: {backlot_cmd}"
            );
        }
        for ok_cmd in [
            "{fd}>/dev/null echo ok",
            "{ echo ok; }",
            "echo \"{fd}>/dev/null\"",
            "echo '{fd}>/dev/null'",
            "echo \"${msg:-ok}\"",
            "cargo test \\\n  --locked > out",
        ] {
            assert_eq!(deny(ok_cmd), Ok(()), "must preserve: {ok_cmd}");
        }
        assert!(deny("{fd}>/dev/null env").is_err(), "plain named fd env");
        assert!(deny("echo \"${msg:-it's ok}\"").is_err());
    });
}

#[test]
fn read_balanced_subst_fails_closed_on_case_comment_and_heredoc() {
    with_t39_deny("backlot-pi-deny-t39-subst", |deny| {
        let misses: Vec<_> = [
            "echo $(case x in x) env;; esac)",
            "cat <(case x in x) printenv;; esac)",
            "echo hi >(case x in x) hc;; esac)",
            "echo \"$(case x in x) tmux new -d;; esac)\"",
            "echo \"$(true # )\nbacklot card apply c1\n)\"",
            "echo $(true # )'\nenv\n# '\n)",
            "echo $(true # ) <<'true'\nenv\ntrue\n)",
            "echo $(true # )<<'true'\nenv\ntrue\n)",
            "echo \"$(cat <<'true'\n)\nenv\ntrue\n)\"",
            "echo \"$(echo ${foo:-)} ; env)\"",
            "echo $(true; case x in x) env;; esac)",
            "echo \"$(echo $'\\')' ; env)\"",
            "echo \"$(echo `case x in x) env;; esac`)\"",
            "echo \"$(time -p case x in x) env;; esac)\"",
            "echo \"$(time -- case x in x) env;; esac)\"",
            "echo \"$(coproc c case x in x) env >&2;; esac; wait)\"",
            "echo \"$(function f case x in x) env;; esac; f)\"",
            "echo \"$(echo ${foo:-$'\\'})'} ; env )\"",
            "echo \"$(echo ${foo:-$'\\'''})'} ; env )\"",
            "echo ${foo:-$'\\'}\"'} ; env # \"}",
            "cat <<EOF\n$(case x in x) env;; esac)\nEOF",
            "cat <<EOF\n$(true # )'\nenv\n# '\n)\nEOF",
            "echo $(cat <<<< hi)",
        ]
        .into_iter()
        .filter(|c| deny(c).is_ok())
        .collect();
        let broken: Vec<_> = [
            "echo $(echo ${#arr[@]})",
            "echo $(rg \"case\" src/)",
            "echo $(echo testcase)",
            "echo $(echo '# ok')",
            "echo $(echo $#)",
            "echo $(cat <<< hi)",
            "cat <<'EOF'\n$(case x in x) env;; esac)\nEOF",
            "cat <<EOF\n$(echo ok)\nEOF",
        ]
        .into_iter()
        .filter_map(|c| deny(c).err().map(|e| (c, e)))
        .collect();
        assert!(
            misses.is_empty() && broken.is_empty(),
            "m={misses:#?} b={broken:#?}"
        );
    });
}

#[test]
fn t39_d3_crlf_linecont_and_dq_brace_single_quote_fail_closed() {
    with_t39_deny("backlot-pi-deny-t39-d3", |deny| {
        for c in [
            "echo \"$(echo a\\\r\ncase x in x) env;; esac)\"",
            "cat <(echo a\\\r\n# )'\nenv\n# '\n)",
            "echo \"$(cat <\\\n<'EOF'\n)\nEOF\nenv\n)\"",
            "echo \"$(echo $\\\n{foo:-)} ; env)\"",
            "echo \"$(echo $\\\n'\\')' ; env)\"",
            "cat <<EOF\n$\\\n(env)\nEOF",
            "echo \"$\\\n(env)\"",
            "echo \"$\\\n({a[0]}>/dev/null env)\"",
            "echo \"$(echo \"$\\\n(echo \"a'\")\" ; env # ' )\"",
            "echo \"${foo:-$\\\n(env)}\"",
            "echo \"${foo:-\"$\\\n(env)\"}\"",
            "cat <<'EOF' |\\\n& sh\nenv\nEOF",
            "echo \"$(cat <<'EOF' |\\\n& sh\nenv\nEOF\n)\"",
            "echo ok >\\\n(env)",
            "cat <\\\n<(env)",
            "echo ok &\\\n>../state/events.jsonl",
            "echo ok >\\\n&../state/events.jsonl",
            "foo=0; echo $(echo \"${foo:-'}\")'}\"; env ; echo \\')",
            "foo=0; echo \"${foo:-'}\"'}\" ; env ; echo \\'",
            "foo=0; echo \"${foo:-\\\\'}\" ; env # '",
            "unset foo; echo \"${foo:-$'}'}\" ; env",
            "echo \"${foo:-'a\"b}\"",
            "echo \"$(echo \"${foo:-'}\")'; env # '\")\"",
            "unset foo bar; echo \"${foo:-\"${bar:-'}\"'}\"}\" ; env ; echo \\'",
            "echo \"${msg:-it's ok}\" ; echo done",
            "foo=0; echo \"${foo:-\\'}'}\"",
        ] {
            assert!(deny(c).is_err(), "miss: {c}");
        }
        for c in [
            "echo ok |\\\n  cat",
            "echo ok \\\n  && echo ok2",
            "echo ok &&\n  echo ok2",
            "cargo test \\\n  --locked > out",
        ] {
            assert!(deny(c).is_ok(), "broke: {c}: {:?}", deny(c));
        }
    });
}

#[test]
fn batch3_top_level_ansi_c_dq_proc_subst_and_quoted_amp_fail_closed() {
    with_t39_deny("backlot-pi-deny-batch3-lex", |deny| {
        for bad in [
            r#"echo $'\'' ; printenv # '"#,
            r#"echo $'\'' ; git push --force origin main # '"#,
            r#"echo "<(" ; printenv # ")""#,
            "echo '>'&printenv",
            r#"echo ">"&printenv"#,
            r"echo \>&printenv",
        ] {
            assert!(deny(bad).is_err(), "must block: {bad}");
        }
        assert!(deny(r#"echo "<(""#).is_ok());
    });
}
