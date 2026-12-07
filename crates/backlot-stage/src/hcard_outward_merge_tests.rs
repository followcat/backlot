use super::*;

const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

fn words(s: &str) -> Vec<String> {
    s.split_whitespace().map(String::from).collect()
}

fn parse(s: &str) -> Result<MergeArgs, String> {
    merge_args(&words(s))
}

#[test]
fn the_card_form_parses_with_its_options() {
    let want = MergeArgs {
        number: 42,
        repo: "acme/shop".into(),
        head: SHA.into(),
    };
    assert_eq!(
        parse(&format!(
            "pr merge 42 -R acme/shop --match-head-commit {SHA}"
        )),
        Ok(want.clone())
    );
    assert_eq!(
        parse(&format!(
            "-- pr merge 42 --squash --subject title --body-file notes.md --repo=acme/shop --match-head-commit={SHA}"
        )),
        Ok(want.clone())
    );
    assert_eq!(
        parse(&format!(
            "pr merge 42 -m -t title -b text -A dev@example.com -R acme/shop --match-head-commit {SHA}"
        )),
        Ok(want)
    );
}

#[test]
fn a_merge_without_a_pinned_head_or_repository_is_refused() {
    let no_head = parse("pr merge 42 -R acme/shop --squash").unwrap_err();
    assert!(no_head.contains("--match-head-commit"), "{no_head}");
    assert!(
        no_head.contains("gh pr view 42 -R acme/shop --json headRefOid"),
        "{no_head}"
    );
    let short = parse("pr merge 42 -R acme/shop --match-head-commit 0123abc").unwrap_err();
    assert!(short.contains("full 40-character"), "{short}");
    let upper = parse(&format!(
        "pr merge 42 -R acme/shop --match-head-commit {}",
        SHA.to_ascii_uppercase()
    ));
    assert!(upper.is_err());
    let no_repo = parse(&format!("pr merge 42 --match-head-commit {SHA}")).unwrap_err();
    assert!(no_repo.contains("-R"), "{no_repo}");
    let host = parse(&format!(
        "pr merge 42 -R ghe.example.com/acme/shop --match-head-commit {SHA}"
    ));
    assert!(host.is_err());
}

#[test]
fn admin_auto_and_branch_deletion_are_refused_with_their_reason() {
    for (flag, why) in [
        ("--admin", "protection"),
        ("--auto", "later"),
        ("-d", "deletes a branch"),
        ("--delete-branch", "deletes a branch"),
    ] {
        let err = parse(&format!(
            "pr merge 42 {flag} -R acme/shop --match-head-commit {SHA}"
        ))
        .unwrap_err();
        assert!(err.contains(why), "{flag}: {err}");
    }
}

#[test]
fn the_pull_request_is_named_by_number_only() {
    for sel in [
        "https://github.com/other/repo/pull/42",
        "feat/login",
        "#42",
        "0",
        "-5",
    ] {
        let err = parse(&format!(
            "pr merge {sel} -R acme/shop --match-head-commit {SHA}"
        ))
        .unwrap_err();
        assert!(
            err.contains("number") || err.contains("not part"),
            "{sel}: {err}"
        );
    }
    assert!(parse("pr merge").is_err());
    assert!(
        parse(&format!(
            "-R acme/shop pr merge 42 --match-head-commit {SHA}"
        ))
        .is_err()
    );
}

#[test]
fn unknown_options_stdin_bodies_and_two_methods_are_refused() {
    for extra in [
        "--hostname github.com",
        "--disable-auto",
        "--body-file -",
        "--squash --rebase",
        "-sR acme/shop",
        "43",
    ] {
        assert!(
            parse(&format!(
                "pr merge 42 {extra} -R acme/shop --match-head-commit {SHA}"
            ))
            .is_err(),
            "{extra}"
        );
    }
}

#[test]
fn github_slugs_come_from_every_url_form() {
    for url in [
        "https://github.com/Acme/Shop.git",
        "https://github.com/acme/shop",
        "https://token@github.com/acme/shop.git",
        "git@github.com:acme/shop.git",
        "ssh://git@github.com/acme/shop.git",
        "https://github.com/acme/shop/",
    ] {
        assert_eq!(github_slug(url).as_deref(), Some("acme/shop"), "{url}");
    }
    for url in [
        "/home/user/bare.git",
        "https://gitlab.com/acme/shop.git",
        "https://github.com.evil.example/acme/shop.git",
        "https://github.com/acme/shop/extra",
        "git@github.com:acme.git",
    ] {
        assert_eq!(github_slug(url), None, "{url}");
    }
}
