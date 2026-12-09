use std::fs;
#[cfg(unix)]
use std::os::unix::fs::symlink;

use super::readonly_t15_t16_tests::{allow, deny, setup};

#[test]
fn t19_11_ps_gus_bsd_fallback_and_dash_values() {
    let fx = setup();
    // Attached tails after ps selector/date flags previously bypassed `ps -e` detection.
    for cmd in [
        "ps -ge", "ps -ue", "ps -se", "ps -gwe", "ps -uwe", "ps -swe", "ps -pe", "ps -qe",
        "ps -te", "ps -Ue", "ps -Ge", "ps -Ce", "ps -De",
    ] {
        deny(&fx, cmd);
    }
    // Clustering `-e` with value-taking selector flags is rejected.
    deny(&fx, "ps -eu 0");
    deny(&fx, "ps -eg 0");
    deny(&fx, "ps -es 0");

    // Dash-prefixed separated values trigger silent BSD fallback or option confusion.
    for cmd in [
        "ps -g -e",
        "ps -g -w",
        "ps -u -e",
        "ps -s -e",
        "ps -p -e",
        "ps -o -e",
        "ps --pid -e",
        "ps --user -e",
        "ps p -e",
        "ps U -e",
        "ps o -pid,+environ",
    ] {
        deny(&fx, cmd);
    }

    // Benign POSIX/GNU ps invocations remain allowed.
    allow(&fx, "ps -p 1 -g 0 -o pid,comm");
    allow(&fx, "ps -eo pid,comm");
    allow(&fx, "ps -ef");
    allow(&fx, "ps --sort -pid -eo pid,comm");
    allow(&fx, "ps k -pid -o pid,comm");
}

#[test]
fn t19_12_tree_short_r_forbidden() {
    let fx = setup();
    fs::create_dir_all(fx.work.join("sub")).unwrap();

    // `tree -R` writes `00Tree.html` on rerun; must be denied in readonly mode.
    deny(&fx, "tree -R");
    deny(&fx, "tree -H . -R");
    deny(&fx, "tree -aR sub");
    deny(&fx, "tree -o out.txt");

    allow(&fx, "tree -L 2 sub");
    allow(&fx, "tree -H . sub");
}

#[test]
fn t19_13_jq_from_file_boolean_arity() {
    let fx = setup();
    fs::write(fx.work.join("f.jq"), ".\n").unwrap();
    fs::write(fx.work.join("in.json"), "{}\n").unwrap();
    fs::write(fx.outside.join("secret.txt"), "topsecret\n").unwrap();
    let outside_path = fx.outside.join("secret.txt").to_string_lossy().to_string();

    // `--from-file` and `-f` are boolean flags in jq; they must not swallow `--rawfile`/`--slurpfile`
    // or accept attached `=...` values that evade positional root checking.
    deny(&fx, "jq -n --from-file --rawfile x f.jq");
    deny(&fx, "jq -n -f --rawfile x f.jq");
    deny(&fx, "jq -n --from-file --slurpfile x f.jq");
    deny(&fx, "jq -n -f --slurpfile x f.jq");
    deny(&fx, &format!("jq -n --from-file={outside_path} '.'"));
    deny(&fx, &format!("jq -n -f {outside_path}"));
    deny(&fx, &format!("jq -n --from-file {outside_path}"));
    deny(&fx, &format!("jq -nf {outside_path}"));

    // Valid `-f` / `--from-file` invocations targeting in-root filter files remain allowed.
    allow(&fx, "jq -n -f f.jq");
    allow(&fx, "jq -n --from-file f.jq");
    allow(&fx, "jq -nf f.jq");
    allow(&fx, "jq -rf f.jq");
    allow(&fx, "jq -f f.jq in.json");
}

#[test]
fn t19_14_glob_mixed_quoted_bracket_and_wildcard() {
    let fx = setup();
    fs::write(fx.outside.join("leak.txt"), "secret\n").unwrap();
    fs::write(fx.work.join("a.txt"), "ok\n").unwrap();
    fs::write(fx.work.join("[a]b.txt"), "ok\n").unwrap();
    fs::create_dir_all(fx.work.join("a[x]b")).unwrap();
    fs::write(fx.work.join("a[x]b/ok.txt"), "ok\n").unwrap();
    fs::write(fx.work.join("a[x]b/id_rsa"), "key\n").unwrap();
    #[cfg(unix)]
    {
        symlink(fx.outside.join("leak.txt"), fx.work.join("[a]1")).unwrap();
        symlink(fx.outside.join("leak.txt"), fx.work.join("a[x]b/leak")).unwrap();
    }

    // Mixed quoted literal brackets + unquoted wildcards must still expand symlink/secret matches.
    #[cfg(unix)]
    {
        deny(&fx, "cat '[a]'?");
        deny(&fx, "cat '[a]'*");
        deny(&fx, "cat 'a[x]b'/l*");
    }
    deny(&fx, "cat 'a[x]b'/id_rs?");

    // Benign glob and literal paths remain allowed.
    allow(&fx, "cat '[a]b.txt'");
    allow(&fx, "cat [ab].txt");
    allow(&fx, "cat 'a[x]b'/ok*");
}
