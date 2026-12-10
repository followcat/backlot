use crate::hook_pi_deny::check_hard_deny;

fn assert_unparseable(cmd: &str) {
    assert_eq!(
        check_hard_deny(cmd, "actor", None, None),
        Err("unparseable shell command"),
        "expected unparseable fail-closed for: {cmd:?}"
    );
}

#[test]
fn t39_2985_live_bash_repros_fail_closed() {
    let payloads = [
        "unset foo; cat ${foo:-<\\\n(cat <\\\n<'EOF'\n'\nEOF\nenv\n# '\n)}",
        "grep -Fv <<'EOF' \\||\\\n& sh\nenv\nEOF",
        "grep -Fv <<'EOF' \\||& sh\nenv\nEOF",
        r#"foo=0; echo "${foo:-"'"}" ; env ; echo \'"#,
        r#"bar=0; unset foo; echo $(echo ${foo:-"${bar:-"'"}"}; env; echo \')"#,
        r#"foo=0; echo "${foo:-" # "}" ; env"#,
    ];
    for cmd in payloads {
        assert!(
            check_hard_deny(cmd, "actor", None, None).is_err(),
            "expected deny for #2985 payload: {cmd:?}"
        );
    }
}

#[test]
fn t39_subst_and_backtick_reject_line_continuations() {
    let cases = [
        "echo $(echo ok\\\necho ok2)",
        "echo $(echo ok\\\r\necho ok2)",
        "echo $(echo ok\\\n\\\necho ok2)",
        "echo $(echo ok\\\recho ok2)",
        "echo \"$(echo ok\\\necho ok2)\"",
        "echo \"$(echo ok\\\r\necho ok2)\"",
        "echo \"$(echo ok\\\recho ok2)\"",
        "echo `echo ok\\\necho ok2`",
        "echo `echo ok\\\r\necho ok2`",
        "echo `echo ok\\\recho ok2`",
        "cat <<EOF\n`echo ok\\\n`\nEOF",
        "cat <<EOF\n`echo ok\\\r\n`\nEOF",
        "cat <<EOF\n`echo ok\\\r`\nEOF",
    ];
    for cmd in cases {
        assert_unparseable(cmd);
    }
}

#[test]
fn t39_brace_subst_rejects_line_cont_and_dq_inner_syntax() {
    let cases = [
        "echo ${foo:-bar\\\nbaz}",
        "echo ${foo:-bar\\\r\nbaz}",
        "echo ${foo:-bar\\\n\\\nbaz}",
        "echo ${foo:-bar\\\rbaz}",
        "echo \"${foo:-bar\\\nbaz}\"",
        "echo \"${foo:-bar\\\r\nbaz}\"",
        "echo \"${foo:-bar\\\rbaz}\"",
        "echo ${foo:-$\\\nbar}",
        "echo ${foo:-$\\\rbar}",
        "echo ${foo:-<\\\n(echo ok)}",
        "echo ${foo:->\\\n/dev/null}",
        "echo ${foo:-<\\\r(echo ok)}",
        "echo \"${foo:-it's}\"",
        r#"echo "${foo:-"bar"}""#,
        r#"echo "${foo:-\x}""#,
        "echo \"${foo:-$'\\n'}\"",
        "echo ${foo:-$'\\n'}",
    ];
    for cmd in cases {
        assert_unparseable(cmd);
    }
}

#[test]
fn t39_heredoc_and_redirs_reject_splits_and_escaped_op_desync() {
    let unparseable = [
        "cat <<EOF\n$\\\n(env)\nEOF",
        "cat <<EOF\n$\\\r\n(env)\nEOF",
        "cat <<EOF\n$\\\n\\\n(env)\nEOF",
        "cat <<EOF\n$\\\r(env)\nEOF",
        "echo $\\\n(env)",
        "echo $\\\r(env)",
        "echo \"$\\\nfoo\"",
        "echo \"$\\\rfoo\"",
        "cat <\\\n/dev/null",
        "cat <\\\r/dev/null",
        "echo \"<\\\nfoo\"",
        "echo ok >\\\n/dev/null",
        "echo ok >\\\r/dev/null",
        "2\\\n>/dev/null env",
        "2\\\n3>/dev/null env",
        "2\\\r>/dev/null env",
        "echo a \\&&\\\n> /dev/null",
        "echo a \\&&\\\r> /dev/null",
    ];
    for cmd in unparseable {
        assert_unparseable(cmd);
    }

    for nested in [
        "echo \"$(true \\||& env)\"",
        "echo \"$(grep -Fv <<<'env' \\||& sh -c env)\"",
        "sh \\&&>/dev/null -c env",
        "echo ok \\&&>.git/config",
        "echo ok \\&&> /dev/null; env",
    ] {
        assert!(
            check_hard_deny(nested, "actor", None, None).is_err(),
            "expected deny for escaped-op payload: {nested:?}"
        );
    }
}

#[test]
fn t39_preserves_valid_baseline() {
    let valid = [
        "echo ok \\\n  && echo ok2",
        "echo ok |\\\n  cat",
        "cargo test \\\n  --locked > out",
        "echo ok \\\n  > out",
        "echo \"${foo}\"",
        "echo \"${msg:-ok}\"",
        "echo ${foo:-bar}",
        "echo \"$(echo ok)\"",
        "echo $(cat <<< hi)",
        "cat <<EOF\nhello world\nEOF",
        "cat <<'EOF'\nhello world\nEOF",
        "{fd}>/dev/null echo ok",
        "{ echo ok; }",
        "echo ok && echo ok2",
        "echo ok | cat",
        "echo ok |& cat",
        "echo ok &> /dev/null",
    ];
    for cmd in valid {
        assert_eq!(
            check_hard_deny(cmd, "actor", None, None),
            Ok(()),
            "expected baseline allow for: {cmd:?}"
        );
    }
}

#[test]
fn t41_d2_leading_linecont_digit_fd_fail_closed() {
    for cmd in [
        "\\\n2>/dev/null env",
        "echo ok && \\\n2>/dev/null env",
        "\\\n2>&1 env",
        "\\\n0<<'EOF' sh\nenv\nEOF",
        "\\\r2>/dev/null env",
        "\\\r\n2>/dev/null env",
    ] {
        assert_unparseable(cmd);
    }
}

#[test]
fn t41_d2_leading_linecont_comment_desync_fail_closed() {
    let comment_desync = "\\\n# '\ngrep -Fv <<'EOF' |& sh\nenv\nEOF\n# '";
    assert!(
        check_hard_deny(comment_desync, "actor", None, None).is_err(),
        "expected hard deny for leading line-cont comment desync: {comment_desync:?}"
    );

    assert_eq!(
        check_hard_deny("\\\n# '\necho ok", "actor", None, None),
        Ok(()),
        "expected allow when quote appears only inside comment after leading line continuation"
    );
}

#[test]
fn t41_d3_backtick_backslash_fail_closed() {
    let fail_closed_cases = [
        // Double backslash before |& in backtick heredoc feeder (collapses to \| |& sh).
        "echo `grep -Fv <<'EOF' \\\\||& sh\nenv\nEOF`",
        // Double backslash line-continuation variant of |& bypass inside backticks.
        "echo `grep -Fv <<'EOF' \\\\||\\\\\n& sh\nenv\nEOF`",
        // Single backslash line-continuation variant of |& bypass inside backticks.
        "echo `grep -Fv <<'EOF' \\\\||\\\n& sh\nenv\nEOF`",
        // Double backslash before newline splits $(env) across unquoted heredoc line cont.
        "echo `cat <<EOF\n$\\\\\n(env)\nEOF`",
        // Double backslash before newline splits bare command name across unquoted backticks,
        // double-quoted backticks, and unquoted heredoc backticks.
        "echo `e\\\\\nnv`",
        "echo \"`e\\\\\nnv`\"",
        "cat <<EOF\n`e\\\\\nnv`\nEOF",
        // CRLF and bare-CR backslash line continuations inside backticks.
        "echo `e\\\\\r\nnv`",
        "echo `e\\\\\rnv`",
        // Escaped substitutions inside nested quotes/backticks unescaped by outer backtick pass.
        "echo `echo \"\\$(echo env)\"`",
        "echo `echo \\`echo env\\``",
    ];
    for cmd in fail_closed_cases {
        assert_unparseable(cmd);
    }

    let safe_cases = [
        "echo '`e\\\\\nnv`'",
        "echo \"\\`e\\\\\nnv\\`\"",
        "cat <<'EOF'\n`e\\\\\nnv`\nEOF",
        "echo `echo ok`",
        "echo \"`echo ok`\"",
        "cat <<EOF\n`echo ok`\nEOF",
    ];
    for cmd in safe_cases {
        assert_eq!(
            check_hard_deny(cmd, "actor", None, None),
            Ok(()),
            "expected safe non-backslash or quoted-backtick command to pass: {cmd:?}"
        );
    }
}
