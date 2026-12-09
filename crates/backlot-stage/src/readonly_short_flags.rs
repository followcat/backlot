//! Explicit per-program short-flag allowlists and argument-arity tables
//! for commands scanned by [`crate::readonly_scan`].

#[derive(Clone, Copy)]
pub(super) enum ShortKind {
    Boolean,
    TakesValue,
    NoAttachedValue,
}

pub(super) const TAR_SHORTS: &str = "tvzjJZafC";
const JQ_SHORTS: &str = "nRscrjaSCMeVhfL";
const RG_SHORTS: &str = "efgtTmABCjErdMzsFivxUPSawLubhnN0opqHIclV.";
const GREP_SHORTS: &str = "efmdDBACEFGPivwxzsvVbnHhoqaIrRLlcTZU0123456789";
const FD_SHORTS: &str = "etEdSjcoHIusigFalLp01qhV";

const LS_SHORTS: &str = "ITwClxmD1ognNbQqcuBStvXULHGaAfdhkirRsFpZV";
const CAT_SHORTS: &str = "AbeEnstTuvhV";
const HEAD_SHORTS: &str = "cnqvzhV";
const TAIL_SHORTS: &str = "cnsqvzhV";
const WC_SHORTS: &str = "cmlLwhV";
const DU_SHORTS: &str = "BdtAabchklLDHPm0SsxvV";
const DF_SHORTS: &str = "BtxahHiklPTv";
const STAT_SHORTS: &str = "cLfthV";
const CUT_SHORTS: &str = "bcdfOwsznhV";
const TREE_SHORTS: &str = "LPIHTacdfghilnpqrstuvxACDFJNQSUX";
const FILE_SHORTS: &str = "mFPevzZbciklLhnN0prsd";
const SHA256SUM_SHORTS: &str = "btzhV";
const SORT_SHORTS: &str = "ktShMngVRdmcCfibrsuz";
const UNIQ_SHORTS: &str = "wsfDciduzhV";
const PS_SHORTS: &str = "CGgpqstuUDOoAeadNFfHjlMPyLmTcVw";

pub(super) const PS_BSD_BOOLS: &str = "arTxfjlZsuvXHmcnLSVw";

pub(super) fn tar_short_allowed(ch: char) -> bool {
    TAR_SHORTS.contains(ch)
}

fn short_allowlist(prog: &str) -> Option<(&'static str, &'static str)> {
    match prog {
        "tar" => Some((TAR_SHORTS, "tar short option is not read-only allowlisted")),
        "jq" => Some((JQ_SHORTS, "unrecognised jq short option")),
        "rg" => Some((RG_SHORTS, "unrecognised rg short option")),
        "grep" => Some((GREP_SHORTS, "unrecognised grep short option")),
        "fd" => Some((FD_SHORTS, "unrecognised fd short option")),
        "ls" => Some((LS_SHORTS, "unrecognised ls short option")),
        "cat" => Some((CAT_SHORTS, "unrecognised cat short option")),
        "head" => Some((HEAD_SHORTS, "unrecognised head short option")),
        "tail" => Some((TAIL_SHORTS, "unrecognised tail short option")),
        "wc" => Some((WC_SHORTS, "unrecognised wc short option")),
        "du" => Some((DU_SHORTS, "unrecognised du short option")),
        "df" => Some((DF_SHORTS, "unrecognised df short option")),
        "stat" => Some((STAT_SHORTS, "unrecognised stat short option")),
        "cut" => Some((CUT_SHORTS, "unrecognised cut short option")),
        "tree" => Some((TREE_SHORTS, "unrecognised tree short option")),
        "file" => Some((FILE_SHORTS, "unrecognised file short option")),
        "sha256sum" => Some((SHA256SUM_SHORTS, "unrecognised sha256sum short option")),
        "sort" => Some((SORT_SHORTS, "unrecognised sort short option")),
        "uniq" => Some((UNIQ_SHORTS, "unrecognised uniq short option")),
        "ps" => Some((PS_SHORTS, "unrecognised ps short option")),
        _ => None,
    }
}

pub(super) fn check_banned_short(prog: &str, token: &str, ch: char) -> Result<(), &'static str> {
    match prog {
        "du" if ch == 'X' => return Err("du indirect exclude-from flag cannot be checked"),
        "tree" if matches!(ch, 'o' | 'R') => {
            return Err("tree output or html-rewrite flag cannot be checked");
        }
        "tail" if matches!(ch, 'f' | 'F') => {
            return Err("tail follow mode is not read-only bounded");
        }
        "file" if matches!(ch, 'f' | 'C') || (ch == 'm' && token != "-m") => {
            return Err("file option cannot be read-only checked");
        }
        "sha256sum" if matches!(ch, 'c' | 'w') => {
            return Err("checksum verify mode reads indirect paths");
        }
        "sort" if matches!(ch, 'T' | 'o') => {
            return Err("sort output or temp dir options are not read-only-checked");
        }
        "jq" if ch == 'L' && token != "-L" => {
            return Err("jq -L option requires a standalone flag and file argument");
        }
        "ps" if token.contains('e')
            && matches!(
                ch,
                'g' | 'u' | 's' | 'p' | 'q' | 't' | 'U' | 'G' | 'C' | 'D'
            ) =>
        {
            return Err("ps selection or date flags cannot be clustered with -e");
        }
        _ => {}
    }
    if let Some((allowed, err)) = short_allowlist(prog)
        && !allowed.contains(ch)
    {
        return Err(err);
    }
    Ok(())
}

pub(super) fn short_value_kind(prog: &str, ch: char) -> ShortKind {
    match prog {
        "ls" if matches!(ch, 'I' | 'T' | 'w') => ShortKind::TakesValue,
        "head" if matches!(ch, 'n' | 'c') => ShortKind::TakesValue,
        "tail" if matches!(ch, 'n' | 'c' | 's') => ShortKind::TakesValue,
        "du" if matches!(ch, 'B' | 'd' | 't' | 'X') => ShortKind::TakesValue,
        "df" if matches!(ch, 'B' | 't' | 'x') => ShortKind::TakesValue,
        "stat" if ch == 'c' => ShortKind::TakesValue,
        "cut" if matches!(ch, 'b' | 'c' | 'd' | 'f' | 'O') => ShortKind::TakesValue,
        "sort" if matches!(ch, 'k' | 't' | 'S' | 'o' | 'T') => ShortKind::TakesValue,
        "uniq" if matches!(ch, 'f' | 's' | 'w') => ShortKind::TakesValue,
        "tree" if matches!(ch, 'L' | 'P' | 'I' | 'H' | 'T' | 'o') => ShortKind::NoAttachedValue,
        "file" if matches!(ch, 'm' | 'F' | 'P' | 'e' | 'f') => ShortKind::TakesValue,
        "rg" if matches!(ch, 'e' | 'f') => ShortKind::NoAttachedValue,
        "rg" if matches!(
            ch,
            'g' | 't' | 'T' | 'm' | 'A' | 'B' | 'C' | 'j' | 'E' | 'r' | 'd' | 'M'
        ) =>
        {
            ShortKind::TakesValue
        }
        "grep" if matches!(ch, 'e' | 'f') => ShortKind::NoAttachedValue,
        "grep" if matches!(ch, 'm' | 'A' | 'B' | 'C' | 'd' | 'D') => ShortKind::TakesValue,
        "fd" if matches!(ch, 'e' | 't' | 'E' | 'd' | 'S' | 'j' | 'c' | 'o') => {
            ShortKind::TakesValue
        }
        "jq" if ch == 'L' => ShortKind::NoAttachedValue,
        "tar" if matches!(ch, 'f' | 'C') => ShortKind::NoAttachedValue,
        "ps" if matches!(ch, 'o' | 'O') => ShortKind::TakesValue,
        "ps" if matches!(
            ch,
            'p' | 'q' | 'u' | 'U' | 'g' | 'G' | 't' | 'C' | 's' | 'D'
        ) =>
        {
            ShortKind::NoAttachedValue
        }
        _ => ShortKind::Boolean,
    }
}
