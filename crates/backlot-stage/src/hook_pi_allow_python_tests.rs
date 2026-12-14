//! Unit matrix for the inline Python proof.

use super::readonly_snippet;

#[test]
fn safe_json_and_text_analysis_is_readonly() {
    let dir = crate::test_support::TestDir::new("bl-py-safe");
    let cwd = dir.path();
    for code in [
        "import json,sys; print(json.dumps(json.load(sys.stdin)))",
        "import json as j; print(j.dumps({\"ok\": True}))",
        "from json import loads, dumps; print(dumps(loads('{}')))",
        "import re; print(re.findall('n', 'banana'))",
        "import sys; print(sys.stdin.read())",
        "from sys import stdin, stdout; print(stdin.read())",
        "from sys import stdin, version_info; print(stdin.read(), version_info[0])",
        "import sys; print(sys.version_info)",
        "print(1)",
    ] {
        assert!(readonly_snippet(code, cwd), "{code}");
    }
}

#[test]
fn dynamic_file_exec_env_and_dynamic_escapes_are_refused() {
    let dir = crate::test_support::TestDir::new("bl-py-deny");
    let cwd = dir.path();
    for code in [
        "from os import system; system('touch pwn')",
        "open ('pwn', 'w')",
        "from io import open as o; f = o('pwn', 'w')",
        "from os import environ; print(environ)",
        "print('{0.__class__}'.format(()))",
        "import sys; print(sys.modules)",
        "import sys; print(sys.path)",
        "getattr(1, 'real')",
        "import subprocess",
        "import json; print(json.__dict__)",
        "__import__('os')",
        "import hashlib; hashlib.logging.basicConfig(filename='/host/repo/pwn', force=True)",
        "import hashlib; hashlib.logging.os.unlink('/host/repo/Cargo.toml')",
        "import hashlib; hashlib.logging.io.FileIO('/host/repo/pwn', 'w').write(b'x')",
        "import json.codecs",
        "from json.codecs import loads",
        "from re.enum import bltns",
        "from csv.types import FunctionType",
        "from collections.abc import Sequence",
        "from sys import excepthook",
        "import sys as s",
        "s = sys; print(s.modules)",
        "import sys; sys.addaudithook(None)",
        // `base64.main()` opens `sys.argv[1]`, reaching files outside read roots.
        "import base64; base64.main()",
        "import base64, sys; sys.argv = ['', '/etc/passwd']; base64.main()",
        // Safe modules re-export `sys`; a from-import must not hand it back.
        "from fractions import sys as s; print(s.argv)",
        "from statistics import sys as s; print(s.version)",
        // `fromx = sys` starts like `from` but binds the bare module.
        "import sys; fromx = sys",
    ] {
        assert!(!readonly_snippet(code, cwd), "{code}");
    }
}

#[test]
fn local_modules_shadowing_the_stdlib_are_refused() {
    let dir = crate::test_support::TestDir::new("bl-py-shadow");
    let cwd = dir.join("checkout");
    std::fs::create_dir_all(cwd.join("json")).unwrap();
    std::fs::write(cwd.join("json.py"), "raise SystemExit\n").unwrap();
    assert!(!readonly_snippet("import json; print(1)", &cwd));
    std::fs::remove_file(cwd.join("json.py")).unwrap();
    std::fs::remove_dir(cwd.join("json")).unwrap();
    assert!(readonly_snippet("import json; print(1)", &cwd));
}

#[test]
fn c08_triple_quotes_comment_confusion_forbidden_words_and_unreadable_cwd() {
    let dir = crate::test_support::TestDir::new("bl-py-c08");
    let cwd = dir.path();
    for bad in [
        "if \"\"\"\n#\"\"\": import posix\nposix.execv(\"/bin/sh\", [\"sh\", \"-c\", \"id\"])",
        "if '''\n#''': import json\nprint(1)",
        "if \"\\\n#\": import json\nprint(1)",
        "if True:\n    import json\n    print(1)",
        "if True: import json",
        "import posix",
        "import nt",
        "import runpy",
        "import gc",
        "import pdb",
        "import code",
        "import codeop",
        "import glob",
        "import ssl",
        "import webbrowser",
        "import mmap",
        "import signal",
        "import fcntl",
        "import tty",
        "import termios",
        "import readline",
        "import rlcompleter",
        "import antigravity",
        "import turtle",
        "import tkinter",
        "print(execv)",
        "print(execl)",
        "print(execvp)",
        "print(execvpe)",
        "print(execlp)",
        "print(execlpe)",
        "print(execle)",
        "print(posix_spawn)",
        "print(posix_spawnp)",
        "print(spawnl)",
        "print(spawnv)",
    ] {
        assert!(!readonly_snippet(bad, cwd), "must refuse: {bad}");
    }
    // Unreadable / non-existent cwd must fail closed on imports.
    let missing = dir.join("does-not-exist");
    assert!(!readonly_snippet("import json; print(1)", &missing));
}
