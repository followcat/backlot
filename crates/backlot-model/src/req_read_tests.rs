use crate::req_read::{PAGE_BYTES, ReadPage, etag, page};
use crate::req_wire::{MAX_RESULT_BYTES, ReadView, ReqAction, parse_action_value};
use serde_json::json;

fn stitch(full: &str) -> (String, usize) {
    let mut out = String::new();
    let mut pages = 0;
    loop {
        let p = page(full, out.len() as u64).unwrap();
        assert_eq!(p.offset, out.len() as u64);
        assert_eq!(p.total, full.len() as u64);
        assert_eq!(p.etag, etag(full));
        let ack = serde_json::to_vec(&p).unwrap().len();
        assert!(ack <= MAX_RESULT_BYTES, "page of {ack} bytes");
        out.push_str(&p.text);
        pages += 1;
        if out.len() >= full.len() {
            return (out, pages);
        }
        assert!(!p.text.is_empty());
    }
}

#[test]
fn pages_stitch_back_to_the_full_text_and_fit_the_ack() {
    let mixed: String = "设计 discussion \"quoted\"\n\t".repeat(9_000);
    let quotes = "\"".repeat(200_000);
    let controls = "\u{1}".repeat(70_000);
    for full in [
        mixed.as_str(),
        quotes.as_str(),
        controls.as_str(),
        "short",
        "",
    ] {
        let (out, pages) = stitch(full);
        assert_eq!(out, full);
        if full.len() <= PAGE_BYTES {
            assert_eq!(pages, 1, "a short view is one page");
        }
    }
}

#[test]
fn a_page_start_must_be_a_char_boundary_inside_the_text() {
    assert!(page("设计", 1).is_err());
    assert!(page("abc", 4).is_err());
    let end: ReadPage = page("abc", 3).unwrap();
    assert_eq!(end.text, "");
}

#[test]
fn the_read_action_has_a_stable_wire_shape() {
    let value = json!({
        "kind": "read",
        "view": {"of": "report-show", "studio": "acme-shop", "file": "design/v1.md"},
        "offset": 40
    });
    let action = parse_action_value(&value).unwrap();
    assert_eq!(
        action,
        ReqAction::Read {
            view: ReadView::ReportShow {
                studio: "acme-shop".into(),
                file: "design/v1.md".into(),
            },
            offset: 40,
        }
    );
    let first = ReqAction::Read {
        view: ReadView::HollywoodShow { seq: 7 },
        offset: 0,
    };
    assert_eq!(
        serde_json::to_value(&first).unwrap(),
        json!({"kind": "read", "view": {"of": "hollywood-show", "seq": 7}})
    );
}
